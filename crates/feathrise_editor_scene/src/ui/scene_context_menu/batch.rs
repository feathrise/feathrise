//! 批量右键沿用视口的正式选集，把鼠标所在对象与实际待编辑成员一起冻结。

use super::{SceneContextMenuState, SceneMenuAction, SceneObjectKey, SceneObjectTarget};
use crate::{
    authoring::EditorAuthoringSession, resources::SceneEditorState,
    ui::{gltf_browser::EditorGltfBrowserState, scene_objects::{PlacementBatchAction, SceneObjectState, queue_placement_batch}},
    viewport::multi_select::{PlacementSelectionSet, SelectedMember},
};
use bevy::prelude::*;
use feathrise_scene_content::SceneId;
use std::sync::Arc;

#[derive(Clone, Debug)]
pub(super) struct BatchTarget {
    scene: SceneId,
    revision: u64,
    members: Arc<Vec<SelectedMember>>,
}

impl BatchTarget {
    pub(super) fn current(&self, editor: &SceneEditorState, session: &EditorAuthoringSession) -> bool {
        editor.open && !editor.close_requested && !editor.scene_transition_in_progress
            && editor.pending_scene_transition.is_none() && !session.saving
            && editor.selected_scene_id.as_ref() == Some(&self.scene) && self.revision == session.revision
            && session.draft.as_ref().is_some_and(|draft| draft.scene_id == self.scene)
    }
}

pub(super) fn target_from_selection(
    target: &SceneObjectTarget, selection: &PlacementSelectionSet,
    browser: &EditorGltfBrowserState, session: &EditorAuthoringSession,
) -> Option<BatchTarget> {
    // 选集保存的是完整摆放。源文件内的节点即使属于已选摆放，也有自己的菜单。
    let SceneObjectKey::Placement { id, mesh: None, .. } = &target.key else { return None; };
    if selection.members.len() < 2 || !selection.ready_for(session) || !selection.contains(id)
        || !browser.placement_index_ready(session.placement_structure_revision)
    { return None; }
    Some(BatchTarget { scene: target.scene_id.clone(), revision: session.revision, members: Arc::clone(&selection.members) })
}

pub(super) fn dispatch(menu: Res<SceneContextMenuState>, session: Res<EditorAuthoringSession>, browser: Res<EditorGltfBrowserState>,
    mut editor: ResMut<SceneEditorState>, mut objects: ResMut<SceneObjectState>) {
    let Some((target, action, name)) = menu.batch_ready.as_ref() else { return; };
    if !target.current(&editor, &session) { return; }
    let action = match action {
        SceneMenuAction::BatchShow => PlacementBatchAction::Visibility(false),
        SceneMenuAction::BatchHide => PlacementBatchAction::Visibility(true),
        SceneMenuAction::BatchLock => PlacementBatchAction::Lock(true),
        SceneMenuAction::BatchUnlock => PlacementBatchAction::Lock(false),
        SceneMenuAction::BatchMoveFolder => PlacementBatchAction::MoveFolder(name.trim().to_owned()),
        _ => return,
    };
    let members: Vec<_> = target.members.iter().map(|member| (member.index, member.id.clone())).collect();
    if let Err(error) = queue_placement_batch(&mut objects, &session, &browser, &members, action) {
        editor.status = error;
    }
}
