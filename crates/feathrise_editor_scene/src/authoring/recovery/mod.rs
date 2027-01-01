//! 恢复只交还场景作者数据。正式文件、视口实体和撤销栈都不作为恢复载荷。

mod capture;
mod restore;

pub(crate) use capture::advance;
#[cfg(feature = "validation")]
pub(crate) use capture::current_capture;
pub(super) use capture::{Captures, supported};
use super::{EditorAuthoringSession, EditorSceneDraft, files::{safe_asset_path, workspace_asset_root}};
use crate::{
    resources::SceneEditorState,
    ui::{file_manager::FileWriteReservations, scene_documents::{SceneDocumentTransition, SceneDocuments, SceneMeshGate}},
};
use bevy::{ecs::system::RunSystemOnce, prelude::*};
use feathrise_editor_core::recovery::DraftAdapter;
use feathrise_scene_content::SCENE_MANIFEST_FILE_NAME;
use std::path::PathBuf;

pub(crate) fn adapter() -> DraftAdapter {
    DraftAdapter { kind: "scene", collect: capture::collect, prepare: restore::prepare, bind: |world, key| {
        let session = opened(world, key)?;
        let identity = session.placement_deletions.identity();
        let revision = session.revision;
        Some(Box::new(move |world, key| {
            let current = opened(world, key)?;
            Some(identity.matches(&current.placement_deletions) && current.revision == revision)
        }))
    } }
}

/// 停放标签不触发磁盘读取。原场景成为当前作者文档后，才值得后台解码并再次检查来源。
fn opened<'a>(world: &'a World, key: &str) -> Option<&'a EditorAuthoringSession> {
    let session = world.get_resource::<EditorAuthoringSession>()?;
    let draft = session.draft.as_ref()?;
    let editor = world.get_resource::<SceneEditorState>()?;
    (draft.scene_id.as_str() == key && editor.open && editor.selected_scene_id.as_ref() == Some(&draft.scene_id))
        .then_some(session)
}

/// 清单约束场景环境和摆放来源。即使主 GLB 同名同内容，也不能跳过清单或跨工程采用。
#[derive(Clone, PartialEq)]
struct Sources {
    root: PathBuf,
    path: String,
    placements: Option<String>,
    manifest: Option<String>,
}

impl Sources {
    fn current(draft: &EditorSceneDraft) -> Self {
        Self {
            root: workspace_asset_root(),
            path: draft.placements_path(),
            // 正式保存要保护加载时的缺席，恢复则必须能从一份真实的摆放原件重新解码。
            placements: draft.placement_glb_hash.as_ref().or(draft.placement_json_hash.as_ref())
                .filter(|hash| hash.as_str() != "missing").cloned(),
            manifest: draft.manifest_hash.clone(),
        }
    }

    fn files(&self) -> Result<Vec<(PathBuf, Option<String>)>, String> {
        let path = safe_asset_path(&self.root, &self.path)?;
        if self.placements.is_none() || self.manifest.is_none() {
            return Err("场景缺少摆放或清单的原件摘要，请手动保存后再试".into());
        }
        Ok(vec![(path.with_file_name(SCENE_MANIFEST_FILE_NAME), self.manifest.clone()),
            (path, self.placements.clone())])
    }
}

fn busy(session: &EditorAuthoringSession) -> bool {
    session.saving || session.source_glb_busy || session.vegetation_cross_busy || session.preset_delete_pending()
}

fn transferring(docs: &SceneDocuments) -> bool {
    docs.history_task.is_some() || docs.pending_history.is_some() || docs.preparing_target.is_some()
        || docs.closing.is_some() || docs.close_requested.is_some()
}

/// 共用切换场景的整笔操作门。只在发起快照或恢复时检查，不把临时手势当成已提交的作者记录。
fn active_ready(world: &mut World) -> bool {
    let Some(session) = world.get_resource::<EditorAuthoringSession>() else { return false; };
    let Some(draft) = session.draft.as_ref() else { return false; };
    if busy(session) || SceneMeshGate::scene_changing(world, session)
        || world.get_resource::<SceneEditorState>().is_none_or(|editor|
            editor.selected_scene_id.as_ref() != Some(&draft.scene_id) || editor.scene_transition_in_progress
            || editor.pending_scene_transition.is_some() || editor.close_requested || editor.save_requested
            || editor.undo_requested || editor.redo_requested)
        || world.get_resource::<SceneDocuments>().is_some_and(transferring)
        || world.get_resource::<super::DraftLoadTask>().is_some_and(|load| load.task.is_some())
        || world.get_resource::<super::placement_batch::PlacementBatchState>().is_some_and(|state| state.busy())
        || world.get_resource::<FileWriteReservations>().is_some_and(|files| draft.placement_file_locked(files)
            || !files.is_empty() && draft.save_files_busy(&workspace_asset_root(), files))
    { return false; }
    world.run_system_once(|transition: SceneDocumentTransition| !transition.busy()).unwrap_or(false)
}
