//! 带骨架、形态键和动画的 GLB 通过公共点边面工作台建模，并核对真实渲染与落盘。

use super::{Run, asset_row, capture, click, click_entity, evidence::sha256, key, move_cursor};
use super::super::{gltf_tree, types::AssetPreviewCanvas};
use crate::{
    authoring::mesh_edit::MeshEditState,
    standalone::validation_fixture::key_state,
    ui::{sidebars::{EditorNavigatorTab, EditorSidebarTab, SceneEditorSidebarState, SceneEditorSidebarTabButton},
        vegetation_preset_editor::VegetationPresetEditorState},
};
use bevy::{
    gltf::gltf,
    input::{ButtonState, keyboard::Key},
    math::DVec2,
    mesh::skinning::SkinnedMesh,
    prelude::*,
    tasks::{IoTaskPool, Task, futures::check_ready},
    ui::{RelativeCursorPosition, UiGlobalTransform},
};
use feathrise_editor_core::view_projection::ViewProjection;
use serde_json::{Value, json};
use std::fs;

pub(super) const PATH: &str = "roles/nested/z-skin.glb";
const NODE: usize = 49;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Stage {
    Assets, Open(bool), Ready, Select, Enter, Base, Selected, Move, Preview, Restore,
    Restart, MoveAgain, Confirm, Committed, ReleaseUndo, Undone, ReleaseRedo, Redone,
    CheckDisk, ReleaseSave, Saved, Exit,
    ExitReady, Close, Closed, Reopen(bool), Reopened, Complete,
}

pub(super) struct Witness {
    original: Vec<u8>,
    cursor: DVec2,
    history: usize,
    tab: Option<u64>,
    before: Vec<[f32; 3]>,
    after: Vec<[f32; 3]>,
    readback: Option<Task<Result<Value, String>>>,
}

impl Witness {
    pub(super) fn new(original: Vec<u8>) -> Self {
        Self { original, cursor: DVec2::ZERO, history: 0, tab: None,
            before: Vec::new(), after: Vec::new(), readback: None }
    }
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
            if active_file(world).is_none() || model_node(world).is_none() {
                return Ok((run.stage_started.elapsed() > std::time::Duration::from_millis(650))
                    .then_some(Stage::Open(false)));
            }
            if !world.resource::<SceneEditorSidebarState>().scene_tree_visible()
                && !click(world, run, window, |button: &SceneEditorSidebarTabButton| {
                    button.0 == EditorSidebarTab::Navigator(EditorNavigatorTab::SceneTree)
                }) { return Ok(None); }
            Stage::Select
        }
        Stage::Select => {
            if let Some(row) = gltf_tree::validation_node_row(world, NODE) {
                if !click_entity(world, run, window, Some(row)) { return Ok(None); }
                Stage::Enter
            } else {
                let binding = gltf_tree::validation_node_row(world, 0)
                    .and_then(|entity| world.get::<gltf_tree::Slot>(entity)?.bound)
                    .map(|(revision, raw, ..)| (revision, raw));
                let Some(binding) = binding else { return Ok(None); };
                // 大骨架分支收起后，通过实际树行选择网格节点。
                click(world, run, window, |branch: &gltf_tree::Branch| branch.bound == Some(binding));
                return Ok(None);
            }
        }
        Stage::Enter => {
            let selection = world.resource::<feathrise_editor_animation_model::request::GlbTreeSelection>();
            if !selection.item.is_some_and(|item| item.kind == feathrise_editor_animation_model::data::ContentKind::Node
                && item.id == NODE) { return Ok(None); }
            let Some(cursor) = triangle_cursor(world) else { return Ok(None); };
            if !world.query_filtered::<&RelativeCursorPosition, With<AssetPreviewCanvas>>()
                .single(world).is_ok_and(|position| position.cursor_over()) {
                move_cursor(world, window, cursor);
                return Ok(None);
            }
            let animation = world.resource::<super::AnimationEditorState>();
            let Some(session) = animation.sessions.get(&run.assets.join(PATH)).filter(|_| !animation.busy()) else { return Ok(None); };
            run.skin.history = session.cursor;
            run.skin.cursor = cursor;
            key(world, window, KeyCode::Tab, Key::Tab, None);
            Stage::Base
        }
        Stage::Base => {
            // 编辑目标可能已认领，但异步网格尚未采用；真实快捷键此时还不能处理。
            if !world.resource::<MeshEditState>().input_ready() { return Ok(None); }
            let Some(surface) = surface(world) else { return Ok(None); };
            if !surface.original_skin_hidden || !surface.visible_unskinned { return Ok(None); }
            run.skin.before = surface.positions;
            key(world, window, KeyCode::KeyA, Key::Character("a".into()), None);
            Stage::Selected
        }
        Stage::Selected => {
            if world.resource::<MeshEditState>().selected_count() == 0 { return Ok(None); }
            key(world, window, KeyCode::KeyG, Key::Character("g".into()), None);
            Stage::Move
        }
        Stage::Move | Stage::MoveAgain => {
            if !world.resource::<MeshEditState>().moving() { return Ok(None); }
            move_cursor(world, window, run.skin.cursor + DVec2::new(35.0, 15.0));
            if stage == Stage::Move { Stage::Preview } else { Stage::Confirm }
        }
        Stage::Preview | Stage::Confirm => {
            if !world.resource::<MeshEditState>().moving() { return Err("蒙皮网格移动意外退出".into()); }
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
            let animation = world.resource::<super::AnimationEditorState>();
            if animation.busy() || animation.sessions.get(&run.assets.join(PATH))
                .is_none_or(|session| session.cursor != run.skin.history) { return Ok(None); }
            move_cursor(world, window, run.skin.cursor);
            Stage::Restart
        }
        Stage::Restart => {
            key(world, window, KeyCode::KeyG, Key::Character("g".into()), None);
            Stage::MoveAgain
        }
        Stage::Committed => {
            let animation = world.resource::<super::AnimationEditorState>();
            let Some(session) = animation.sessions.get(&run.assets.join(PATH)) else { return Ok(None); };
            let preview = world.resource::<super::AssetPreviewState>();
            // 建模期间由局部表面接管画面，沿用普通 GLB 验收的文档与手势交接条件。
            let ready = super::author::modeling_document_ready(preview, &session.document);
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
                || !super::author::modeling_document_ready(world.resource::<super::AssetPreviewState>(), &session.document)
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
                || !super::author::modeling_document_ready(world.resource::<super::AssetPreviewState>(), &session.document)
                || surface(world).is_none_or(|surface| surface.positions != run.skin.after
                    || !surface.original_skin_hidden || !surface.visible_unskinned) { return Ok(None); }
            Stage::CheckDisk
        }
        Stage::CheckDisk => {
            if run.skin.readback.is_none() {
                let path = run.assets.join(PATH);
                let baseline = sha256(&run.skin.original);
                run.skin.readback = Some(IoTaskPool::get().spawn(async move {
                    let bytes = fs::read(path).map_err(|error| error.to_string())?;
                    if sha256(&bytes) != baseline { return Err("蒙皮建模草稿提前改写了源文件".into()); }
                    Ok(Value::Null)
                }));
            }
            let Some(result) = run.skin.readback.as_mut().and_then(check_ready) else { return Ok(None); };
            result?;
            run.skin.readback = None;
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
                    verify_skin(&original, &saved, &positions)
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
            run.skin.tab = active_file(world);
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
            if active_file(world).is_none_or(|tab| Some(tab) == run.skin.tab) {
                return Ok((run.stage_started.elapsed() > std::time::Duration::from_millis(650))
                    .then_some(Stage::Reopen(false)));
            }
            if surface(world).is_none_or(|surface| !surface.visible_skinned || surface.positions != run.skin.after) {
                return Ok(None);
            }
            if !capture(world, run, "standalone-glb-skin-reopened.png")? { return Ok(None); }
            run.steps.get_mut("standalone_glb_skin_mesh_saved").unwrap()["reopened_skin_and_geometry"] = json!(true);
            Stage::Complete
        }
        Stage::Complete => return Ok(None),
    };
    Ok(Some(next))
}

fn active_file(world: &World) -> Option<u64> {
    let workspace = world.resource::<super::AssetPreviewWorkspace>();
    let active = world.resource::<VegetationPresetEditorState>();
    let tab = workspace.expanded.as_ref()?;
    (workspace.active(active.active_tab) && tab.path == PATH).then_some(tab.id)
}

fn model_node(world: &World) -> Option<Entity> {
    let preview = world.resource::<super::AssetPreviewState>();
    if !preview.render_visible || preview.selected_path.as_deref() != Some(PATH)
        || !matches!(preview.content, super::AssetPreviewContent::Model { phase: super::AssetPreviewPhase::Ready, .. }) {
        return None;
    }
    Some(preview.model.as_ref()?.scene_nodes.get(&NODE)?.entity)
}

fn triangle_cursor(world: &mut World) -> Option<DVec2> {
    let node = model_node(world)?;
    let point = world.get::<GlobalTransform>(node)?.transform_point(Vec3::new(0.138, 1.118, 0.0));
    let (canvas, layout) = world.query_filtered::<(&ComputedNode, &UiGlobalTransform), With<AssetPreviewCanvas>>()
        .single(world).ok()?;
    let (size, scale, center) = (canvas.size(), canvas.inverse_scale_factor(), layout.translation);
    let (projection, pose) = world.query_filtered::<(&Projection, &GlobalTransform),
        With<super::super::types::AssetPreviewCamera>>().single(world).ok()?;
    let normalized = ViewProjection::from_projection(projection, pose, size, scale)?.project(point)?;
    (normalized.abs().max_element() < 0.48).then_some((center + normalized * size).as_dvec2())
}

struct Surface {
    positions: Vec<[f32; 3]>,
    original_skin_hidden: bool,
    visible_unskinned: bool,
    visible_skinned: bool,
}

fn surface(world: &World) -> Option<Surface> {
    let mut pending = vec![model_node(world)?];
    let meshes = world.resource::<Assets<Mesh>>();
    let mut original_skin_hidden = false;
    let mut current = None;
    while let Some(entity) = pending.pop() {
        if let Some(children) = world.get::<Children>(entity) { pending.extend(children.iter()); }
        let visible = world.get::<InheritedVisibility>(entity).is_some_and(|state| state.get());
        let skinned = world.get::<SkinnedMesh>(entity).is_some();
        original_skin_hidden |= skinned && !visible;
        let Some(mesh) = world.get::<Mesh3d>(entity).and_then(|handle| meshes.get(&handle.0)) else { continue; };
        if !visible { continue; }
        let bevy::mesh::VertexAttributeValues::Float32x3(positions) = mesh.attribute(Mesh::ATTRIBUTE_POSITION)? else { return None; };
        let unskinned = !skinned && mesh.attribute(Mesh::ATTRIBUTE_JOINT_INDEX).is_none()
            && mesh.attribute(Mesh::ATTRIBUTE_JOINT_WEIGHT).is_none();
        current = Some((positions.clone(), unskinned, skinned));
    }
    let (positions, visible_unskinned, visible_skinned) = current?;
    Some(Surface { positions, original_skin_hidden, visible_unskinned, visible_skinned })
}

fn verify_skin(original: &[u8], saved: &[u8], expected: &[[f32; 3]]) -> Result<Value, String> {
    let old = gltf::Gltf::from_slice(original).map_err(|error| error.to_string())?;
    let new = gltf::Gltf::from_slice(saved).map_err(|error| error.to_string())?;
    let old_bin = old.blob.as_deref().ok_or("蒙皮夹具缺少 BIN")?;
    let new_bin = new.blob.as_deref().ok_or("蒙皮保存缺少 BIN")?;
    let old_node = old.nodes().nth(NODE).ok_or("蒙皮夹具缺少节点")?;
    let new_node = new.nodes().nth(NODE).ok_or("蒙皮保存缺少节点")?;
    let old_primitive = old_node.mesh().and_then(|mesh| mesh.primitives().next()).ok_or("夹具缺少蒙皮图元")?;
    let new_primitive = new_node.mesh().and_then(|mesh| mesh.primitives().next()).ok_or("保存后缺少蒙皮图元")?;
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
    if positions != expected || positions == old_positions || !same_joints || !same_weights || !same_morph
        || old_node.skin().map(|skin| skin.index()) != new_node.skin().map(|skin| skin.index())
        || old_json["skins"] != new_json["skins"] || old_json["animations"] != new_json["animations"]
        || !new_bin.starts_with(old_bin) {
        return Err("蒙皮建模保存未保留关节、权重、逆绑定、形态键或动画".into());
    }
    Ok(json!({"source_after_sha256":sha256(saved),"positions":positions,
        "preserved":["JOINTS_0","WEIGHTS_0","inverse_bind","morph","animation"]}))
}
