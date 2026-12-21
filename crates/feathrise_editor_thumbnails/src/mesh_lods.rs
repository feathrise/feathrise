//! 档位卡片按草稿内容版本借用文件浏览器的串行烘焙相机、GPU 回执及分帧回收队列。
use super::{
    jobs::attach_probe,
    resources::{ThumbnailJob, ThumbnailState},
    types::{JobPhase, ThumbnailResult},
};
use feathrise_editor_animation_model::media::EmbeddedModelKey;
use feathrise_editor_thumbnails_model::{
    PresetLodThumbnail, PresetWorkspaceEditorPage, ThumbnailAssembly, ThumbnailCache,
};
use bevy::prelude::*;
use std::collections::{HashMap, HashSet};

#[derive(Default)]
pub(super) struct LodCache {
    pub owner: Option<(u64, u64)>,
    pub active: Option<EmbeddedModelKey>,
    pub next: Option<usize>,
    entries: HashMap<usize, ThumbnailResult>,
}

impl LodCache {
    /// 换标签或换代时先取消旧需求。drive_jobs 对照新身份退役上个根，不能采用刚到的旧 GPU 回执。
    pub(super) fn set_owner(&mut self, owner: Option<(u64, u64)>) {
        if self.owner != owner {
            self.owner = owner;
            self.entries.clear();
            self.next = None;
        }
    }
}

impl ThumbnailState {
    pub(super) fn finish_job(&mut self, cache: &mut ThumbnailCache, path: &str, result: ThumbnailResult) {
        if let Some(key) = &self.lods.active {
            self.lods.entries.insert(key.lod, result);
        } else if let Some(entry) = cache.get_mut(path) {
            entry.result = result;
        }
    }
}

#[cfg(feature = "validation")]
pub(crate) fn validation_lod_progress(world: &World) -> Result<String, String> {
    let state = world.get_resource::<ThumbnailState>().ok_or("未安装公共缩略图服务")?;
    for (index, result) in &state.lods.entries {
        if let ThumbnailResult::Failed(error) = result {
            return Err(format!("LOD{index} 缩略图失败：{error}"));
        }
    }
    let job = state.active.as_ref().map(|job| {
        (
            job.phase as u8,
            job.probes.len(),
            job.probes
                .iter()
                .filter(|p| p.ready.load(std::sync::atomic::Ordering::Acquire))
                .count(),
        )
    });
    Ok(format!(
        "owner={:?} next={:?} active={:?} complete={} render={job:?}",
        state.lods.owner,
        state.lods.next,
        state.lods.active.map(|key| (key.lod, state.active.as_ref().map_or(0, |job| job.probes.len()))),
        state.lods.entries.len()
    ))
}

pub(super) fn sync_cards(
    mut state: ResMut<ThumbnailState>,
    page: Query<(&ComputedNode, &UiGlobalTransform), With<PresetWorkspaceEditorPage>>,
    mut cards: Query<(&PresetLodThumbnail, &ComputedNode, &UiGlobalTransform, &mut ImageNode)>,
) {
    if state.lods.owner.is_none() {
        return;
    }
    let clip = page
        .single()
        .ok()
        .map(|(node, at)| Rect::from_center_size(at.translation, node.size()));
    let mut next: Option<usize> = None;
    let mut visible = HashSet::new();
    for (card, node, at, mut image) in &mut cards {
        let rect = Rect::from_center_size(at.translation, node.size());
        let in_view = clip.is_some_and(|clip| clip.intersect(rect).size().min_element() > 0.0);
        if in_view {
            visible.insert(card.0);
        }
        let handle = if !in_view {
            None
        } else {
            match state.lods.entries.get(&card.0) {
                Some(ThumbnailResult::Ready(handle)) => Some(handle),
                Some(ThumbnailResult::Failed(_)) => None,
                _ => {
                    next = Some(next.map_or(card.0, |index| index.min(card.0)));
                    None
                }
            }
        };
        let color = if handle.is_some() { Color::WHITE } else { Color::NONE };
        if image.color != color || handle.is_some_and(|h| h != &image.image) {
            image.image = handle.cloned().unwrap_or_default();
            image.color = color;
        }
    }
    // 只淘汰滚出正文的快照，档位与部件数量由作者决定。被淘汰的图片不再被隐藏卡片持有。
    if next.is_some() && state.lods.entries.len() >= super::constants::CACHE_CAPACITY {
        if let Some(old) = state.lods.entries.keys().find(|i| !visible.contains(i)).copied() {
            state.lods.entries.remove(&old);
        } else {
            next = None;
        }
    }
    if state.lods.next != next {
        state.lods.next = next;
    }
}

/// 只有当前隐藏根上的完整部件可以安装探针。最后一项才提供全档范围并允许取景。
pub(super) fn advance(
    commands: &mut Commands,
    job: &mut ThumbnailJob,
    assemblies: &mut Query<&mut ThumbnailAssembly>,
) -> Result<(), String> {
    let root = job.root.ok_or("缺少缩略图组合根")?;
    let mut assembly = assemblies.get_mut(root).map_err(|_| "档位缩略图已取消")?;
    let Some(part) = assembly.step.take() else { return Ok(()); };
    let part = part?;
    attach_probe(commands, job, part.entity, part.mesh, part.material);
    if let Some((minimum, maximum)) = part.bounds {
        commands.entity(root).remove::<ThumbnailAssembly>();
        job.minimum = minimum;
        job.maximum = maximum;
        job.phase = JobPhase::RevealPending;
    }
    Ok(())
}
