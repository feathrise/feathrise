//! 独占的标准 GLB 夹具，从真实网格工具栏转换，再读保存回执、二进制和重开后的编辑面。

use super::*;
use super::super::{AnimationEditorState, AssetPreviewContent, AssetPreviewPhase, AssetPreviewState,
    AssetPreviewWorkspace, AssetPreviewWorkspaceAction};
use crate::ui::{mesh_display::MeshDisplayRef, mesh_projection::Gesture};
use crate::viewport::modes::JoinAngleTrack;
use bevy::input::mouse::{MouseButtonInput, MouseMotion};
use feathrise_editor_animation_model::{data::{ContentKind, GlbStructure}, request::GlbTreeSelection};
use std::sync::atomic::AtomicBool;

#[path = "quads/tools.rs"]
mod tools;
#[path = "quads/materials.rs"]
mod materials;

const REPORT: &str = "standalone_glb_join_triangles";
const TRIANGLES: [usize; 3] = [8, 18, 12];
const QUADRANGLES: [usize; 3] = [8, 12, 6];

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(in super::super) enum Step {
    Model(tools::Tool),
    Materials(materials::Phase),
    Open(bool), Enter(bool), Select(bool), Tab(bool), Navigate(MouseButton, u8), Face(bool), All(bool), Selected(bool),
    More(bool), Start(bool), Preview(bool), Capture, Adjust, Adjusted, Cancelled, Applied,
    Release(KeyCode), Undone, Redone, Saved, Close(bool), Closed(bool),
}

fn verify(original: &[u8], disk: &[u8]) -> Result<Value, String> {
    let before = gltf::binary::Glb::from_slice(original).map_err(|e| e.to_string())?;
    let after = gltf::binary::Glb::from_slice(disk).map_err(|e| e.to_string())?;
    if before.bin != after.bin { return Err("仅合并编辑面不应改写 GLB 顶点或三角索引".into()); }
    let document = GlbStructure::from_bytes(disk)?;
    let part = document.primitive_geometry(0, 0)?;
    if part.0.len() != 8 || part.1.len() != 36 { return Err("保存后标准渲染几何数量变化".into()); }
    let groups = document.mesh_editing_data(0, &[part], &AtomicBool::new(false))?;
    if groups.stale || groups.faces.len() != 6 || groups.faces.iter().any(|face|
        face.primitive != 0 || face.triangles.len() != 2 || face.boundary.len() != 4) {
        return Err("磁盘上的 feathriseTopology 没有还原为六个有效四边面".into());
    }
    Ok(json!({"source_before_sha256":sha256(original), "source_after_sha256":sha256(disk),
        "render_binary_unchanged":true, "triangles":12, "quads":groups.faces.len()}))
}

fn shortcut(world: &mut World, window: Entity, code: KeyCode, state: ButtonState) {
    let letter = match code { KeyCode::KeyZ => "z", KeyCode::KeyY => "y", KeyCode::KeyS => "s", _ => unreachable!() };
    if state == ButtonState::Pressed { key_state(world, window, KeyCode::ControlLeft, Key::Control, state); }
    key_state(world, window, code, Key::Character(letter.into()), state);
    if state == ButtonState::Released { key_state(world, window, KeyCode::ControlLeft, Key::Control, state); }
}

pub(super) fn advance(world: &mut World, run: &mut Run, window: Entity, step: Step) -> Result<Option<Stage>, String> {
    use Step::*;
    let source = run.assets.join(QUADS);
    let edit = world.resource::<MeshEditState>();
    let animation = world.resource::<AnimationEditorState>();
    let preview = world.resource::<AssetPreviewState>();
    let session = animation.sessions.get(&source);
    let ready = |counts: [usize; 3], offset| edit.mesh_counts() == Some(counts) && !animation.busy()
        && session.is_some_and(|s| s.cursor == run.author.mesh_cursor + offset && modeling_document_ready(world, s));
    let next = match step {
        Model(tool) => return tools::advance(world, run, window, tool).map(|next| next.map(Stage::Quads)),
        Materials(phase) => return materials::advance(world, run, window, phase).map(|next| next.map(Stage::Quads)),
        Open(reopened) => {
            let row = asset_row(world, QUADS);
            if !click_entity(world, run, window, row) { return Ok(None); }
            Enter(reopened)
        }
        Enter(reopened) => {
            key(world, window, KeyCode::Enter, Key::Enter, None);
            Select(reopened)
        }
        Select(reopened) => {
            let Some(tab) = active_file(world, QUADS) else { return Ok(None); };
            if !matches!(preview.content, AssetPreviewContent::Model { phase: AssetPreviewPhase::Ready, .. }) {
                return Ok(None);
            }
            if !world.resource::<SceneEditorSidebarState>().scene_tree_visible() {
                click(world, run, window, |button: &SceneEditorSidebarTabButton|
                    button.0 == EditorSidebarTab::Navigator(EditorNavigatorTab::SceneTree));
                return Ok(None);
            }
            if reopened && Some(tab) == run.author.tab { return Err("关闭重开沿用了旧标签".into()); }
            let row = gltf_tree::validation_node_row(world, 0);
            if !click_entity(world, run, window, row) { return Ok(None); }
            run.author.tab = Some(tab);
            Tab(reopened)
        }
        Tab(false) => {
            let button = validation_mesh_button(world, Some(MeshEditAction::Toggle));
            if !click_entity(world, run, window, button) { return Ok(None); }
            Navigate(MouseButton::Right, 0)
        }
        Tab(true) => {
            if !world.resource::<GlbTreeSelection>().item.is_some_and(|item| item.kind == ContentKind::Node && item.id == 0) {
                return Ok(None);
            }
            let Some(cursor) = project_point(world, Vec3::ZERO) else { return Ok(None); };
            if !cursor_ready(world, window, cursor) { return Ok(None); }
            key(world, window, KeyCode::Tab, Key::Tab, None);
            Face(true)
        }
        Navigate(button, frame) => {
            // 首次从工具栏进入零选点状态。真实按下、移动、松开分别跨帧，确保相机捕获会被网格读取。
            if frame == 0 && (!ready(TRIANGLES, 0) || !preview.render_visible
                || world.resource::<AssetPreviewWorkspace>().restore_view
                || world.resource::<crate::resources::SceneEditorNumericScrubMouseGuard>().blocked()
                || world.resource::<ButtonInput<MouseButton>>().get_just_released().next().is_some())
            { return Ok(None); }
            if !edit.input_ready() || edit.kind != MeshElementKind::Vertex || edit.selected_count() != 0 {
                return Err(format!("网格编辑中拖动视角丢失了点模式或选区：{button:?}，阶段 {frame}"));
            }
            let nav = *world.resource::<AssetPreviewNavigation>();
            match frame {
                0 => {
                    // 从工具栏返回时布局和窗口指针可能仍在上一帧，按下前核对实际交互画布。
                    let Some(cursor) = project_point(world, Vec3::ZERO) else { return Ok(None); };
                    if !cursor_ready(world, window, cursor) || !nav.framed
                        || !world.query_filtered::<&UiInteraction, With<AssetPreviewCanvas>>()
                            .single(world).is_ok_and(|interaction| *interaction != UiInteraction::None)
                    { return Ok(None); }
                    run.author.mesh_view = nav.view;
                    move_cursor(world, window, cursor.round());
                    window_event(world, MouseButtonInput { window, button, state: ButtonState::Pressed });
                }
                1 => {
                    if nav.drag.map(|drag| drag.button()) != Some(button) {
                        return Err(format!("模型视口未捕获 {button:?} 导航"));
                    }
                    world.write_message(MouseMotion { delta: Vec2::new(32., -16.) });
                }
                2 => window_event(world, MouseButtonInput { window, button, state: ButtonState::Released }),
                _ => {
                    if nav.dragging() { return Ok(None); }
                    let before = run.author.mesh_view;
                    if button == MouseButton::Right {
                        if nav.view.yaw == before.yaw { return Err("右键拖动未旋转模型视角".into()); }
                        return Ok(Some(Stage::Quads(Navigate(MouseButton::Middle, 0))));
                    }
                    if nav.view.center == before.center { return Err("中键拖动未平移模型视角".into()); }
                    if !capture(world, run, "standalone-glb-mesh-navigation.png")? { return Ok(None); }
                    run.steps.insert("standalone_glb_mesh_navigation".into(), json!({
                        "orbit": true, "pan": true, "mode": "vertex", "selected": 0
                    }));
                    return Ok(Some(Stage::Quads(Face(false))));
                }
            }
            Navigate(button, frame + 1)
        }
        Face(reopened) => {
            if !edit.input_ready() || edit.releasing_mouse() { return Ok(None); }
            key(world, window, KeyCode::Digit3, Key::Character("3".into()), None);
            All(reopened)
        }
        All(reopened) => {
            if edit.kind != MeshElementKind::Face { return Ok(None); }
            key(world, window, KeyCode::KeyA, Key::Character("a".into()), None);
            Selected(reopened)
        }
        Selected(reopened) => {
            if reopened && run.steps.contains_key(materials::REPORT_KEY) {
                return Ok(Some(Stage::Quads(Materials(materials::Phase::Reopened))));
            }
            if reopened && run.steps.contains_key(tools::REPORT_KEY) {
                return Ok(Some(Stage::Quads(Model(tools::Tool::Reopened))));
            }
            let expected = if reopened { QUADRANGLES } else { TRIANGLES };
            if edit.mesh_counts() != Some(expected) || edit.selected_count() != expected[2] { return Ok(None); }
            if reopened {
                if !capture(world, run, "standalone-glb-join-reopened.png")? { return Ok(None); }
                let report = run.steps.get_mut(REPORT).unwrap();
                report["reopened_counts"] = json!(expected);
                report["reopened_tab"] = json!(run.author.tab);
                run.author.mesh_cursor = world.resource::<AnimationEditorState>().sessions[&source].cursor;
                Model(tools::Tool::MoreCheck)
            } else {
                run.author.mesh_cursor = session.map_or(0, |s| s.cursor);
                More(false)
            }
        }
        More(repeat) => {
            let button = validation_mesh_button(world, None);
            if !click_entity(world, run, window, button) { return Ok(None); }
            Start(repeat)
        }
        Start(repeat) => {
            let button = validation_mesh_button(world, Some(MeshEditAction::JoinTriangles));
            if !click_entity(world, run, window, button) { return Ok(None); }
            Preview(repeat)
        }
        Preview(repeat) => {
            let Some(p) = edit.quad_preview() else { return Ok(None); };
            if p.counts.is_none_or(|c| c.triangles != 12 || c.quads != 6) || p.degrees != 15 { return Ok(None); }
            if session.is_some_and(|s| s.cursor != run.author.mesh_cursor) { return Err("预览写入了历史".into()); }
            if !matches!(edit.gesture(MeshDisplayRef::from_world(world)),
                Some(Gesture::Visible(_))) { return Ok(None); }
            if repeat {
                key(world, window, KeyCode::Enter, Key::Enter, None);
                Applied
            } else {
                Capture
            }
        }
        Capture => {
            if !capture(world, run, "standalone-glb-join-preview.png")? { return Ok(None); }
            Adjust
        }
        Adjust => {
            if !click(world, run, window, |_: &JoinAngleTrack| true) { return Ok(None); }
            Adjusted
        }
        Adjusted => {
            let Some(p) = edit.quad_preview() else { return Err("点击最大面夹角时预览意外关闭".into()); };
            if p.counts.is_none() { return Ok(None); }
            if !(88..=92).contains(&p.degrees) || p.counts.is_none_or(|c| c.quads != 6) {
                return Err(format!("点击最大面夹角滑杆中点后预览不符，当前 {p:?}"));
            }
            run.steps.insert("join_preview_degrees".into(), json!(p.degrees));
            key(world, window, KeyCode::Escape, Key::Escape, None);
            Cancelled
        }
        Cancelled => {
            if !edit.input_ready() || edit.releasing_mouse() || edit.selected_count() != 12
                || edit.mesh_counts() != Some(TRIANGLES) { return Ok(None); }
            if session.is_some_and(|s| s.cursor != run.author.mesh_cursor) { return Err("取消转换留下历史".into()); }
            More(true)
        }
        Applied | Undone | Redone => {
            let (counts, offset, code) = match step {
                Applied => (QUADRANGLES, 1, KeyCode::KeyZ),
                Undone => (TRIANGLES, 0, KeyCode::KeyY),
                _ => (QUADRANGLES, 1, KeyCode::KeyS),
            };
            if !ready(counts, offset) { return Ok(None); }
            if edit.selected_count() != counts[2] { return Err(format!("转换、撤销或重做后选面不符，当前 {step:?}")); }
            shortcut(world, window, code, ButtonState::Pressed);
            Release(code)
        }
        Release(code) => {
            shortcut(world, window, code, ButtonState::Released);
            match code { KeyCode::KeyZ => Undone, KeyCode::KeyY => Redone, _ => Saved }
        }
        Saved => {
            let Some((_, receipt)) = animation.project_save_receipt.as_ref().filter(|(path, _)| *path == source)
            else { return Ok(None); };
            receipt.as_ref().map_err(Clone::clone)?;
            if animation.busy() || session.is_none_or(|s| s.dirty()) { return Ok(None); }
            if run.author.readback.is_none() {
                let original = run.author.original_quads.clone();
                run.author.readback = Some(IoTaskPool::get().spawn(async move {
                    verify(&original, &fs::read(source).map_err(|e| e.to_string())?)
                }));
            }
            let Some(result) = run.author.readback.as_mut().and_then(check_ready) else { return Ok(None); };
            run.author.readback = None;
            let mut report = result?;
            report["save_receipt"] = json!(receipt);
            report["original_tab"] = json!(run.author.tab);
            report["history_delta"] = json!(1);
            run.steps.insert(REPORT.into(), report);
            Close(false)
        }
        Close(reopened) => {
            let tab = run.author.tab.unwrap();
            if !click(world, run, window, |action: &AssetPreviewWorkspaceAction| *action == AssetPreviewWorkspaceAction::CloseTab(tab)) {
                return Ok(None);
            }
            Closed(reopened)
        }
        Closed(reopened) => {
            if world.resource::<AssetPreviewWorkspace>().tabs().any(|entry| Some(entry.id) == run.author.tab) { return Ok(None); }
            if !show_assets(world, run, window) { return Ok(None); }
            if reopened {
                run.author.tab = None;
                return Ok(Some(Stage::Nested));
            }
            Open(true)
        }
    };
    Ok(Some(Stage::Quads(next)))
}
