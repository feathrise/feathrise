//! 带骨架、形态键和动画的 GLB 通过公共点边面工作台建模，并核对真实渲染与落盘。

use super::{Run, author::{self, Fixture}, asset_row, capture, click, click_animation, click_entity, evidence::sha256, key, move_cursor, skin_pick, visible};
use super::super::{gltf_tree, types::AssetPreviewCanvas};
use crate::{
    authoring::mesh_edit::{MeshEditState, MeshElementKind},
    standalone::validation_fixture::{canvas_sampled_cursor, key_state},
    ui::sidebars::{EditorNavigatorTab, EditorSidebarTab, SceneEditorSidebarState, SceneEditorSidebarTabButton},
};
use bevy::{
    camera::visibility::ViewVisibility,
    gltf::gltf,
    input::{ButtonState, keyboard::Key},
    math::DVec2,
    mesh::{morph::MorphWeights, skinning::SkinnedMesh},
    prelude::*,
    tasks::{IoTaskPool, Task, futures::check_ready},
    ui::RelativeCursorPosition,
};
use feathrise_editor_animation_model::{
    data::{ContentItem, ContentKind},
    preview::PreviewRuntime,
    request::{GlbTreeRow, OpenTreeClip},
    assembly::AnimationTimelineClose,
    resources::BindingState,
};
use serde_json::{Value, json};
use std::fs;

pub(super) const PATH: &str = "roles/nested/z-skin.glb";
pub(super) const NODE: usize = 49;
const JOINT: usize = 3;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Stage {
    Assets, Open(bool), Ready, Clip, OpenClip, Select, StartPlay, Enter, Base, FindPoint, PickPoint, Selected, Move, Preview, Restore,
    Restart, MoveAgain, Confirm, Committed, ReleaseUndo, Undone, ReleaseRedo, Redone,
    CheckDisk, DraftExit, DraftPlay, DraftPlaying, DraftReenter, DraftBase, DraftDisk,
    ReleaseSave, Saved, Exit,
    ExitReady, Close, Closed, Reopen(bool), Reopened, Complete,
}

pub(super) struct Witness {
    pub(super) original: Vec<u8>,
    cursor: DVec2,
    history: usize,
    tab: Option<u64>,
    before: Vec<[f32; 3]>,
    pub(super) after: Vec<[f32; 3]>,
    rest: Option<(Transform, Mat4)>,
    rest_morph: Option<f32>,
    pick_probe: skin_pick::Probe,
    pick: Option<skin_pick::Pick>,
    pointer: Option<(DVec2, u8)>,
    pick_press_serial: u64,
    initial_play: Option<(f32, Quat, f32)>,
    draft_play: Option<(f32, Quat, f32)>,
    readback: Option<Task<Result<Value, String>>>,
}

impl Witness {
    pub(super) fn new(original: Vec<u8>) -> Self {
        Self { original, cursor: DVec2::ZERO, history: 0, tab: None,
            before: Vec::new(), after: Vec::new(), rest: None,
            rest_morph: None, pick_probe: default(), pick: None, pointer: None, pick_press_serial: 0,
            initial_play: None, draft_play: None, readback: None }
    }
}

/// 复用同一个后台读盘槽，检查蒙皮编辑和动作检查在显式保存前没有写入源文件。
pub(super) fn source_unchanged(run: &mut Run, message: &'static str) -> Result<bool, String> {
    if run.skin.readback.is_none() {
        let path = run.assets.join(PATH);
        let baseline = sha256(&run.skin.original);
        run.skin.readback = Some(IoTaskPool::get().spawn(async move {
            let bytes = fs::read(path).map_err(|error| error.to_string())?;
            if sha256(&bytes) != baseline { return Err(message.into()); }
            Ok(Value::Null)
        }));
    }
    let Some(result) = run.skin.readback.as_mut().and_then(check_ready) else { return Ok(false); };
    run.skin.readback = None;
    result.map(|_| true)
}

fn cursor_ready(world: &mut World, window: Entity, cursor: DVec2) -> bool {
    if canvas_sampled_cursor::<AssetPreviewCanvas>(world, window, cursor) { return true; }
    move_cursor(world, window, cursor.round());
    false
}

pub(super) fn advance(world: &mut World, run: &mut Run, window: Entity, stage: Stage) -> Result<Option<Stage>, String> {
    let next = match stage {
        Stage::Assets => {
            if !world.resource::<SceneEditorSidebarState>().assets_browser_visible()
                && !click(world, run, window, |button: &SceneEditorSidebarTabButton| {
                    button.0 == EditorSidebarTab::Navigator(EditorNavigatorTab::Assets)
                }) { return Ok(None); }
            Stage::Open(false)
        }
        Stage::Open(second) | Stage::Reopen(second) => {
            let row = asset_row(world, PATH);
            if !click_entity(world, run, window, row) { return Ok(None); }
            if stage == Stage::Open(second) {
                if second { Stage::Ready } else { Stage::Open(true) }
            } else if second { Stage::Reopened } else { Stage::Reopen(true) }
        }
        Stage::Ready => {
            if author::active_file(world, PATH).is_none() || model_node(world).is_none() {
                return Ok((run.stage_started.elapsed() > std::time::Duration::from_millis(650))
                    .then_some(Stage::Open(false)));
            }
            if !world.resource::<SceneEditorSidebarState>().scene_tree_visible()
                && !click(world, run, window, |button: &SceneEditorSidebarTabButton| {
                    button.0 == EditorSidebarTab::Navigator(EditorNavigatorTab::SceneTree)
                }) { return Ok(None); }
            if run.skin.rest.is_none() {
                let Some(rest) = original_joint(world, false) else { return Ok(None); };
                let animation = world.resource::<super::AnimationEditorState>();
                let Some(session) = animation.sessions.get(&run.assets.join(PATH)).filter(|_| !animation.busy()) else { return Ok(None); };
                let node = session.document.nodes.get(JOINT).ok_or("动画夹具缺少目标关节")?;
                let file_rest = Transform { translation: Vec3::from_array(node.translation),
                    rotation: Quat::from_array(node.rotation), scale: Vec3::from_array(node.scale) };
                if !same_transform(rest.0, file_rest) { return Ok(None); }
                // 控制器重开前已在蒙皮网格上新增一个形态键。首开和其他专项仍要求原始单项。
                let reopen = run.rig_controls && run.character_mode.as_deref() == Some("reopen");
                let expected = if reopen { Fixture::Skinned.weights() } else { &[0.5] };
                if session.document.morph_weights(NODE) != Some(expected) {
                    return Err(format!("动画夹具的默认形态权重应为 {expected:?}"));
                }
                let Some(weights) = model_node(world).and_then(|node| world.get::<MorphWeights>(node))
                    else { return Ok(None); };
                if weights.weights() != expected { return Ok(None); }
                if reopen { run.steps.insert("reopened_skin_weights".into(), json!(weights.weights())); }
                run.skin.rest = Some(rest);
                run.skin.rest_morph = Some(weights.weights()[0]);
            }
            Stage::Clip
        }
        Stage::Clip => {
            if !select_clip(world, run, window, PATH, 0) { return Ok(None); }
            Stage::OpenClip
        }
        Stage::OpenClip => {
            if !open_clip(world, run, window, 0) { return Ok(None); }
            Stage::Select
        }
        Stage::Select => {
            if let Some(row) = gltf_tree::validation_node_row(world, NODE) {
                if !click_entity(world, run, window, Some(row)) { return Ok(None); }
                Stage::StartPlay
            } else {
                collapse_skeleton(world, run, window);
                return Ok(None);
            }
        }
        Stage::StartPlay => {
            let animation = world.resource::<super::AnimationEditorState>();
            if animation.source() != Some(run.assets.join(PATH).as_path()) { return Ok(None); }
            if !animation.playing && !click_animation(world, run, window, super::AnimationCommand::TogglePlayback) {
                return Ok(None);
            }
            Stage::Enter
        }
        Stage::Enter => {
            let selection = world.resource::<feathrise_editor_animation_model::request::GlbTreeSelection>();
            if !selection.item.is_some_and(|item| item.kind == feathrise_editor_animation_model::data::ContentKind::Node
                && item.id == NODE) { return Ok(None); }
            let Some((_, cursor)) = author::triangle_cursor(world, Fixture::Skinned, run) else { return Ok(None); };
            if !world.query_filtered::<&RelativeCursorPosition, With<AssetPreviewCanvas>>()
                .single(world).is_ok_and(|position| position.cursor_over()) {
                move_cursor(world, window, cursor);
                return Ok(None);
            }
            let animation = world.resource::<super::AnimationEditorState>();
            let Some(session) = animation.sessions.get(&run.assets.join(PATH)).filter(|_| !animation.busy()) else { return Ok(None); };
            let history = session.cursor;
            let Some((time, rotation, morph, _)) = playing_surface(world, run, None) else { return Ok(None); };
            let (first_time, first_rotation, first_morph) = *run.skin.initial_play.get_or_insert((time, rotation, morph));
            if first_time == time || first_rotation.abs_diff_eq(rotation, 1e-5)
                || (first_morph - morph).abs() < 1e-5 { return Ok(None); }
            if !capture(world, run, "standalone-glb-skin-playing.png")? { return Ok(None); }
            run.skin.history = history;
            run.skin.cursor = cursor;
            run.steps.insert("standalone_glb_playing_before_modeling".into(), json!({
                "source":PATH,"joint":JOINT,"times":[first_time,time],
                "rotations":[first_rotation.to_array(),rotation.to_array()],
                "default_morph":run.skin.rest_morph,"morph_weights":[first_morph,morph],
                "visible_skinned":true,"screenshot":"standalone-glb-skin-playing.png",
            }));
            key(world, window, KeyCode::Tab, Key::Tab, None);
            Stage::Base
        }
        Stage::Base => {
            // 编辑目标可能已认领，但异步网格尚未采用；真实快捷键此时还不能处理。
            if !world.resource::<MeshEditState>().input_ready() { return Ok(None); }
            let animation = world.resource::<super::AnimationEditorState>();
            if animation.playing { return Err("进入建模后动画仍在播放".into()); }
            let Some(rest) = original_joint(world, true) else { return Ok(None); };
            let expected = run.skin.rest.ok_or("缺少播放前关节静置状态")?;
            if !same_transform(rest.0, expected.0) || !rest.1.abs_diff_eq(expected.1, 1e-4) { return Ok(None); }
            let Some(morph) = model_node(world).and_then(|node| node_morph(world, node)) else { return Ok(None); };
            if (morph - run.skin.rest_morph.ok_or("缺少原始形态权重")?).abs() > 1e-5 { return Ok(None); }
            let Some(node) = model_node(world) else { return Ok(None); };
            let Some(positions) = visible_modeling_positions(world, node, NODE) else { return Ok(None); };
            if !capture(world, run, "standalone-glb-skin-modeling-rest.png")? { return Ok(None); }
            run.skin.before = positions;
            run.steps.get_mut("standalone_glb_playing_before_modeling").ok_or("缺少播放前回执")?["restored"] = json!({
                "animation_stopped":true,"local_transform":true,"propagated_world_transform":true,"morph_weight":morph,
                "visible_modeling_surface":true,"screenshot":"standalone-glb-skin-modeling-rest.png",
            });
            Stage::FindPoint
        }
        Stage::FindPoint => {
            if !world.resource::<MeshEditState>().input_ready() { return Ok(None); }
            let node = model_node(world).ok_or("拾取验收缺少同版 Scene0 节点")?;
            let weight = run.skin.rest_morph.ok_or("拾取验收缺少文件默认形态")?;
            let Some(pick) = run.skin.pick_probe.advance(world, &run.skin.original, NODE, node, weight)? else { return Ok(None); };
            run.skin.cursor = pick.cursor;
            run.skin.pick = Some(pick);
            Stage::PickPoint
        }
        Stage::PickPoint => {
            if run.skin.pointer.is_some_and(|(_, frame)| frame == 1) {
                run.skin.pick_press_serial = world.resource::<MeshEditState>().validation_pick_press().0;
            }
            let point = run.skin.pick.as_ref().ok_or("缺少静置形态拾取目标")?.cursor;
            if !crate::ui::file_manager_validation::pointer_click(world, &mut run.skin.pointer,
                window, point, MouseButton::Left) { return Ok(None); }
            Stage::Selected
        }
        Stage::Selected => {
            let pick = run.skin.pick.as_ref().ok_or("缺少静置形态拾取目标")?;
            let state = world.resource::<MeshEditState>();
            if !state.selected_only(MeshElementKind::Vertex, pick.index) {
                let (sequence, handled, context) = state.validation_pick_press();
                if sequence != run.skin.pick_press_serial && handled == sequence
                    || run.stage_started.elapsed() > std::time::Duration::from_secs(5) {
                    return Err(format!("静置形态顶点未被真实窗口选中：目标 {}、当前数量 {}、输入 {sequence}/{handled}；{context}",
                        pick.index, state.selected_count()));
                }
                return Ok(None);
            }
            key(world, window, KeyCode::KeyG, Key::Character("g".into()), None);
            Stage::Move
        }
        Stage::Move | Stage::MoveAgain => {
            if !world.resource::<MeshEditState>().moving() { return Ok(None); }
            if stage == Stage::Move {
                let pick = run.skin.pick.as_ref().ok_or("缺少静置形态拾取目标")?;
                let Some(error) = skin_pick::handle_error(world, pick.world) else { return Ok(None); };
                if error > 1e-4 { return Err(format!("静置形态移动手柄偏离所选顶点 {error}")); }
                if !capture(world, run, "standalone-glb-skin-morph-pick.png")? { return Ok(None); }
                let pick = run.skin.pick.as_ref().expect("已核对静置形态拾取目标");
                run.steps.get_mut("standalone_glb_playing_before_modeling").ok_or("缺少播放前回执")?["restored"]["morph_pick"] = json!({
                    "source_vertex":pick.source_vertex,"selected_vertex":pick.index,"world":pick.world.to_array(),
                    "cursor":pick.cursor.to_array(),"displaced_logical_pixels":pick.displaced_pixels,
                    "projection_error_pixels":pick.projection_error_pixels,"handle_error":error,
                    "real_mouse_selected":true,"screenshot":"standalone-glb-skin-morph-pick.png",
                });
            }
            if stage == Stage::Move { Stage::Preview } else { Stage::Confirm }
        }
        Stage::Preview | Stage::Confirm => {
            if !world.resource::<MeshEditState>().moving() { return Err("蒙皮网格移动意外退出".into()); }
            if !cursor_ready(world, window, run.skin.cursor + DVec2::new(35.0, 15.0)) { return Ok(None); }
            if surface(world).is_none_or(|surface| !surface.original_skin_hidden
                || !surface.visible_unskinned || surface.positions == run.skin.before) { return Ok(None); }
            if stage == Stage::Preview {
                if !capture(world, run, "standalone-glb-skin-drag.png")? { return Ok(None); }
                key(world, window, KeyCode::Escape, Key::Escape, None);
                Stage::Restore
            } else {
                key(world, window, KeyCode::Enter, Key::Enter, None);
                Stage::Committed
            }
        }
        Stage::Restore => {
            if world.resource::<MeshEditState>().moving()
                || surface(world).is_none_or(|surface| surface.positions != run.skin.before) { return Ok(None); }
            // 取消后旧手势的表面可能还在交接。与静态网格一样，等文档重新接管画面再按 G。
            let animation = world.resource::<super::AnimationEditorState>();
            if animation.busy() || animation.sessions.get(&run.assets.join(PATH)).is_none_or(|session|
                session.cursor != run.skin.history || !author::modeling_document_ready(world, session))
            { return Ok(None); }
            Stage::Restart
        }
        Stage::Restart => {
            if !cursor_ready(world, window, run.skin.cursor) { return Ok(None); }
            key(world, window, KeyCode::KeyG, Key::Character("g".into()), None);
            Stage::MoveAgain
        }
        Stage::Committed => {
            let animation = world.resource::<super::AnimationEditorState>();
            let Some(session) = animation.sessions.get(&run.assets.join(PATH)) else { return Ok(None); };
            let preview = world.resource::<super::AssetPreviewState>();
            // 建模期间由局部表面接管画面，沿用普通 GLB 验收的文档与手势交接条件。
            let ready = super::author::modeling_document_ready(world, session);
            let visible = surface(world);
            // 画面交接失败时记录真实历史、显示和编辑器反馈，区分事务与渲染票据。
            run.steps.insert("standalone_glb_skin_commit_diagnostic".into(), json!({
                "animation_busy": animation.busy(), "history_cursor": session.cursor,
                "expected_cursor": run.skin.history + 1, "modeling_document_ready": ready,
                "visible_surface": visible.is_some(),
                "visible_positions_changed": visible.as_ref().is_some_and(|surface| surface.positions != run.skin.before),
                "visible_unskinned": visible.as_ref().is_some_and(|surface| surface.visible_unskinned),
                "preview_status": preview.status,
                "editor_status": world.get_resource::<crate::resources::SceneEditorState>().map(|editor| &editor.status),
            }));
            if animation.busy() || session.cursor != run.skin.history + 1
                || !ready {
                return Ok(None);
            }
            let Some(surface) = surface(world) else { return Ok(None); };
            if surface.positions == run.skin.before { return Ok(None); }
            run.skin.after = surface.positions;
            if !world.resource::<MeshEditState>().active() { return Err("蒙皮建模确认后工作台意外退出".into()); }
            key_state(world, window, KeyCode::ControlLeft, Key::Control, ButtonState::Pressed);
            key_state(world, window, KeyCode::KeyZ, Key::Character("z".into()), ButtonState::Pressed);
            Stage::ReleaseUndo
        }
        Stage::ReleaseUndo => {
            key_state(world, window, KeyCode::KeyZ, Key::Character("z".into()), ButtonState::Released);
            key_state(world, window, KeyCode::ControlLeft, Key::Control, ButtonState::Released);
            Stage::Undone
        }
        Stage::Undone => {
            let animation = world.resource::<super::AnimationEditorState>();
            let Some(session) = animation.sessions.get(&run.assets.join(PATH)) else { return Ok(None); };
            if animation.busy() || session.cursor != run.skin.history
                || !super::author::modeling_document_ready(world, session)
                || surface(world).is_none_or(|surface| surface.positions != run.skin.before
                    || !surface.original_skin_hidden || !surface.visible_unskinned) { return Ok(None); }
            key_state(world, window, KeyCode::ControlLeft, Key::Control, ButtonState::Pressed);
            key_state(world, window, KeyCode::KeyY, Key::Character("y".into()), ButtonState::Pressed);
            Stage::ReleaseRedo
        }
        Stage::ReleaseRedo => {
            key_state(world, window, KeyCode::KeyY, Key::Character("y".into()), ButtonState::Released);
            key_state(world, window, KeyCode::ControlLeft, Key::Control, ButtonState::Released);
            Stage::Redone
        }
        Stage::Redone => {
            let animation = world.resource::<super::AnimationEditorState>();
            let Some(session) = animation.sessions.get(&run.assets.join(PATH)) else { return Ok(None); };
            if animation.busy() || session.cursor != run.skin.history + 1
                || !super::author::modeling_document_ready(world, session)
                || surface(world).is_none_or(|surface| surface.positions != run.skin.after
                    || !surface.original_skin_hidden || !surface.visible_unskinned) { return Ok(None); }
            Stage::CheckDisk
        }
        Stage::CheckDisk => {
            if !source_unchanged(run, "蒙皮建模草稿提前改写了源文件")? { return Ok(None); }
            key(world, window, KeyCode::Tab, Key::Tab, None);
            Stage::DraftExit
        }
        Stage::DraftExit => {
            if world.resource::<MeshEditState>().active() { return Ok(None); }
            let editor = world.resource::<super::AnimationEditorState>();
            let Some(session) = editor.sessions.get(&run.assets.join(PATH)) else { return Ok(None); };
            if editor.playing { return Err("退出建模后用户尚未播放，动画已自行恢复，需检查来源".into()); }
            if editor.busy() || !session.dirty() || session.cursor != run.skin.history + 1 {
                return Ok(None);
            }
            let Some(surface) = bound_surface(world, run).map(|(_, _, _, surface)| surface)
                .or_else(|| surface(world)) else { return Ok(None); };
            if !surface.visible_skinned || !surface.in_view || surface.positions != run.skin.after { return Ok(None); }
            if !capture(world, run, "standalone-glb-skin-unsaved-rest.png")? { return Ok(None); }
            Stage::DraftPlay
        }
        Stage::DraftPlay => {
            if run.click.is_none() && world.resource::<super::AnimationEditorState>().playing {
                return Err("点击播放前动画已自行恢复，需检查来源".into());
            }
            if !click_animation(world, run, window, super::AnimationCommand::TogglePlayback) { return Ok(None); }
            Stage::DraftPlaying
        }
        Stage::DraftPlaying => {
            let editor = world.resource::<super::AnimationEditorState>();
            let Some(session) = editor.sessions.get(&run.assets.join(PATH)) else { return Ok(None); };
            if editor.busy() || !session.dirty() || session.cursor != run.skin.history + 1 { return Ok(None); }
            let Some((time, rotation, morph, positions)) = playing_surface(world, run, Some(&run.skin.after)) else { return Ok(None); };
            let (first_time, first_rotation, first_morph) = *run.skin.draft_play.get_or_insert((time, rotation, morph));
            if first_time == time || first_rotation.abs_diff_eq(rotation, 1e-5)
                || (first_morph - morph).abs() < 1e-5 { return Ok(None); }
            if !capture(world, run, "standalone-glb-skin-unsaved-playing.png")? { return Ok(None); }
            run.steps.insert("standalone_glb_unsaved_draft_playback".into(), json!({
                "source":PATH,"dirty":true,"history_cursor":run.skin.history + 1,
                "joint":JOINT,"times":[first_time,time],"rotations":[first_rotation.to_array(),rotation.to_array()],
                "default_morph":run.skin.rest_morph,"morph_weights":[first_morph,morph],
                "visible_skinned":true,"draft_positions":positions,
                "screenshot":"standalone-glb-skin-unsaved-playing.png",
            }));
            Stage::DraftReenter
        }
        Stage::DraftReenter => {
            let selection = world.resource::<feathrise_editor_animation_model::request::GlbTreeSelection>();
            if !selection.item.is_some_and(|item| item.kind == ContentKind::Node && item.id == NODE) { return Ok(None); }
            if playing_surface(world, run, Some(&run.skin.after)).is_none() { return Ok(None); }
            if !world.query_filtered::<&RelativeCursorPosition, With<AssetPreviewCanvas>>()
                .single(world).is_ok_and(|position| position.cursor_over()) {
                move_cursor(world, window, run.skin.cursor);
                return Ok(None);
            }
            key(world, window, KeyCode::Tab, Key::Tab, None);
            Stage::DraftBase
        }
        Stage::DraftBase => {
            if !world.resource::<MeshEditState>().input_ready() { return Ok(None); }
            let editor = world.resource::<super::AnimationEditorState>();
            let Some(session) = editor.sessions.get(&run.assets.join(PATH)) else { return Ok(None); };
            if editor.playing || editor.busy() || !session.dirty() || session.cursor != run.skin.history + 1 { return Ok(None); }
            let Some(rest) = original_joint(world, true) else { return Ok(None); };
            let expected = run.skin.rest.ok_or("缺少原始关节静置状态")?;
            if !same_transform(rest.0, expected.0) || !rest.1.abs_diff_eq(expected.1, 1e-4) { return Ok(None); }
            let Some(morph) = model_node(world).and_then(|node| node_morph(world, node)) else { return Ok(None); };
            if (morph - run.skin.rest_morph.ok_or("缺少原始形态权重")?).abs() > 1e-5 { return Ok(None); }
            let Some(surface) = surface(world) else { return Ok(None); };
            if !surface.original_skin_hidden || !surface.visible_unskinned || surface.positions != run.skin.after { return Ok(None); }
            if !capture(world, run, "standalone-glb-skin-unsaved-reentered.png")? { return Ok(None); }
            run.steps.get_mut("standalone_glb_unsaved_draft_playback").ok_or("缺少未保存草稿播放回执")?["reentered"] = json!({
                "animation_stopped":true,"restored_local_and_world":true,"morph_weight":morph,"draft_positions":true,
                "screenshot":"standalone-glb-skin-unsaved-reentered.png",
            });
            Stage::DraftDisk
        }
        Stage::DraftDisk => {
            if !source_unchanged(run, "未保存草稿播放期间源文件被改写")? { return Ok(None); }
            run.steps.get_mut("standalone_glb_unsaved_draft_playback").ok_or("缺少未保存草稿播放回执")?["source_unchanged"] = json!(true);
            key_state(world, window, KeyCode::ControlLeft, Key::Control, ButtonState::Pressed);
            key_state(world, window, KeyCode::KeyS, Key::Character("s".into()), ButtonState::Pressed);
            Stage::ReleaseSave
        }
        Stage::ReleaseSave => {
            key_state(world, window, KeyCode::KeyS, Key::Character("s".into()), ButtonState::Released);
            key_state(world, window, KeyCode::ControlLeft, Key::Control, ButtonState::Released);
            Stage::Saved
        }
        Stage::Saved => {
            let path = run.assets.join(PATH);
            let animation = world.resource::<super::AnimationEditorState>();
            let Some((_, receipt)) = animation.project_save_receipt.as_ref().filter(|(source, _)| *source == path) else { return Ok(None); };
            receipt.as_ref().map_err(Clone::clone)?;
            if animation.busy() || animation.sessions.get(&path).is_none_or(|session| session.dirty()) { return Ok(None); }
            if run.skin.readback.is_none() {
                let original = run.skin.original.clone();
                let positions = run.skin.after.clone();
                run.skin.readback = Some(IoTaskPool::get().spawn(async move {
                    let saved = fs::read(path).map_err(|error| error.to_string())?;
                    verify_skin(&original, &saved, &positions, &[0.5])
                }));
            }
            let Some(result) = run.skin.readback.as_mut().and_then(check_ready) else { return Ok(None); };
            let disk = result?;
            run.skin.readback = None;
            run.steps.insert("standalone_glb_skin_mesh_saved".into(), json!({
                "path":PATH,"source_untouched_before_save":true,"save_receipt":{"Ok":null},
                "preview_changed":true,"escape_restored":true,"undo_redo_restored":true,"disk":disk,
            }));
            Stage::Exit
        }
        Stage::Exit => {
            if !world.resource::<MeshEditState>().active() { return Ok(None); }
            key(world, window, KeyCode::Tab, Key::Tab, None);
            Stage::ExitReady
        }
        Stage::ExitReady => {
            if world.resource::<MeshEditState>().active()
                || surface(world).is_none_or(|surface| !surface.visible_skinned || surface.positions != run.skin.after) {
                return Ok(None);
            }
            if !capture(world, run, "standalone-glb-skin-restored.png")? { return Ok(None); }
            run.steps.get_mut("standalone_glb_skin_mesh_saved").unwrap()["skin_binding_restored"] = json!(true);
            run.skin.tab = author::active_file(world, PATH);
            Stage::Close
        }
        Stage::Close => {
            let tab = run.skin.tab.ok_or("缺少蒙皮建模标签身份")?;
            if !click(world, run, window, |action: &super::AssetPreviewWorkspaceAction| {
                *action == super::AssetPreviewWorkspaceAction::CloseTab(tab)
            }) { return Ok(None); }
            Stage::Closed
        }
        Stage::Closed => {
            if world.resource::<super::AssetPreviewWorkspace>().tabs().any(|entry| Some(entry.id) == run.skin.tab) {
                return Ok(None);
            }
            if !world.resource::<SceneEditorSidebarState>().assets_browser_visible()
                && !click(world, run, window, |button: &SceneEditorSidebarTabButton| {
                    button.0 == EditorSidebarTab::Navigator(EditorNavigatorTab::Assets)
                }) { return Ok(None); }
            Stage::Reopen(false)
        }
        Stage::Reopened => {
            if author::active_file(world, PATH).is_none_or(|tab| Some(tab) == run.skin.tab) {
                return Ok((run.stage_started.elapsed() > std::time::Duration::from_millis(650))
                    .then_some(Stage::Reopen(false)));
            }
            let Some(morph) = model_node(world).and_then(|node| node_morph(world, node)) else { return Ok(None); };
            if (morph - run.skin.rest_morph.ok_or("缺少原始形态权重")?).abs() > 1e-5 { return Ok(None); }
            if surface(world).is_none_or(|surface| !surface.visible_skinned || surface.positions != run.skin.after) {
                return Ok(None);
            }
            if !capture(world, run, "standalone-glb-skin-reopened.png")? { return Ok(None); }
            run.steps.get_mut("standalone_glb_skin_mesh_saved").unwrap()["reopened_skin_and_geometry"] = json!(true);
            run.steps.get_mut("standalone_glb_skin_mesh_saved").unwrap()["reopened_morph_weight"] = json!(morph);
            Stage::Complete
        }
        Stage::Complete => return Ok(None),
    };
    Ok(Some(next))
}

/// 新形态默认权重为零，重开时原模型仍须有完整的皮肤绑定和保存时的基础网格。
pub(super) fn reopened_morph(world: &mut World, run: &mut Run, window: Entity) -> Result<bool, String> {
    // 重开会恢复上次的时间轴，即使暂停，动作预览也会隐藏原模型。
    // 查验静置骨架前先通过正式关闭按钮退出预览，避免相机回读期间原件被替换。
    if world.resource::<super::AnimationEditorState>().timeline_shown() {
        click(world, run, window, |_: &AnimationTimelineClose| true);
        return Ok(false);
    }
    let Some((joint, _)) = original_joint(world, true) else { return Ok(false); };
    let Some(shown) = surface(world) else { return Ok(false); };
    if !same_transform(joint, run.skin.rest.ok_or("缺少形态键编辑前的骨骼姿态")?.0)
        || !shown.in_view || !shown.visible_skinned || shown.positions != run.skin.after {
        return Ok(false);
    }
    capture(world, run, "standalone-glb-skin-morph-reopened.png")
}

/// 从 GLB 树选中真实源片段，再通过属性栏打开时间轴。仅翻页浏览不会获得写入资格。
pub(super) fn select_clip(world: &mut World, run: &mut Run, window: Entity, model: &str, id: usize) -> bool {
    let path = run.assets.join(model);
    let row = visible(world, |row: &GlbTreeRow| row.path == path
        && row.item == (ContentItem { kind: ContentKind::Animation, id }));
    if row.is_none() { collapse_skeleton(world, run, window); return false; }
    click_entity(world, run, window, row)
}

pub(super) fn clip_selected(world: &World, run: &Run, model: &str, id: usize) -> bool {
    let selected = world.resource::<feathrise_editor_animation_model::request::GlbTreeSelection>();
    selected.path.as_deref() == Some(run.assets.join(model).as_path())
        && selected.item == Some(ContentItem { kind: ContentKind::Animation, id })
}

pub(super) fn open_clip(world: &mut World, run: &mut Run, window: Entity, id: usize) -> bool {
    if !clip_selected(world, run, PATH, id) { return false; }
    let revision = world.resource::<feathrise_editor_animation_model::request::GlbTreeSelection>().revision;
    let button = visible(world, |bound: &OpenTreeClip| bound.0 == revision);
    super::character::click_control(world, run, window, button)
}

pub(super) fn collapse_skeleton(world: &mut World, run: &mut Run, window: Entity) {
    let binding = gltf_tree::validation_node_row(world, 0)
        .and_then(|entity| world.get::<gltf_tree::Slot>(entity)?.bound)
        .map(|(revision, raw, ..)| (revision, raw));
    if let Some(binding) = binding {
        // 通过真实展开按钮暴露动作与网格行，不能直接修改树选区。
        click(world, run, window, |branch: &crate::ui::gltf_browser::PlacementTreeExpander| branch.asset_binding() == Some(binding));
    }
}

fn same_transform(left: Transform, right: Transform) -> bool {
    left.translation.abs_diff_eq(right.translation, 1e-5)
        && left.rotation.abs_diff_eq(right.rotation, 1e-5)
        && left.scale.abs_diff_eq(right.scale, 1e-5)
}

fn original_joint(world: &World, require_visible: bool) -> Option<(Transform, Mat4)> {
    let preview = world.resource::<super::AssetPreviewState>();
    let entity = preview.model.as_ref()?.scene_nodes.get(&JOINT)?.entity;
    if require_visible && !world.get::<InheritedVisibility>(entity)?.get() { return None; }
    let local = *world.get::<Transform>(entity)?;
    let global = world.get::<GlobalTransform>(entity)?.to_matrix();
    let parent = world.get::<ChildOf>(entity)?.parent();
    let parent = world.get::<GlobalTransform>(parent)?.to_matrix();
    (parent * local.to_matrix()).abs_diff_eq(global, 1e-4).then_some((local, global))
}

fn node_morph(world: &World, node: Entity) -> Option<f32> {
    let [weight] = world.get::<MorphWeights>(node)?.weights() else { return None; };
    Some(*weight)
}

/// 两个实窗专项都只读当前文件真正显示的蒙皮容器，不能以后台姿态或隐藏原树作为画面回执。
pub(crate) fn embedded_frame<'a>(world: &'a World, assets: &std::path::Path, path: &str)
    -> Option<(&'a BindingState, usize, &'a feathrise_editor_animation_model::preview::Pose, Entity)>
{
    let editor = world.resource::<super::AnimationEditorState>();
    let session = editor.current()?;
    if editor.source()? != assets.join(path).as_path() { return None; }
    let preview = world.resource::<super::AssetPreviewState>();
    let model = preview.model.as_ref()?;
    let shown = preview.displayed_model_document(&session.document)?;
    let runtime = world.resource::<PreviewRuntime>();
    let pose = runtime.published_pose.as_ref().filter(|pose| pose.matches_session(session))?;
    let binding = world.resource::<BindingState>();
    let identity = binding.identity.as_ref()?;
    let super::AssetPreviewContent::Model { handle, .. } = &preview.content else { return None; };
    if !binding.embedded()
        || identity.source != assets.join(path) || identity.model != path
        || identity.revision != editor.source_revision() || identity.request != editor.model_binding_revision
        || identity.embedded_generation != Some(model.generation) || shown.generation != model.generation
        || !identity.target.as_ref()?.matches(&session.document, shown.root, shown.generation)
        || identity.target.as_ref()?.scene.id() != shown.scene.id()
        || handle.id() != shown.scene.id() || binding.handle.as_ref()?.id() != shown.scene.id()
        || runtime.in_place_hidden_scene != Some(shown.root) { return None; }
    let root = runtime.weight_frame_root(binding, path)?;
    if !world.get::<InheritedVisibility>(root)?.get() { return None; }
    Some((binding, runtime.front, pose, root))
}

pub(super) fn bound_surface(world: &World, run: &Run) -> Option<(f32, Quat, f32, Surface)> {
    let (binding, front, pose, _) = embedded_frame(world, &run.assets, PATH)?;
    let joint = binding.node(front, JOINT)?;
    let transform = *world.get::<Transform>(joint)?;
    if !world.get::<InheritedVisibility>(joint)?.get()
        || !same_transform(transform, *pose.local.get(JOINT)?) { return None; }
    let node = binding.model_node(front, NODE)?;
    let morph = node_morph(world, node)?;
    let [expected_morph] = pose.morph_weights.get(&NODE)?.as_slice() else { return None; };
    if (morph - expected_morph).abs() > 1e-5 { return None; }
    let surface = surface_at(world, node, NODE)?;
    if !surface.visible_skinned || !surface.in_view { return None; }
    Some((pose.time, transform.rotation, morph, surface))
}

fn playing_surface(world: &World, run: &Run, expected: Option<&[[f32; 3]]>) -> Option<(f32, Quat, f32, Vec<[f32; 3]>)> {
    if !world.resource::<super::AnimationEditorState>().playing { return None; }
    let (time, rotation, morph, surface) = bound_surface(world, run)?;
    if rotation.dot(run.skin.rest?.0.rotation).abs() > 0.99999
        || (morph - run.skin.rest_morph?).abs() < 0.01
        || expected.is_some_and(|expected| surface.positions.as_slice() != expected) { return None; }
    Some((time, rotation, morph, surface.positions))
}

fn model_node(world: &World) -> Option<Entity> {
    author::fixture_model(world, Fixture::Skinned).map(|(_, node)| node)
}

pub(super) struct Surface {
    pub(super) entity: Entity,
    positions: Vec<[f32; 3]>,
    original_skin_hidden: bool,
    visible_unskinned: bool,
    pub(super) visible_skinned: bool,
    pub(super) in_view: bool,
}

fn surface(world: &World) -> Option<Surface> {
    surface_at(world, model_node(world)?, NODE)
}

/// 两条验收路径都等待真实静置表面接管原蒙皮，并且已通过相机可见性检查。
pub(crate) fn visible_modeling_positions(world: &World, node: Entity, joints: usize) -> Option<Vec<[f32; 3]>> {
    let surface = surface_at(world, node, joints)?;
    (surface.original_skin_hidden && surface.visible_unskinned && surface.in_view).then_some(surface.positions)
}

pub(super) fn surface_at(world: &World, node: Entity, joints: usize) -> Option<Surface> {
    let mut pending = vec![node];
    let meshes = world.resource::<Assets<Mesh>>();
    let mut original_skin_hidden = false;
    let mut current = None;
    while let Some(entity) = pending.pop() {
        if let Some(children) = world.get::<Children>(entity) { pending.extend(children.iter()); }
        let visible = world.get::<InheritedVisibility>(entity).is_some_and(|state| state.get());
        let skinned = world.get::<SkinnedMesh>(entity).is_some_and(|binding| binding.joints.len() == joints);
        original_skin_hidden |= skinned && !visible;
        let Some(mesh) = world.get::<Mesh3d>(entity).and_then(|handle| meshes.get(&handle.0)) else { continue; };
        if !visible { continue; }
        let bevy::mesh::VertexAttributeValues::Float32x3(positions) = mesh.attribute(Mesh::ATTRIBUTE_POSITION)? else { return None; };
        let unskinned = !skinned && mesh.attribute(Mesh::ATTRIBUTE_JOINT_INDEX).is_none()
            && mesh.attribute(Mesh::ATTRIBUTE_JOINT_WEIGHT).is_none();
        let in_view = world.get::<ViewVisibility>(entity).is_some_and(|visible| visible.get());
        current = Some((entity, positions.clone(), unskinned, skinned, in_view));
    }
    let (entity, positions, visible_unskinned, visible_skinned, in_view) = current?;
    Some(Surface { entity, positions, original_skin_hidden, visible_unskinned, visible_skinned, in_view })
}

pub(super) fn verify_skin(original: &[u8], saved: &[u8], expected: &[[f32; 3]], defaults: &[f32]) -> Result<Value, String> {
    let old = gltf::Gltf::from_slice(original).map_err(|error| error.to_string())?;
    let new = gltf::Gltf::from_slice(saved).map_err(|error| error.to_string())?;
    let old_bin = old.blob.as_deref().ok_or("蒙皮夹具缺少 BIN")?;
    let new_bin = new.blob.as_deref().ok_or("蒙皮保存缺少 BIN")?;
    let old_node = old.nodes().nth(NODE).ok_or("蒙皮夹具缺少节点")?;
    let new_node = new.nodes().nth(NODE).ok_or("蒙皮保存缺少节点")?;
    let old_mesh = old_node.mesh().ok_or("夹具缺少蒙皮网格")?;
    let new_mesh = new_node.mesh().ok_or("保存后缺少蒙皮网格")?;
    let old_default = old_node.weights().or_else(|| old_mesh.weights()).ok_or("夹具缺少默认形态权重")?;
    let new_default = new_node.weights().or_else(|| new_mesh.weights()).ok_or("保存后缺少默认形态权重")?;
    let old_primitive = old_mesh.primitives().next().ok_or("夹具缺少蒙皮图元")?;
    let new_primitive = new_mesh.primitives().next().ok_or("保存后缺少蒙皮图元")?;
    let before = old_primitive.reader(|_| Some(old_bin));
    let after = new_primitive.reader(|_| Some(new_bin));
    let old_positions: Vec<_> = before.read_positions().ok_or("夹具缺少顶点")?.collect();
    let positions: Vec<_> = after.read_positions().ok_or("保存后缺少顶点")?.collect();
    let same_joints = before.read_joints(0).zip(after.read_joints(0))
        .is_some_and(|(a, b)| a.into_u16().eq(b.into_u16()));
    let same_weights = before.read_weights(0).zip(after.read_weights(0))
        .is_some_and(|(a, b)| a.into_f32().eq(b.into_f32()));
    let same_morph = before.read_morph_targets().next().zip(after.read_morph_targets().next())
        .is_some_and(|((a, _, _), (b, _, _))| a.zip(b).is_some_and(|(a, b)| a.eq(b)));
    let old_json: Value = serde_json::from_slice(&gltf::binary::Glb::from_slice(original).map_err(|error| error.to_string())?.json)
        .map_err(|error| error.to_string())?;
    let new_json: Value = serde_json::from_slice(&gltf::binary::Glb::from_slice(saved).map_err(|error| error.to_string())?.json)
        .map_err(|error| error.to_string())?;
    let old_skin = old_node.skin().ok_or("夹具缺少蒙皮绑定")?;
    let new_skin = new_node.skin().ok_or("保存后缺少蒙皮绑定")?;
    let same_inverse_bind = old_skin.reader(|_| Some(old_bin)).read_inverse_bind_matrices()
        .zip(new_skin.reader(|_| Some(new_bin)).read_inverse_bind_matrices())
        .is_some_and(|(a, b)| a.eq(b));
    // 采样器编号不变也可能改指其他缓冲，直接比对夹具首通道的时间和关节旋转。
    let rotation_keys = |document: &gltf::Gltf| {
        let channel = document.animations().next()?.channels().next()?;
        let reader = channel.reader(|_| document.blob.as_deref());
        let gltf::animation::util::ReadOutputs::Rotations(values) = reader.read_outputs()? else { return None; };
        Some((reader.read_inputs()?.collect::<Vec<_>>(), values.into_f32().collect::<Vec<_>>()))
    };
    if rotation_keys(&old).zip(rotation_keys(&new)).is_none_or(|(a, b)| a != b) {
        return Err("蒙皮模型保存改变了原关节旋转关键帧".into());
    }
    if positions != expected || positions == old_positions || !same_joints || !same_weights || !same_morph
        || old_default != [0.5] || new_default != defaults || !same_inverse_bind
        || old_skin.index() != new_skin.index() || old_json["skins"] != new_json["skins"]
        || old_skin.joints().len() != NODE || old_json["nodes"] != new_json["nodes"]
        || !new_bin.starts_with(old_bin) {
        return Err("蒙皮建模保存未保留关节、权重、逆绑定、形态键或动画".into());
    }
    if defaults.len() == 1 {
        if old_json["animations"] != new_json["animations"] { return Err("蒙皮建模保存改变了原动画".into()); }
    } else {
        // 追加目标会扩展权重轨道，原关节旋转轨道保持不动，旧形态的两个样本仍分别为 0.5 和 0.9。
        let first = &old_json["animations"][0];
        let saved = &new_json["animations"][0];
        let clip = new.animations().next().ok_or("新建形态键后缺少原动画")?;
        let channel = clip.channels().nth(1).ok_or("形态键动画通道丢失")?;
        let reader = channel.reader(|_| Some(new_bin));
        let Some(gltf::animation::util::ReadOutputs::MorphTargetWeights(weights)) = reader.read_outputs()
            else { return Err("形态键动画输出类型错误".into()); };
        if new.animations().len() != 1 || clip.channels().count() != 2
            || first["channels"][0] != saved["channels"][0] || first["samplers"][0] != saved["samplers"][0]
            || first["channels"][1]["target"] != saved["channels"][1]["target"]
            || channel.sampler().interpolation() != gltf::animation::Interpolation::Linear
            || !reader.read_inputs().is_some_and(|times| times.eq([0.0, 1.0]))
            || !weights.into_f32().eq([0.5, 0.0, 0.9, 0.0])
        { return Err("新建形态键改变了骨骼动画或未按关键帧扩展权重轨道".into()); }
    }
    Ok(json!({"source_after_sha256":sha256(saved),"positions":positions,
        "default_morph":new_default,
        "preserved":["JOINTS_0","WEIGHTS_0","inverse_bind","morph","morph_default","animation"]}))
}
