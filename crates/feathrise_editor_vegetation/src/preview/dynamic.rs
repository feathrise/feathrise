//! 动态地形草本和模型共用后台输出、单张上传预算和同代发布门。
use bevy::{
    prelude::*,
    tasks::{AsyncComputeTaskPool, futures::check_ready},
};
use feathrise_editor_scene_model::vegetation::preview::{
    DynamicLiveDensityState, Identity, PreviewFrame,
};
use feathrise_editor_surface_model::vegetation::PreviousDensities;
use feathrise_scene::{DynamicBladeDraft, DynamicBladeDraftSnapshot};

pub(super) fn sync(
    state: &mut DynamicLiveDensityState,
    frame: &PreviewFrame<'_>,
    images: &mut Assets<Image>,
    output: &mut DynamicBladeDraft,
) {
    let (identity, planar) = match frame {
        PreviewFrame::Dynamic {
            source,
            view,
            planar,
        } => (Some((source.clone(), view.revision)), *planar),
        PreviewFrame::Waiting => (None, false),
        _ => {
            output.clear(); // 草稿卸载或切换场景时撤销旧快照。
            state.applied = None;
            (None, false)
        }
    };
    // 画布或结构换代只撤销采用资格，旧 worker 真正结束前仍占唯一槽。
    // 等待后恢复同一修订也要允许重试，不能把已经丢弃的整批图片当作已提交。
    if state
        .attempted
        .as_ref()
        .is_some_and(|id| !same_source_result(id, identity.as_ref()))
    {
        state.attempted = None;
    }
    if let Some(result) = state.task.as_mut().and_then(check_ready) {
        state.task = None; // 真实完成后才释放single-flight槽。
        match result {
            Ok(prepared) if state.attempted.as_ref() == Some(&prepared.0) => {
                state.staging = Some(prepared)
            } // 仅完整当前结果进入上传队列。
            Ok(_) => {} // 迟到结果无副作用。
            Err(error) => {
                error!("Blade草稿准备失败：{error}"); // 每个失败修订只记录一次。
            }
        }
    }
    if state
        .staging
        .as_ref()
        .is_some_and(|value| !same_source_result(&value.0, identity.as_ref()))
    {
        state.staging = None; // 来源/结构换代才丢弃登记队列，持续刷印不重启同源上传。
        state.handles.clear(); // 释放未发布强句柄。
    }
    if let Some((_, _, prepared)) = state.staging.as_mut() {
        if let Some((layer, image)) = prepared.images.pop_front() {
            state.handles.insert(layer, images.add(image)); // 每帧最多登记一张，避免完成峰值。
        }
        if prepared.images.is_empty() {
            let (id, definition, prepared) = state.staging.take().unwrap();
            let snapshot = DynamicBladeDraftSnapshot {
                source_revision: id.1,
                definition,
                sources: prepared.sources,
                densities: std::mem::take(&mut state.handles),
                nonzero_layers: prepared.nonzero_layers,
            };
            if prepared.density_only && planar {
                output.publish_density(snapshot);
            } else {
                info!(
                    "植被草稿已发布：map={} source_revision={} 层={}",
                    id.0.scene_id,
                    id.1,
                    snapshot.definition.layers.len()
                );
                output.publish(snapshot);
            }
            state.applied = Some(id);
        }
        return; // 本帧不再启动另一个任务。
    }
    let (Some(id), PreviewFrame::Dynamic { view, .. }) = (identity, frame) else {
        return;
    };
    let published = output.for_scene(&id.0.scene_id);
    if state.applied.as_ref() == Some(&id) && published.is_some() {
        return;
    }
    if published.is_some_and(|snapshot| {
        snapshot.source_revision == id.1
            && view.definition.layers == snapshot.definition.layers
            && view.definition.authoring == snapshot.definition.authoring
    }) {
        state.applied = Some(id); // 跨网格事务已发布完整同代快照，不再准备重复图片。
        return;
    }
    if state.task.is_some() || state.attempted.as_ref() == Some(&id) {
        return; // 同一失败修订不重复启动。
    }
    let definition = view.definition.clone();
    let densities = view.densities.clone(); // 只克隆 Arc，整图比较、复制与登记前校验全部留在后台。
    let previous = state
        .applied
        .as_ref()
        .filter(|applied| applied.0 == id.0)
        .and_then(|_| output.frozen_for_scene(&id.0.scene_id));
    state.attempted = Some(id.clone());
    state.task = Some(AsyncComputeTaskPool::get().spawn(async move {
        let previous = previous.as_ref().map(|draft| PreviousDensities {
            definition: &draft.definition,
            sources: &draft.sources,
        });
        let prepared = super::prepare_density_images(&definition, &densities, previous, None)?;
        Ok((id, definition, prepared))
    }));
}

fn same_source_result(result: &Identity, current: Option<&Identity>) -> bool {
    current.is_some_and(|current| result.0 == current.0 && result.1 <= current.1)
} // 只容许同来源的像素修订领先；关闭F12不改变来源，换网格或结构仍拒绝迟到结果。
