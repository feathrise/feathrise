//! 在独占场景中经真实树菜单验证源 GLB 打开、场景保存门及模型标签重开。

use super::{
    StartupScreenshot, check_ready, chosen_glb, click_control, open_scene_tree,
    request_screenshot, right_click_tree, row_name, scene_row,
};
use crate::{
    authoring::EditorAuthoringSession,
    resources::SceneEditorState,
    ui::{
        asset_preview::{AnimationEditorState, AssetPreviewState, AssetPreviewWorkspace, rigging_validation},
        scene_context_menu::{SceneMenuAction, visible_action_for_validation},
        vegetation_preset_editor::VegetationPresetEditorState,
    },
};
use bevy::prelude::*;
use feathrise_editor_animation_model::media::{AssetPreviewContent, AssetPreviewPhase};
use feathrise_editor_core::PresetWorkspaceTab;
use serde_json::{Value, json};

#[derive(Clone, Copy, Debug)]
enum Phase {
    DirtyMenu(u8), DirtyAction(u8), DirtyBlocked, AwaitSave,
    SavedMenu(bool, u8), SavedAction(bool, u8), Model(bool, u8),
    Screenshot(bool), More(bool, u8), Close(bool, u8), Closed(bool), Complete,
}

#[derive(Resource)]
struct Run {
    phase: Phase,
    id: String,
    path: String,
    startup: Value,
    before_save: u64,
    first_tab: Option<u64>,
    current_tab: Option<u64>,
}

pub(super) fn begin(world: &mut World, startup: Value) -> Result<(), String> {
    let record = chosen_glb::record(world).ok_or("源 GLB 入口验收缺少刚添加的夹具引用")?;
    let (id, path) = (record.id.clone(), record.asset_path.clone());
    let session = world.resource::<EditorAuthoringSession>();
    if !world.resource::<SceneEditorState>().dirty || session.saving {
        return Err("源 GLB 入口验收必须先由真实场景操作生成待保存修改".into());
    }
    let before_save = session.successful_save_sequence;
    world.insert_resource(Run { phase: Phase::DirtyMenu(0), id, path, startup,
        before_save, first_tab: None, current_tab: None });
    Ok(())
}

/// 首次点击发生在真实新增摆放之后，不能伪造脏标记或直接派发菜单动作。
pub(super) fn advance_dirty(world: &mut World) -> Result<Option<Value>, String> {
    world.resource_scope(|world, mut run: Mut<Run>| {
        run.phase = match run.phase {
            Phase::DirtyMenu(frame) => match open_menu(world, &run.id, frame)? {
                Some(frame) => Phase::DirtyMenu(frame), None => Phase::DirtyAction(0),
            },
            Phase::DirtyAction(3) => Phase::DirtyBlocked,
            Phase::DirtyAction(frame) => match choose_action(world, frame)? {
                Some(frame) => Phase::DirtyAction(frame), None => Phase::DirtyBlocked,
            },
            Phase::DirtyBlocked => {
                if world.resource::<AssetPreviewWorkspace>().active(
                    world.resource::<VegetationPresetEditorState>().active_tab)
                {
                    return Err("场景未保存时不应切入独立 GLB 工作台".into());
                }
                let editor = world.resource::<SceneEditorState>();
                if !editor.dirty || !editor.status.contains("请先保存场景") { return Ok(None); }
                run.phase = Phase::AwaitSave;
                let mut proof = run.startup.clone();
                proof["source_glb_entry"] = json!({"dirty_blocked": true});
                return Ok(Some(json!({"startup": proof})));
            }
            _ => return Err("源 GLB 脏场景验收阶段错误".into()),
        };
        Ok(None)
    })
}

/// 由父夹具点击原保存按钮并确认成功回执后，才允许继续相同来源的入口验证。
pub(super) fn advance_saved(world: &mut World) -> Result<Option<Value>, String> {
    world.resource_scope(|world, mut run: Mut<Run>| {
        run.phase = match run.phase {
            Phase::AwaitSave => {
                let editor = world.resource::<SceneEditorState>();
                let session = world.resource::<EditorAuthoringSession>();
                if editor.dirty || editor.save_requested || session.saving
                    || session.successful_save_sequence == run.before_save
                { return Ok(None); }
                Phase::SavedMenu(false, 0)
            }
            Phase::SavedMenu(reopen, frame) => match open_menu(world, &run.id, frame)? {
                Some(frame) => Phase::SavedMenu(reopen, frame), None => Phase::SavedAction(reopen, 0),
            },
            Phase::SavedAction(reopen, 3) => Phase::Model(reopen, 0),
            Phase::SavedAction(reopen, frame) => match choose_action(world, frame)? {
                Some(frame) => Phase::SavedAction(reopen, frame), None => Phase::Model(reopen, 0),
            },
            Phase::Model(reopen, stable) => {
                let media = world.resource::<AssetPreviewWorkspace>();
                let tab = media.expanded.as_ref().filter(|tab| media.central_active && tab.path == run.path)
                    .map(|tab| tab.id);
                let preview = world.resource::<AssetPreviewState>();
                let ready = tab.is_some() && preview.selected_path.as_deref() == Some(run.path.as_str())
                    && preview.render_visible && matches!(preview.content,
                        AssetPreviewContent::Model { phase: AssetPreviewPhase::Ready, .. });
                if !ready { return Ok(None); }
                let tab = tab.unwrap();
                if reopen && run.first_tab == Some(tab) {
                    return Err("关闭后重开应创建新的 GLB 标签身份".into());
                }
                if stable < 8 { Phase::Model(reopen, stable + 1) } else {
                    let animation = world.resource::<AnimationEditorState>();
                    if animation.timeline_shown() || animation.editing_animation() || animation.directory_pick.is_some()
                        || feathrise_editor_animation::timeline_dock_probe(world).is_some()
                    {
                        return Err("普通 GLB 建模入口不应自动进入动画或显示时间轴".into());
                    }
                    if !reopen { run.first_tab = Some(tab); }
                    run.current_tab = Some(tab);
                    request_screenshot(world, if reopen { "scene-tree-source-glb-reopen.png" }
                        else { "scene-tree-source-glb-open.png" })?;
                    Phase::Screenshot(reopen)
                }
            }
            Phase::Screenshot(reopen) => {
                let Some(result) = world.get_resource_mut::<StartupScreenshot>()
                    .and_then(|mut capture| check_ready(&mut capture.0)) else { return Ok(None); };
                result?;
                world.remove_resource::<StartupScreenshot>();
                Phase::More(reopen, 0)
            }
            // 「返回侧栏」位于更多菜单中，先使用原控件展开，再点击实际按钮。
            Phase::More(reopen, 3) => Phase::Close(reopen, 0),
            Phase::More(reopen, frame) => {
                let Some(button) = rigging_validation::viewport_more_button(world) else { return Ok(None); };
                match click_control(world, button, frame)? {
                    Some(frame) => Phase::More(reopen, frame), None => Phase::Close(reopen, 0),
                }
            }
            Phase::Close(reopen, 3) => Phase::Closed(reopen),
            Phase::Close(reopen, frame) => {
                let Some(button) = rigging_validation::viewport_restore_button(world) else { return Ok(None); };
                match click_control(world, button, frame)? {
                    Some(frame) => Phase::Close(reopen, frame), None => Phase::Closed(reopen),
                }
            }
            Phase::Closed(reopen) => {
                let media = world.resource::<AssetPreviewWorkspace>();
                if media.tabs().any(|tab| Some(tab.id) == run.current_tab)
                    || world.resource::<VegetationPresetEditorState>().active_tab != PresetWorkspaceTab::Scene
                { return Ok(None); }
                if reopen { Phase::Complete } else { Phase::SavedMenu(true, 0) }
            }
            Phase::Complete => {
                let mut proof = run.startup.clone();
                proof["source_glb_entry"] = json!({
                    "dirty_blocked": true, "saved_sequence_before": run.before_save,
                    "saved_sequence_after": world.resource::<EditorAuthoringSession>().successful_save_sequence,
                    "opened_without_timeline": true, "closed_and_reopened": true,
                    "open_screenshot": "scene-tree-source-glb-open.png",
                    "reopen_screenshot": "scene-tree-source-glb-reopen.png"
                });
                return Ok(Some(json!({"startup": proof})));
            }
            _ => return Err("源 GLB 保存后入口验收阶段错误".into()),
        };
        Ok(None)
    })
}

pub(in crate::standalone) fn open_menu(world: &mut World, id: &str, frame: u8) -> Result<Option<u8>, String> {
    if !open_scene_tree(world)? { return Ok(Some(frame)); }
    let Some(row) = scene_row(world, id, false) else { return Ok(Some(frame)); };
    let Some(name) = row_name(world, row) else { return Ok(Some(frame)); };
    right_click_tree(world, Some(row), name, frame)
}

pub(in crate::standalone) fn choose_action(world: &mut World, frame: u8) -> Result<Option<u8>, String> {
    let Some(button) = visible_action_for_validation(world, SceneMenuAction::EditSourceGlb)
        else { return Ok(Some(frame)); };
    click_control(world, button, frame)
}
