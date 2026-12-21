//! 作者候选在场景联合发布前复验，发布后同帧记录源与历史；避免跨帧输入夹在两次采用之间。
use super::lifecycle::document;
use super::types::*;
use crate::{
    authoring::{EditorAuthoringSession, EditorCommand},
    resources::SceneEditorState,
};
use bevy::{prelude::*, tasks::AsyncComputeTaskPool};
use feathrise_scene::TerrainVolumePreviewRequest;
use std::sync::Arc;

pub(super) fn validate(
    mut commands: Commands,
    mut state: ResMut<VolumeAuthoringState>,
    session: Res<EditorAuthoringSession>,
    mut editor: ResMut<SceneEditorState>,
    mut request: ResMut<TerrainVolumePreviewRequest>,
    time: Res<Time<Real>>,
    mode: Option<Res<crate::viewport::modes::ViewportModeState>>,
    spatial: Option<Res<crate::viewport::spatial_brush::SpatialBrushState>>,
    failures: Query<&feathrise_scene::TerrainPatchColliderFailure>,
    uploads: Query<&feathrise_scene::TerrainMeshUpload>,
) {
    let Some(pending) = state.adoption.as_ref() else {
        return;
    };
    let source_matches = preflight(&state, &session, pending).is_ok()
        && pending.spatial.as_ref().is_none_or(|r| {
            super::spatial::request_active(
                &state,
                r,
                &editor,
                &session,
                mode.as_deref(),
                spatial.as_deref(),
            )
        });
    let streamed = pending.next.as_ref().is_some_and(|s| {
        s.record
            .terrain_patch
            .as_ref()
            .is_some_and(|p| p.streamed_volume)
    });
    let failure = failures
        .get(pending.root)
        .ok()
        .map(|f| f.detail().to_owned());
    if source_matches && failure.is_none() && streamed {
        editor.status = if let Ok(upload) = uploads.get(pending.root) {
            let (done, total) = upload.progress();
            format!("三维网格分块上传：{done}/{total}；保留旧地形，完成后共同采用")
        } else {
            "正在准备全部分块的地表材质与真实碰撞…".into()
        };
    }
    // 分块上传和碰撞烘焙可以按内容规模持续进行；取消依赖真实失败与来源换代。
    if !source_matches
        || failure.is_some()
        || !streamed && time.elapsed_secs_f64() - pending.started > 30.0
    {
        let old = state.adoption.take().unwrap();
        state.spatial_transaction = None;
        let was_adopted = request.adopted_root() == Some(old.root);
        request.target = old.previous;
        if old.next.is_some() && !was_adopted {
            commands.entity(old.root).try_despawn();
        }
        if let Some(bytes) = old.bytes {
            state.retired_files.push(VolumeSaveFile {
                placement_id: String::new(),
                path: String::new(),
                bytes,
            });
        }
        if let Some(stroke) = state.stroke.as_mut() {
            stroke.tail = None;
            stroke.seed = None;
            stroke.last = None;
            stroke.first_click_done = true;
            stroke.released = true;
        }
        let reason = failure.unwrap_or_else(|| "来源换代或碰撞等待超时".into());
        editor.cancel_close_request(&format!(
            "三维雕刻联合采用已取消：{reason}；保存和历史未发布"
        ));
        editor.save_requested = false;
    }
}

pub(super) fn acknowledge(
    mut state: ResMut<VolumeAuthoringState>,
    mut session: ResMut<EditorAuthoringSession>,
    mut editor: ResMut<SceneEditorState>,
    request: Res<TerrainVolumePreviewRequest>,
    time: Res<Time<Real>>,
    tools: Res<VolumeSculptTools>,
    mut stream: ResMut<feathrise_scene::TerrainVolumeStreamControl>,
    views: Query<(&Camera, &feathrise_scene::DynamicClipmapAuthoringView)>,
) {
    if state
        .adoption
        .as_ref()
        .is_some_and(|pending| request.is_adopted(pending.root, pending.next.is_none()))
    {
        let pending = state.adoption.take().unwrap();
        if let Err(error) = adopt(&mut state, &mut session, &mut editor, pending, &tools) {
            editor.status = error;
        } else {
            if let Some(stroke) = state.stroke.as_mut() {
                stroke.started = time.elapsed_secs_f64();
            }
            if let Some(snapshot) = state.current.as_ref().filter(|s| {
                matches!(
                    s.source.as_ref(),
                    feathrise_terrain::volume::sparse::VolumeSource::Paged(_)
                )
            }) {
                stream.draft = state
                    .scope
                    .clone()
                    .map(|map| (map, snapshot.record.clone()));
                if let feathrise_terrain::volume::sparse::VolumeSource::Paged(v) =
                    snapshot.source.as_ref()
                {
                    stream.focus_override = Some(
                        Vec3::from_array(v.focus) + Vec3::from_array(snapshot.record.translation),
                    );
                }
                stream.focus_anchor = views
                    .iter()
                    .find(|(c, _)| c.is_active)
                    .map(|(_, v)| Vec3::new(v.focus_xz.x, v.focus_y, v.focus_xz.y));
            } else {
                stream.draft = None;
                stream.focus_override = None;
                stream.focus_anchor = None;
            }
        }
    }
    state.finish_stroke();
}

fn preflight(
    state: &VolumeAuthoringState,
    session: &EditorAuthoringSession,
    pending: &Adoption,
) -> Result<Rect, String> {
    let document = document(session).ok_or("三维雕刻草稿已失效")?;
    if pending.revision != session.revision || state.scope.as_ref() != Some(document.scene_id) {
        return Err("三维候选作者修订已经失效".into());
    }
    if !document.accepts(pending) {
        return Err("三维雕刻目标记录或所属画布已换代，无法采用历史".into());
    }
    if let Some((undoing, change)) = pending.history.as_ref() {
        let stack = if *undoing {
            &session.undo
        } else {
            &session.redo
        };
        if !stack.last().is_some_and(|c| same_change(c, change)) {
            return Err("三维撤销栈已经换代，候选零采用停止".into());
        }
    }
    Ok(document.bounds)
}

fn adopt(
    state: &mut VolumeAuthoringState,
    session: &mut EditorAuthoringSession,
    editor: &mut SceneEditorState,
    pending: Adoption,
    tools: &VolumeSculptTools,
) -> Result<(), String> {
    let bounds = preflight(state, session, &pending)?;
    let root = pending.root;
    let history = pending.history.as_ref().map(|(undoing, _)| *undoing);
    let spatial = pending.spatial.is_some();
    let draft = session.draft.as_mut().ok_or("三维雕刻草稿已失效")?;
    let id = (tools.publish)(
        state,
        &mut draft.placements,
        bounds,
        session.placement_structure_revision,
        pending,
    )?;
    if state.current.is_some() {
        session.placement_previews.insert(id, root);
    } else {
        session.placement_previews.remove(&id);
    }
    session.mark_placement_structure_changed(editor);
    if let Some((_, revision)) = &mut state.index.identity {
        *revision = session.placement_structure_revision;
    }
    if let Some(stroke) = state.stroke.as_mut() {
        stroke.revision = session.revision;
        stroke.seed = None;
    }
    if let Some(undoing) = history {
        // 同一系统内已核对栈顶，直到此处仅改了摆放和预览，绝不在正式写入后再做可失败检查。
        let stack = if undoing {
            &mut session.undo
        } else {
            &mut session.redo
        };
        let command = stack.pop().expect("发布前已核对三维历史栈顶");
        if undoing {
            session.redo.push(command);
        } else {
            session.undo.push(command);
        }
        editor.status = if undoing {
            "已完整撤销三维雕刻"
        } else {
            "已完整重做三维雕刻"
        }
        .into();
    } else {
        record_stroke(state, session);
        editor.status = if spatial {
            "整条空间雕刻已采用，地形、洞口与碰撞一致；可一次撤销"
        } else {
            "三维地形、洞口与碰撞已共同采用；松手形成一条撤销记录"
        }
        .into();
    }
    Ok(())
}

fn record_stroke(state: &mut VolumeAuthoringState, session: &mut EditorAuthoringSession) {
    let Some(stroke) = state.stroke.as_mut() else {
        return;
    };
    let Some(after) = state.current.clone() else {
        return;
    };
    if let Some(slot) = stroke.history_slot {
        session.undo.update(slot, |entry| {
            if let EditorCommand::VolumeSculptChanged(change) = entry {
                change.after = after; // 前值保持首次落笔前，末值仅随完整联合采用换代。
            }
        });
    } else {
        stroke.history_slot = Some(session.undo.len());
        session
            .undo
            .push(EditorCommand::VolumeSculptChanged(Box::new(
                VolumeSculptChange {
                    scene_id: state.scope.clone().unwrap(),
                    index: stroke.index,
                    before: stroke.before.clone(),
                    after,
                },
            )));
        let redo = std::mem::take(&mut session.redo);
        if !redo.is_empty() {
            state.release = Some(AsyncComputeTaskPool::get().spawn(async move {
                drop(redo);
            }));
        }
    }
}
fn same_change(command: &EditorCommand, change: &VolumeSculptChange) -> bool {
    matches!(command, EditorCommand::VolumeSculptChanged(c) if c.scene_id == change.scene_id && c.index == change.index && Arc::ptr_eq(&c.after.source, &change.after.source))
}

#[cfg(test)]
#[path = "tests.rs"]
mod tests;
