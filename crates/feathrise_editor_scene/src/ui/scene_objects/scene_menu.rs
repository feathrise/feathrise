//! 树菜单按已确认的对象身份排队，显隐、锁定与归类共用原管理事务。

use super::{
    SceneObjectState,
    components::ObjectAction,
    resources::{IsolationTarget, ObjectTargets, PendingManagement},
};
use crate::{
    authoring::{EditorAuthoringSession, EditorCommand, placement_folders},
    resources::SceneEditorState,
    ui::{
        gltf_browser::{EditorGltfBrowserState, SceneTreeEyeUpdate},
        scene_context_menu::{SceneContextMenuState, SceneMenuAction, SceneObjectKey, SceneObjectTarget},
    },
};
use bevy::prelude::*;

pub(super) fn input(
    menu: Option<Res<SceneContextMenuState>>,
    editor: Res<SceneEditorState>,
    session: Res<EditorAuthoringSession>,
    mut state: ResMut<SceneObjectState>,
) {
    let Some(request) = menu.as_ref().and_then(|menu| menu.ready.as_ref()) else {
        return;
    };
    let SceneObjectKey::Placement { index, .. } = &request.target.key else {
        return;
    };
    let action = match request.action {
        SceneMenuAction::Rename => ObjectAction::Rename,
        SceneMenuAction::Visibility => ObjectAction::ToggleHidden,
        SceneMenuAction::Lock => ObjectAction::ToggleLocked,
        _ => return,
    };
    if !request.target.current(&editor, &session)
        || !request.target.allows(request.action)
        || state.busy()
        || state.retirement.is_some()
    {
        return;
    }
    queue_management(&mut state, &session, &request.target.scene_id, ObjectTargets::Indices(vec![*index]), action, request.name.clone(), String::new(),
        if request.action == SceneMenuAction::Visibility { !request.target.hidden } else { !request.target.locked });
}

/// 目录拖放更新摆放的轻量管理字段，沿用已有整笔历史与分帧采用。
pub(crate) fn queue_group_drop(
    state: &mut SceneObjectState, session: &EditorAuthoringSession,
    source: &SceneObjectTarget, group: Option<String>,
) -> bool {
    let SceneObjectKey::Placement { index, id, mesh: None } = &source.key else { return false; };
    let Some(record) = session.draft.as_ref().filter(|draft| draft.scene_id == source.scene_id)
        .and_then(|draft| draft.placements.placements.get(*index)).filter(|record| record.id == *id) else { return false; };
    let group = group.unwrap_or_default();
    if !state.accepts_commands() || record.editor.locked || record.editor.group == group { return false; }
    let action = if group.is_empty() { ObjectAction::Ungroup } else { ObjectAction::AssignGroup };
    queue_management(state, session, &source.scene_id, ObjectTargets::Indices(vec![*index]), action, String::new(), group, false);
    true
}

pub(crate) enum PlacementBatchAction {
    Visibility(bool),
    Lock(bool),
    MoveFolder(String),
}

/// 冻结菜单提交时的选集，分帧重新核对每条 ID；完整通过后才一起采用。
pub(crate) fn queue_placement_batch(
    state: &mut SceneObjectState, session: &EditorAuthoringSession,
    browser: &EditorGltfBrowserState, members: &[(usize, String)], action: PlacementBatchAction,
) -> Result<(), String> {
    if members.is_empty() { return Err("当前没有可批量操作的对象".into()); }
    let draft = management_draft(state, session)?;
    let (action, group, flag) = match action {
        PlacementBatchAction::Visibility(hidden) => (ObjectAction::ToggleHidden, String::new(), hidden),
        PlacementBatchAction::Lock(locked) => (ObjectAction::ToggleLocked, String::new(), locked),
        PlacementBatchAction::MoveFolder(group) if group.is_empty() => (ObjectAction::Ungroup, group, false),
        PlacementBatchAction::MoveFolder(group) => {
            placement_folders::validate_name(&group)?;
            if !draft.object_folders.contains(&group)
                && browser.indexed_placement_group(&group, session.placement_structure_revision) != Some(true)
            {
                return Err("找不到目标文件夹，请检查名称".into());
            }
            (ObjectAction::AssignGroup, group, false)
        }
    };
    queue_management(state, session, &draft.scene_id, ObjectTargets::Frozen(members.to_vec()), action, String::new(), group, flag);
    Ok(())
}

pub(crate) enum PlacementVisibilityAction {
    All(bool),
    IsolatePlacement { index: usize, id: String },
    IsolateFolder(String),
}

/// 根级操作及单独显示复用场景眼睛字段，分帧准备后再一起发布，维持现有显隐覆盖。
pub(crate) fn queue_scene_placement_visibility(
    state: &mut SceneObjectState, session: &EditorAuthoringSession, action: PlacementVisibilityAction,
    tree_eye: Option<SceneTreeEyeUpdate>,
) -> Result<(), String> {
    let draft = management_draft(state, session)?;
    let (targets, hidden) = match action {
        PlacementVisibilityAction::All(hidden) => (ObjectTargets::All, hidden),
        PlacementVisibilityAction::IsolatePlacement { index, id } => {
            if !draft.placements.placements.get(index).is_some_and(|record| record.id == id) {
                return Err("场景对象已变化，请重新选择".into());
            }
            (ObjectTargets::Isolate { target: IsolationTarget::Placement(index), matched: false }, false)
        }
        PlacementVisibilityAction::IsolateFolder(group) => {
            let matched = draft.object_folders.contains(&group);
            (ObjectTargets::Isolate { target: IsolationTarget::Folder(group), matched }, false)
        }
    };
    queue_management(state, session, &draft.scene_id, targets, ObjectAction::ToggleHidden, String::new(), String::new(), hidden)
        .tree_eye = tree_eye;
    Ok(())
}

fn management_draft<'a>(
    state: &SceneObjectState, session: &'a EditorAuthoringSession,
) -> Result<&'a crate::authoring::EditorSceneDraft, String> {
    if !state.accepts_commands() || session.saving { return Err("请等待上一项场景对象修改完成".into()); }
    session.draft.as_ref().ok_or_else(|| "还没有可编辑的场景".into())
}

pub(crate) fn create_folder(
    state: &mut SceneObjectState, session: &mut EditorAuthoringSession,
    editor: &mut SceneEditorState, name: &str, parent: Option<&str>,
) -> Result<(), String> {
    if !state.accepts_commands() { return Err("请等待上一项场景对象修改完成".into()); }
    placement_folders::validate_name(name)?;
    let draft = session.draft.as_mut().ok_or("还没有可编辑的场景")?;
    if draft.object_folders.contains(name) { return Err("已存在同名文件夹".into()); }
    if let Some(parent) = parent {
        // 复用父级变更事务。撤销时会一起移除这次新建的子文件夹。
        return move_folder(state, session, editor, name, Some(parent)).map(|_| ());
    }
    std::sync::Arc::make_mut(&mut draft.object_folders).insert(name.to_owned());
    let mut retired = std::mem::take(&mut session.redo);
    session.push_bounded_history_retiring(EditorCommand::PlacementFolderAdded(name.to_owned()), &mut retired);
    if !retired.is_empty() { super::systems::retire(state, retired); }
    session.mark_placement_structure_changed(editor);
    Ok(())
}

pub(crate) fn remove_empty_folder(
    state: &mut SceneObjectState, session: &mut EditorAuthoringSession,
    editor: &mut SceneEditorState, name: &str,
) -> Result<(), String> {
    if !state.accepts_commands() { return Err("请等待上一项场景对象修改完成".into()); }
    let draft = session.draft.as_mut().ok_or("还没有可编辑的场景")?;
    let change = draft.object_folders.prepare_empty_removal(name)?;
    change.apply(&mut draft.object_folders, true)?;
    let mut retired = std::mem::take(&mut session.redo);
    session.push_bounded_history_retiring(EditorCommand::PlacementFolderRemoved(change), &mut retired);
    if !retired.is_empty() { super::systems::retire(state, retired); }
    session.mark_changed(editor);
    Ok(())
}

/// 拖放整夹只换一条父级边，GLB 的直属归类和位姿由原摆放记录继续持有。
pub(crate) fn move_folder(
    state: &mut SceneObjectState, session: &mut EditorAuthoringSession,
    editor: &mut SceneEditorState, name: &str, parent: Option<&str>,
) -> Result<bool, String> {
    if !state.accepts_commands() { return Err("请等待上一项场景对象修改完成".into()); }
    let draft = session.draft.as_mut().ok_or("还没有可编辑的场景")?;
    let Some(change) = draft.object_folders.prepare_move(name, parent)? else { return Ok(false); };
    change.apply(&mut draft.object_folders, false)?;
    let mut retired = std::mem::take(&mut session.redo);
    session.push_bounded_history_retiring(EditorCommand::PlacementFolderMoved(change), &mut retired);
    if !retired.is_empty() { super::systems::retire(state, retired); }
    session.mark_changed(editor); // 浏览器用文件夹快照身份刷新树行，沿用原模型签名。
    Ok(true)
}

fn queue_management<'a>(
    state: &'a mut SceneObjectState, session: &EditorAuthoringSession, scene_id: &feathrise_scene_content::SceneId,
    targets: ObjectTargets, action: ObjectAction, name: String, group: String, flag: bool,
) -> &'a mut PendingManagement {
    state.pending.insert(PendingManagement {
        scene_id: scene_id.clone(),
        document: session.placement_deletions.identity(),
        revision: session.revision,
        structure: session.placement_structure_revision,
        terrain_revision: session.terrain_revision,
        derived_pose_revision: session.placement_derived_pose_revision,
        targets,
        action,
        tree_eye: None,
        name,
        group,
        flag,
        flag_set: true,
        cursor: 0,
        changes: Vec::new(),
        metadata: Default::default(),
        heap_bytes: 0,
        selected: Vec::new(),
    })
}
