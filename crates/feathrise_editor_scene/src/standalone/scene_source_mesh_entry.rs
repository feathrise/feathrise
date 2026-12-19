//! 场景树显式打开源文件和原地编辑共用同一夹具。核对真实工具、镜头、保存和重新加载。

use super::{
    branch_collapsed, chosen_glb, click_control, key, mesh_instances, move_cursor, native_mesh,
    open_scene_tree, request_checked_screenshot, request_screenshot, source_roundtrip,
    right_click_tree, row_arrow, row_name, scene_row, source_glb_entry, ui_visible,
};
use crate::{
    authoring::{EditorAuthoringSession, mesh_edit::MeshEditState},
    components::{SceneEditorActionButton, SceneEditorViewport},
    types::EditorAction,
    resources::{SceneEditorState, SceneEditorViewportState},
    ui::{
        asset_preview::{AnimationEditorState, AssetPreviewState, AssetPreviewWorkspace, DocumentState,
            gltf_tree, morph_author::{Action as MorphAction, Tool as MorphTool},
            project_browser_validation::{asset_row, offset_x_field, project_row},
            rigging::{RigAction, RigLandmarkDot, RiggingState},
            validation_item_fields, weights::{TreePick, WeightEditor, draw_diagnostic, heat_covers_skin, validation_weights}},
        gltf_browser::{EditorGltfBrowserState, EditorGltfMeshSelection},
        scene_context_menu::{SceneMenuAction, visible_action_for_validation},
        scene_documents::SceneDocumentButton,
        sidebars::SceneEditorSidebarState,
        scene_source_glb::{file_axes_for_validation, source_name_input_for_validation, source_position_field_for_validation},
    },
};
use bevy::{input::{ButtonState, keyboard::Key}, math::DVec2, prelude::*,
    ui::{RelativeCursorPosition, UiGlobalTransform}, window::PrimaryWindow};
use feathrise_scene_content::authoring_io::bytes_hash;
use feathrise_editor_animation_model::{
    data::{ContentItem, ContentKind},
    media::{AssetPreviewCanvas, AssetPreviewContent, AssetPreviewPhase, ModelGestureStatus},
    request::GlbTreeSelection,
};
use feathrise_editor_core::{PresetWorkspaceState, PresetWorkspaceTab};
use feathrise_editor_glb_model::weights::Tool as WeightTool;
use feathrise_editor_ui::{ActiveNumericInput, components::NumericInputEditState};
use feathrise_editor_weights_model::components::Action as WeightAction;
use serde_json::{Value, json};
use std::sync::{Arc, atomic::{AtomicBool, Ordering}};

const SCREENSHOT: &str = "scene-tree-source-glb-node.png";

#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) enum Entry { File, Morph, Weights, Rig, Mesh }

impl Entry {
    fn action(self) -> Option<SceneMenuAction> {
        Some(match self {
            Self::File => SceneMenuAction::EditSourceGlb,
            Self::Morph => SceneMenuAction::NewSourceMorph,
            Self::Weights | Self::Rig => SceneMenuAction::RigOrWeights,
            Self::Mesh => return None, // 蒙皮建模从场景中的 Tab 进入。
        })
    }
}

/// 显式打开的源文件仍可留在后台。逐帧对照实际场景、摄像机和标签身份，禁止先切文件再切回。
#[derive(PartialEq)]
struct SceneView {
    camera: Entity,
    pose: Mat4,
    orthographic: bool,
    extent: f32,
    tabs: Vec<u64>,
}

fn scene_view(world: &World, rig: bool) -> Result<SceneView, String> {
    let view = world.resource::<SceneEditorViewportState>();
    let editor = world.resource::<SceneEditorState>();
    let workspace = world.resource::<AssetPreviewWorkspace>();
    let sidebar = world.resource::<SceneEditorSidebarState>();
    // 绑骨共用左侧文件列表选择参考动作，工具关闭后必须恢复场景树。
    let reference = rig && sidebar.assets_browser_visible() && world.resource::<RiggingState>().validation_status().open;
    if world.resource::<PresetWorkspaceState>().active_tab != PresetWorkspaceTab::Scene
        || editor.selected_scene_id.as_ref().is_none_or(|id| id.as_str() != "M1-SAMPLE")
        || (!sidebar.scene_tree_visible() && !reference)
        || !world.get::<Camera>(view.camera).is_some_and(|camera| camera.is_active)
    { return Err("源模型工具离开了场景、场景树或活动相机".into()); }
    Ok(SceneView {
        camera: view.camera,
        pose: world.get::<GlobalTransform>(view.camera).ok_or("缺少场景相机变换")?.to_matrix(),
        orthographic: editor.orthographic, extent: view.extent,
        tabs: workspace.tabs().map(|tab| tab.id).collect(),
    })
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum Phase {
    Expand(u8), Select(u8), Focus(u8), Focused, Menu(u8), Open(u8), Locate, Capture,
    PickLandmark(u8), Assets(u8), Reference(u8), Bind(u8), Published,
    Brush(WeightAction, u8), Tool, ToolCaptured, PickVertex(u8), Offset(u8), TypeOffset(Entity),
    ConfirmOffset(Entity), ApplyMorph(u8), NodeReady, ToolApplied, ToolRestored, CloseTool(u8), ClosedTool, Reload, Refresh(u64, std::time::Instant),
    Enter, SelectVertices, Move, Drag, Track(u8), Restart, Preview, Confirm, Committed, Undo, Undone, Redo, Redone, Save(u8), Saved,
    Back(u8), Returned, ReturnCapture,
}

#[derive(Resource)]
struct Run {
    phase: Phase,
    entry: Entry,
    diagnostic: std::time::Instant,
    view: Option<SceneView>,
    versions: Vec<Vec<[f32; 3]>>,
    version: usize,
    drag: Option<native_mesh::DragSamples>,
    cursor: usize,
    reapply: bool,
    before_save: Option<(AssetId<bevy::world_serialization::WorldAsset>, u64)>,
    id: String,
    mesh: Option<EditorGltfMeshSelection>,
    corners: Vec<Vec2>,
    surface_visible: Arc<AtomicBool>,
    proof: Value,
    source: String,
    scene: String,
}

fn waiting(world: &World, run: &Run) {
    let workspace = world.resource::<AssetPreviewWorkspace>();
    let preview = world.resource::<AssetPreviewState>();
    let sidebar = world.resource::<SceneEditorSidebarState>();
    let animation = world.resource::<AnimationEditorState>();
    let path = world.resource::<DocumentState>().asset_root().join(chosen_glb::asset_path());
    let session = animation.sessions.get(&path);
    let rig = world.resource::<RiggingState>().validation_status();
    let mesh = world.resource::<MeshEditState>();
    let view = world.resource::<SceneEditorViewportState>();
    let editor = world.resource::<SceneEditorState>();
    let gesture = json!({
        "visible":preview.displayed_gesture.is_some(),
        "movement":mesh.validation_motion_status(),
        "receipt":preview.gesture_receipt.as_ref().map(|r| (r.ticket, format!("{:?}", r.status))),
    });
    let snapshot = json!({
        "reapply":run.reapply, "motion":animation.weight_motion_active(), "tool":format!("{:?}", run.entry), "phase":format!("{:?}", run.phase),
        "before_save":format!("{:?}", run.before_save), "ready_source":format!("{:?}", world.resource::<EditorGltfBrowserState>().ready_source_revision(chosen_glb::asset_path())),
        "editor":editor.status, "animation":animation.status, "extent":view.extent, "focus_pending":editor.viewport_framing_requested.is_some(),
        "scene":format!("{:?}", world.resource::<PresetWorkspaceState>().active_tab),
        "node":world.resource::<EditorGltfBrowserState>().transform_source_node().and_then(|n| n.node_index),
        "base":mesh.native_model_base().map(|base| base.node), "surface":modeling_positions(world).map(|p| p.len()),
        "gesture":gesture, "rig_landmarks":rig.landmarks,
        "handles":mesh_handles(world), "selected_count":mesh.selected_count(),
        "mounted":workspace.scene_tool_active(), "scene_tool_active":preview.scene_tool_active(),
        "left":format!("{:?}", sidebar.navigator), "right":format!("{:?}", sidebar.right),
        "model":format!("{:?}", preview.content), "preview":preview.status, "selected":preview.selected_path,
        "busy":animation.busy(), "active":session.zip(animation.current()).is_some_and(|(a,b)| std::ptr::eq(a,b)),
        "dirty":session.map(|s| s.dirty()), "cursor":session.map(|s| s.cursor),
        "morph":session.and_then(|s| s.document.morph_weights(5)),
        "mesh":mesh.active(), "ready":mesh.input_ready(), "moving":mesh.moving(),
        "rig":rig.notice, "rig_error":rig.error, "reference":rig.reference, "result":rig.output, "heatmap":heat_covers_skin(world),
        "weight_tool":format!("{:?}", world.resource::<WeightEditor>().active_tool()),
        "weights":(run.entry == Entry::Weights).then(|| validation_weights(world)),
        "weight_draw":(run.entry == Entry::Weights).then(|| draw_diagnostic(world)),
    });
    eprintln!("源网格定位验收等待 {snapshot}");
    // 宿主在窗口退出后才汇总日志。等待时单独发布现场，不能作为通过回执。
    if let Some(dir) = std::env::var_os("NEW_EDITOR_NATIVE_SMOKE_DIR") {
        let path = std::path::PathBuf::from(dir).join("scene-source-wait.json");
        super::IoTaskPool::get().spawn(async move {
            if let Err(error) = std::fs::write(path, snapshot.to_string()) { eprintln!("写入验收现场失败 {error}"); }
        }).detach();
    }
}

pub(in crate::standalone::validation_fixture) fn advance_saved_source_glb(world: &mut World) -> Result<Option<Value>, String> {
    if !world.contains_resource::<Run>() {
        // 先完整走完原脏场景拦截、保存、文件根打开和关闭重开，再测试同一个摆放的对象入口。
        let Some(proof) = source_glb_entry::advance_saved(world)? else { return Ok(None); };
        let id = chosen_glb::record(world).ok_or("返回场景时缺少刚保存的摆放")?.id.clone();
        world.insert_resource(Run { phase: Phase::Expand(0), entry: Entry::File,
            view: None, versions: Vec::new(), version: 0, drag: None,
            cursor: 0, reapply: false, before_save: None, diagnostic: std::time::Instant::now(),
            id, mesh: None, corners: Vec::new(), surface_visible: default(), proof, source: String::new(), scene: String::new() });
    }
    world.resource_scope(|world, mut run: Mut<Run>| {
        let phase = run.phase;
        if run.diagnostic.elapsed().as_secs() >= 5 {
            waiting(world, &run);
            run.diagnostic = std::time::Instant::now();
        }
        if let Some(view) = &run.view {
            if &scene_view(world, run.entry == Entry::Rig)? != view { return Err(format!("场景内工具在 {phase:?} 改变相机或文件标签")); }
            if let Some(source) = &world.resource::<AssetPreviewWorkspace>().scene_animation
                && (source.instance != run.id || source.path != chosen_glb::asset_path())
            { return Err("原地工具绑定了其他摆放或源文件".into()); }
        }
        run.phase = match phase {
            Phase::Expand(frame) => {
                if source_roundtrip() && run.source.is_empty() {
                    let Some(before) = instances(world) else { return Ok(None); };
                    run.proof["startup"]["source_glb_entry"]["before"] = before;
                    run.source = digest(world, chosen_glb::asset_path())?;
                    run.scene = digest(world, "scenes/M1-SAMPLE/scene.glb")?;
                }
                if !open_scene_tree(world)? { return Ok(None); }
                let Some(row) = scene_row(world, &run.id, false) else { return Ok(None); };
                if frame == 0 && !branch_collapsed(world, &run.id)? { Phase::Select(0) }
                else {
                    let arrow = row_arrow(world, row)?;
                    click_control(world, arrow, frame)?.map_or(Phase::Select(0), Phase::Expand)
                }
            }
            Phase::Select(frame) => {
                let Some(name) = scene_row(world, &run.id, true).and_then(|row| row_name(world, row))
                    else { return Ok(None); };
                match click_control(world, name, frame)? {
                    Some(frame) => Phase::Select(frame),
                    None => match run.entry {
                        Entry::File => Phase::Menu(0),
                        Entry::Weights | Entry::Mesh => Phase::NodeReady,
                        Entry::Morph if run.reapply => Phase::NodeReady,
                        Entry::Morph | Entry::Rig => Phase::Focus(0),
                    },
                }
            }
            Phase::NodeReady => {
                // 文件保存先于树和属性刷新。只在新版本的同一对象可操作时继续发鼠标或键盘事件。
                let browser = world.resource::<EditorGltfBrowserState>();
                if browser.transform_source_node().filter(|mesh| mesh.placement_id == run.id)
                    .and_then(|mesh| browser.unnamed_mesh(mesh)).map(|(node, _)| node) != Some(5)
                    || file_axes_for_validation(world, "FixtureSurface", None).is_none()
                { return Ok(None); }
                if run.entry == Entry::Mesh { Phase::Enter } else { Phase::Menu(0) }
            }
            Phase::Focus(frame) => {
                // 用公共取景按钮，避免繁忙时两次点击跨过系统的双击时间。
                let Some(button) = editor_button(world, EditorAction::FocusSelected) else { return Ok(None); };
                click_control(world, button, frame)?.map_or(Phase::Focused, Phase::Focus)
            }
            Phase::Focused => {
                let view = world.resource::<SceneEditorViewportState>();
                // 已经对准目标时不强制镜头再拉近。实际取景由后续实窗网格像素核验。
                let editor = world.resource::<SceneEditorState>();
                let (_, pose) = crate::viewport::editor_camera_pose(editor.orthographic, view);
                if editor.viewport_framing_requested.is_some() || !world.get::<GlobalTransform>(view.camera)
                    .is_some_and(|transform| transform.translation().abs_diff_eq(pose.translation, 0.001))
                { return Ok(None); }
                if !chosen_glb::humanoid() { run.source = digest(world, chosen_glb::asset_path())?; }
                run.scene = digest(world, "scenes/M1-SAMPLE/scene.glb")?;
                run.view = Some(scene_view(world, false)?);
                Phase::Menu(0)
            }
            Phase::Menu(frame) => {
                if frame == 0 {
                    let Some(mesh) = world.resource::<EditorGltfBrowserState>().transform_source_node()
                        .filter(|mesh| mesh.placement_id == run.id) else { return Ok(None); };
                    run.mesh = Some(mesh.clone());
                }
                let Some(row) = scene_row(world, &run.id, true) else { return Ok(None); };
                let Some(name) = row_name(world, row) else { return Ok(None); };
                right_click_tree(world, Some(row), name, frame).inspect_err(|_| waiting(world, &run))?.map_or(Phase::Open(0), Phase::Menu)
            }
            Phase::Open(3) => match run.entry {
                Entry::File => Phase::Locate,
                Entry::Weights => Phase::Brush(WeightAction::Edit, 0),
                _ => Phase::Tool,
            },
            Phase::Open(frame) => {
                let Some(button) = visible_action_for_validation(world, run.entry.action().ok_or("网格应通过 Tab 进入")?)
                    else { return Ok(None); };
                Phase::Open(click_control(world, button, frame)?.unwrap_or(3))
            }
            Phase::Brush(action, frame) => {
                // 真正点左侧铅笔、右侧增重，再核对实际画笔状态和画面。
                let Some(button) = weight_button(world, action) else { return Ok(None); };
                match click_control(world, button, frame)? {
                    Some(next) => Phase::Brush(action, next),
                    None if action == WeightAction::Edit => Phase::Brush(WeightAction::Mode(WeightTool::Add), 0),
                    None => Phase::Tool,
                }
            }
            Phase::Tool => {
                if tool_exit(world, run.entry).is_none() { return Ok(None); }
                let (tool, name) = match run.entry {
                    Entry::Morph => ("morph", "scene-tree-source-glb-morph.png"),
                    Entry::Weights => ("weights", "scene-tree-source-glb-weights.png"),
                    Entry::Rig => ("rig", "scene-tree-source-glb-rig.png"),
                    _ => unreachable!(),
                };
                let mut proof = json!({"source":chosen_glb::asset_path(),"placement":run.id,"screenshot":name});
                if run.entry == Entry::Rig {
                    // 普通矩形验证错误提示和退出。提供人形夹具时继续点击参考文件并实际生成。
                    let status = world.resource::<RiggingState>().validation_status();
                    if chosen_glb::humanoid() && (status.landmarks == 0 || status.error.is_some()) {
                        return Err(format!("人形关节点检测失败：{:?}", status.error));
                    }
                    proof["inspection"] = json!({"landmarks":status.landmarks,"notice":status.notice,"error":status.error});
                    let count = status.landmarks;
                    if chosen_glb::humanoid() && world.query_filtered::<&ComputedNode, With<RigLandmarkDot>>()
                        .iter(world).filter(|node| !node.is_empty()).count() != count
                    { return Ok(None); }
                    request_screenshot(world, name)?;
                } else {
                    proof["node"] = json!(5);
                    proof["mesh"] = json!(0);
                    proof["primitive"] = json!(0);
                    let heat = run.entry == Entry::Weights;
                    if heat {
                        if !heat_covers_skin(world) || world.resource::<WeightEditor>().active_tool() != Some(WeightTool::Add) {
                            return Ok(None);
                        }
                        proof["heat_covers_skin"] = json!(true);
                        proof["brush"] = json!("add");
                    } else {
                        let Some(corners) = morph_corners(world)? else { return Ok(None); };
                        run.corners = corners;
                    }
                    capture_surface(world, name, run.corners.clone(), heat, run.surface_visible.clone())?;
                    proof["visible_mesh"] = json!({"vertices":run.corners.len(),"in_view":true,"pixel_check":true});
                }
                if !run.reapply { run.proof["startup"]["source_glb_entry"][tool] = proof; }
                Phase::ToolCaptured
            }
            Phase::ToolCaptured => {
                if !native_mesh::screenshot_done(world)? { return Ok(None); }
                // 视锥可见不保证首帧着色管线已经编译完成。只认真实窗口中的模型像素。
                if run.entry == Entry::Rig && chosen_glb::humanoid() { Phase::PickLandmark(0) }
                else if run.entry == Entry::Rig { Phase::CloseTool(0) }
                else if !run.surface_visible.load(Ordering::Acquire) { Phase::Tool }
                else { Phase::PickVertex(0) }
            }
            Phase::PickLandmark(frame) => {
                // 实际点左腕，确认标记绘制和三维拾取使用了同一相机与同一摆放变换。
                let Some(wrist) = world.query::<(Entity, &RigLandmarkDot)>().iter(world)
                    .find_map(|(entity, dot)| (dot.0 == 5 && ui_visible(world, entity)).then_some(entity))
                else { return Ok(None); };
                click_control(world, wrist, frame)?.map_or(Phase::Assets(0), Phase::PickLandmark)
            }
            Phase::Assets(frame) => {
                let rig = world.resource::<RiggingState>();
                let selected = rig.selected_landmark(world.resource::<DocumentState>().asset_root(), world.resource::<AssetPreviewState>());
                if selected.is_none() || selected != rig.validation_landmark(5).map(Vec3::from_array) { return Ok(None); }
                // 工程固定栏初始在工程根目录，双击实际 assets 行进入资产目录。
                if asset_row(world, "01-待机.glb").is_some() { Phase::Reference(0) }
                else {
                    let Some(row) = project_row(world, "assets") else { return Ok(None); };
                    Phase::Assets(click_control(world, row, frame)?.unwrap_or(0))
                }
            }
            Phase::Reference(frame) => {
                let Some(button) = asset_row(world, "01-待机.glb") else { return Ok(None); };
                click_control(world, button, frame)?.map_or(Phase::Bind(0), Phase::Reference)
            }
            Phase::Bind(3) => Phase::Published,
            Phase::Bind(frame) => {
                let status = world.resource::<RiggingState>().validation_status();
                if status.animation != Some("01-待机.glb") { return Ok(None); }
                let Some(button) = rig_button(world, RigAction::Bind) else { return Ok(None); };
                click_control(world, button, frame)?.map_or(Phase::Published, Phase::Bind)
            }
            Phase::Published => {
                let status = world.resource::<RiggingState>().validation_status();
                if let Some(error) = status.error { return Err(format!("场景原位绑骨失败：{error}")); }
                if status.busy || status.output.is_none() { return Ok(None); }
                let receipt = &mut run.proof["startup"]["source_glb_entry"]["rig"];
                receipt["output"] = json!(status.output);
                receipt["reference"] = json!(status.reference);
                request_screenshot(world, "scene-tree-source-glb-rig-result.png")?;
                Phase::CloseTool(0)
            }
            Phase::PickVertex(frame) => {
                if frame == 0 {
                    let Some(session) = world.resource::<AnimationEditorState>().current() else { return Ok(None); };
                    run.cursor = session.cursor;
                    if run.entry == Entry::Weights {
                        let Some(weights) = validation_weights(world) else { return Ok(None); };
                        if weights != [0.0; 4] { return Err("原夹具的根骨骼应没有影响".into()); }
                        run.proof["startup"]["source_glb_entry"]["weights"]["before"] = json!(weights);
                    } else if session.document.morph_weights(5).is_some() {
                        return Err("原夹具不应有形态键".into());
                    }
                }
                // 形态键和权重画笔命中同一可见顶点，选点与提交均由原工具处理。
                let window = world.query_filtered::<Entity, With<PrimaryWindow>>().single(world).map_err(|_| "缺少原场景窗口")?;
                let point = run.corners[2].as_dvec2();
                let mut pending = Some((point, frame));
                super::pointer_click(world, &mut pending, window, point, MouseButton::Left);
                match pending {
                    Some((_, next)) => Phase::PickVertex(next),
                    None if run.entry == Entry::Morph => Phase::Offset(0),
                    None => Phase::ToolApplied,
                }
            }
            Phase::Offset(frame) => {
                if world.resource::<MeshEditState>().selected_count() != 1 { return Ok(None); }
                let Some(field) = offset_x_field(world) else { return Ok(None); };
                click_control(world, field, frame)?.map_or(Phase::TypeOffset(field), Phase::Offset)
            }
            Phase::TypeOffset(field) => {
                if world.resource::<ActiveNumericInput>().entity != Some(field) { return Ok(None); }
                key(world, KeyCode::Digit0, Key::Character("0.25".into()), Some("0.25".into()))?;
                Phase::ConfirmOffset(field)
            }
            Phase::ConfirmOffset(field) => {
                if !world.get::<NumericInputEditState>(field).is_some_and(|input|
                    input.editing && input.buffer.parse::<f32>().ok() == Some(0.25))
                { return Ok(None); }
                key(world, KeyCode::Enter, Key::Enter, None)?;
                Phase::ApplyMorph(0)
            }
            Phase::ApplyMorph(3) => Phase::ToolApplied,
            Phase::ApplyMorph(frame) => {
                let Some(button) = world.query_filtered::<(Entity, &MorphAction), Without<bevy::ui::InteractionDisabled>>()
                    .iter(world).find_map(|(e, action)| (matches!(action, MorphAction::Apply) && ui_visible(world, e)).then_some(e))
                else { return Ok(None); };
                Phase::ApplyMorph(click_control(world, button, frame)?.unwrap_or(3))
            }
            Phase::ToolApplied | Phase::ToolRestored => {
                let applied = phase == Phase::ToolApplied;
                let path = world.resource::<DocumentState>().asset_root().join(chosen_glb::asset_path());
                let animation = world.resource::<AnimationEditorState>();
                let Some(session) = animation.sessions.get(&path) else { return Ok(None); };
                if animation.busy() || session.cursor != run.cursor + usize::from(applied)
                    || session.dirty() != applied
                { return Ok(None); }
                if run.entry == Entry::Morph {
                    let weights = session.document.morph_weights(5);
                    if applied && weights != Some(&[0.0][..]) || !applied && weights.is_some() {
                        return Err("新建或撤销后，模型文档的形态键数量或默认权重不符".into());
                    }
                    let receipt = &mut run.proof["startup"]["source_glb_entry"]["morph"];
                    if applied { receipt["created"] = json!(weights); }
                    else { receipt["restored"] = json!(true); }
                } else {
                    if !heat_covers_skin(world) { return Ok(None); }
                    let Some(weights) = validation_weights(world) else { return Ok(None); };
                    let receipt = &mut run.proof["startup"]["source_glb_entry"]["weights"];
                    if applied {
                        if weights.get(2).is_none_or(|&w| w <= 0.0) { return Err("增重后目标顶点的根骨骼影响未变化".into()); }
                        receipt["painted"] = json!(weights);
                    } else {
                        if receipt["before"] != json!(weights) { return Err("撤销画笔后权重未还原".into()); }
                        receipt["restored"] = json!(weights);
                    }
                }
                if run.source != digest(world, chosen_glb::asset_path())? {
                    return Err("形态键或画笔提前写入源文件".into());
                }
                if run.reapply {
                    let Some(version) = world.resource::<EditorGltfBrowserState>().ready_source_revision(chosen_glb::asset_path())
                        else { return Ok(None); };
                    run.before_save = Some(version);
                    mesh_shortcut(world, KeyCode::KeyS, "s", ButtonState::Pressed)?;
                    Phase::Save(0)
                } else if applied {
                    mesh_shortcut(world, KeyCode::KeyZ, "z", ButtonState::Pressed)?;
                    Phase::Undo
                } else if run.entry == Entry::Morph {
                    Phase::ClosedTool
                } else {
                    run.reapply = true;
                    mesh_shortcut(world, KeyCode::KeyY, "y", ButtonState::Pressed)?;
                    Phase::Redo
                }
            }
            Phase::CloseTool(3) => Phase::ClosedTool,
            Phase::CloseTool(frame) => {
                if world.contains_resource::<super::StartupScreenshot>() && !native_mesh::screenshot_done(world)? { return Ok(None); }
                let Some(button) = tool_exit(world, run.entry) else { return Ok(None); };
                Phase::CloseTool(click_control(world, button, frame)?.unwrap_or(3))
            }
            Phase::Reload => {
                let Some((_, revision)) = world.resource::<EditorGltfBrowserState>().ready_source_revision(chosen_glb::asset_path())
                    .filter(|version| Some(*version) != run.before_save) else { return Ok(None); };
                run.before_save = None;
                Phase::Refresh(revision, std::time::Instant::now())
            }
            Phase::Refresh(revision, start) => {
                // Bevy 文件监视会延迟 300 ms 合并通知。验收等待这段时间内修订稳定，避免在旧行上按下右键。
                let Some((_, current)) = world.resource::<EditorGltfBrowserState>().ready_source_revision(chosen_glb::asset_path())
                    else { return Ok(None); };
                if current != revision { Phase::Refresh(current, std::time::Instant::now()) }
                else if start.elapsed() < std::time::Duration::from_millis(300) { return Ok(None); }
                else if run.entry == Entry::Weights { Phase::CloseTool(0) }
                else { Phase::ClosedTool }
            }
            Phase::ClosedTool => {
                if world.resource::<MeshEditState>().active()
                    || world.resource::<WeightEditor>().selected_tree(world.resource::<AssetPreviewState>().selected_tab).is_some()
                    || world.resource::<AssetPreviewWorkspace>().scene_animation.is_some()
                    || world.resource::<RiggingState>().validation_status().open
                { return Ok(None); }
                Phase::Returned
            }
            Phase::Locate | Phase::Capture => {
                let mesh = run.mesh.as_ref().ok_or("未取得场景选中网格")?;
                let Some(proof) = observed_node(world, mesh)? else {
                    if run.phase == Phase::Capture { return Err("截图时独立 GLB 失去自动定位的对象".into()); }
                    return Ok(None);
                };
                if run.phase == Phase::Locate {
                    request_screenshot(world, SCREENSHOT)?;
                    Phase::Capture
                } else {
                    if !native_mesh::screenshot_done(world)? { return Ok(None); }
                    run.proof["startup"]["source_glb_entry"]["mesh_node"] = proof;
                    if source_roundtrip() { Phase::Enter } else { Phase::Back(0) }
                }
            }
            Phase::Enter => {
                let Some((window, center)) = model_canvas(world, run.entry)? else { return Ok(None); };
                move_cursor(world, window, center);
                key(world, KeyCode::Tab, Key::Tab, None)?;
                Phase::SelectVertices
            }
            Phase::SelectVertices => {
                let path = world.resource::<DocumentState>().asset_root().join(chosen_glb::asset_path());
                let Some(session) = world.resource::<AnimationEditorState>().sessions.get(&path) else { return Ok(None); };
                run.cursor = session.cursor;
                let Some(positions) = settled_mesh(world, &run, 0)? else { return Ok(None); };
                if run.entry == Entry::File && run.proof["startup"]["source_glb_entry"]["before"]["positions"] != json!(positions) {
                    return Err("独立文件与场景实例的初始图元不一致".into());
                }
                run.versions.push(positions);
                key(world, KeyCode::KeyA, Key::Character("a".into()), None)?;
                Phase::Move
            }
            Phase::Move | Phase::Restart => {
                // 取消和第一笔确认后均在原工作台直接重启手势，不能借退出重入重建画面。
                if phase == Phase::Restart {
                    let Some(current) = settled_mesh(world, &run, run.version)? else { return Ok(None); };
                    if current != run.versions[run.version] { return Err("连续编辑前可见几何与历史不符".into()); }
                    let Some((window, center)) = model_canvas(world, run.entry)? else { return Ok(None); };
                    if !crate::standalone::validation_fixture::canvas_sampled_cursor::<AssetPreviewCanvas>(world, window, center) {
                        move_cursor(world, window, center);
                        return Ok(None);
                    }
                }
                if world.resource::<MeshEditState>().selected_count() == 0 { return Ok(None); }
                key(world, KeyCode::KeyG, Key::Character("g".into()), None)?;
                Phase::Drag
            }
            Phase::Drag => {
                if !world.resource::<MeshEditState>().moving() { return Ok(None); }
                let Some((window, center)) = model_canvas(world, run.entry)? else { return Ok(None); };
                if run.entry == Entry::File && run.drag.is_none() {
                    run.drag = Some(native_mesh::DragSamples::start::<AssetPreviewCanvas>(world, window, center, &run.versions[0]));
                    Phase::Track(1)
                } else {
                    move_cursor(world, window, center + native_mesh::DRAG_OFFSET);
                    Phase::Preview
                }
            }
            Phase::Track(frame) => {
                let Some((window, _)) = model_canvas(world, run.entry)? else { return Ok(None); };
                let animation = world.resource::<AnimationEditorState>();
                if animation.current().is_none_or(|session| session.cursor != run.cursor || session.dirty()) {
                    return Err("独立文件预览提前修改了历史".into());
                }
                let current = modeling_positions(world).ok_or("独立文件连续拖动时丢失了可见图元")?;
                if run.drag.as_mut().unwrap().advance::<AssetPreviewCanvas>(world, window, frame, current)? {
                    key(world, KeyCode::Escape, Key::Escape, None)?;
                    Phase::Restart
                } else { Phase::Track(frame + 1) }
            }
            Phase::Preview => {
                // 和场景视口一样，窗口后端可能覆盖单次移动。只重送未采到的落点，绝不补发手势或确认。
                if run.entry == Entry::File {
                    let Some((window, center)) = model_canvas(world, run.entry)? else { return Ok(None); };
                    let end = center + native_mesh::DRAG_OFFSET;
                    if !crate::standalone::validation_fixture::canvas_sampled_cursor::<AssetPreviewCanvas>(world, window, end) {
                        move_cursor(world, window, end);
                        return Ok(None);
                    }
                }
                let mesh = world.resource::<MeshEditState>();
                if !mesh.moving() { return Err("显示预览前网格移动已退出".into()); }
                let Some(candidate) = mesh.native_surface_candidate() else { return Ok(None); };
                let preview = world.resource::<AssetPreviewState>();
                if let Some(ModelGestureStatus::Failed(error)) = preview.gesture_status(&candidate.document,
                    candidate.node, candidate.entity, candidate.world, candidate.ticket) {
                    return Err(format!("网格预览失败：{error}"));
                }
                if !preview.displayed_gesture_matches(&candidate.document, candidate.node,
                    candidate.entity, candidate.world, candidate.ticket) { return Ok(None); }
                // 验收在 Last 运行，等表面和 PostUpdate 的前景手柄都已提交再截图。
                if modeling_positions(world).is_none_or(|p| p == run.versions[run.version])
                    || run.entry == Entry::Mesh && !mesh_handles(world) { return Ok(None); }
                if run.entry == Entry::File && run.version == 0 {
                    key(world, KeyCode::Enter, Key::Enter, None)?;
                    Phase::Committed
                } else {
                    if run.entry == Entry::File && (!super::visible_text(world, "网格编辑") || !super::visible_text(world, "点模式")) {
                        return Err("独立 GLB 拖动时右栏未显示网格编辑与点模式".into());
                    }
                    let name = if run.entry == Entry::Mesh { "scene-tree-source-glb-mesh.png" } else { "scene-glb-roundtrip-drag.png" };
                    request_screenshot(world, name)?;
                    Phase::Confirm
                }
            }
            Phase::Confirm => {
                if !native_mesh::screenshot_done(world)? { return Ok(None); }
                key(world, KeyCode::Enter, Key::Enter, None)?;
                Phase::Committed
            }
            Phase::Committed => {
                let Some(positions) = settled_mesh(world, &run, run.version + 1)? else { return Ok(None); };
                if positions == run.versions[run.version] { return Err("网格确认后可见位置未改变".into()); }
                run.versions.push(positions);
                run.version += 1;
                if run.entry == Entry::File && run.version == 1 {
                    Phase::Restart
                } else {
                    mesh_shortcut(world, KeyCode::KeyZ, "z", ButtonState::Pressed)?;
                    Phase::Undo
                }
            }
            Phase::Undo | Phase::Redo => {
                let undo = phase == Phase::Undo;
                let (code, name) = if undo { (KeyCode::KeyZ, "z") } else { (KeyCode::KeyY, "y") };
                mesh_shortcut(world, code, name, ButtonState::Released)?;
                match (run.entry, undo) {
                    (Entry::Morph | Entry::Weights, true) => Phase::ToolRestored,
                    (Entry::Weights, false) => Phase::ToolApplied,
                    (_, true) => { run.version -= 1; Phase::Undone }
                    (_, false) => { run.version += 1; Phase::Redone }
                }
            }
            Phase::Undone | Phase::Redone => {
                let Some(current) = settled_mesh(world, &run, run.version)? else { return Ok(None); };
                if current != run.versions[run.version] { return Err("撤销重做后可见几何与提交版本不一致".into()); }
                if phase == Phase::Undone && run.version > 0 {
                    mesh_shortcut(world, KeyCode::KeyZ, "z", ButtonState::Pressed)?;
                    Phase::Undo
                } else if run.version + 1 < run.versions.len() {
                    mesh_shortcut(world, KeyCode::KeyY, "y", ButtonState::Pressed)?;
                    Phase::Redo
                } else if run.entry == Entry::File {
                    let proof = json!({"drag":run.drag.as_ref().unwrap().proof(),"versions":run.versions,
                        "cancel_restored":true,"undo_redo":true,"deferred_geometry":true});
                    run.proof["startup"]["source_glb_entry"]["mesh_edit"] = proof;
                    key(world, KeyCode::Tab, Key::Tab, None)?;
                    Phase::Save(0)
                } else {
                    mesh_shortcut(world, KeyCode::KeyS, "s", ButtonState::Pressed)?;
                    Phase::Save(0)
                }
            }
            Phase::Save(_) if run.entry != Entry::File => {
                mesh_shortcut(world, KeyCode::KeyS, "s", ButtonState::Released)?;
                Phase::Saved
            }
            Phase::Save(3) => Phase::Saved,
            Phase::Save(frame) => {
                if world.resource::<MeshEditState>().active() { return Ok(None); }
                let Some(button) = editor_button(world, EditorAction::Save) else { return Ok(None); };
                click_control(world, button, frame)?.map_or(Phase::Saved, Phase::Save)
            }
            Phase::Saved => {
                let path = world.resource::<DocumentState>().asset_root().join(chosen_glb::asset_path());
                let animation = world.resource::<AnimationEditorState>();
                let Some((_, result)) = animation.project_save_receipt.as_ref().filter(|(p, _)| *p == path)
                    else { return Ok(None); };
                result.as_ref().map_err(Clone::clone)?;
                if animation.busy() || animation.sessions.get(&path).is_none_or(|session| session.dirty()) {
                    return Ok(None);
                }
                let saved = digest(world, chosen_glb::asset_path())?;
                if saved == run.source { return Err("模型收到保存成功回执，磁盘源文件未变化".into()); }
                run.proof["startup"]["source_glb_entry"]["saved_sha256"] = json!(saved);
                if matches!(run.entry, Entry::Morph | Entry::Weights) {
                    let weights = run.entry == Entry::Weights;
                    let tool = if weights { "weights" } else { "morph" };
                    run.proof["startup"]["source_glb_entry"][tool]["saved_sha256"] = json!(saved);
                    run.source = saved;
                    if weights {
                        // 冻结保存后的四点夹具供宿主独立比较，随后网格编辑不得改变这一版权重。
                        let dir = std::env::var_os("NEW_EDITOR_NATIVE_SMOKE_DIR").ok_or("缺少验收输出目录")?;
                        std::fs::copy(path, std::path::PathBuf::from(dir).join("before-mesh.glb")).map_err(|e| e.to_string())?;
                    }
                    Phase::Reload
                } else if run.entry == Entry::Mesh {
                    if !world.resource::<MeshEditState>().input_ready() { return Ok(None); }
                    key(world, KeyCode::Tab, Key::Tab, None)?;
                    Phase::ClosedTool
                } else { Phase::Back(0) }
            }
            Phase::Back(3) => Phase::Returned,
            Phase::Back(frame) => {
                // 子项属性页不显示文件的更多菜单，直接单击原场景标签返回。
                let Some(tab) = scene_tab(world) else { return Ok(None); };
                click_control(world, tab, frame)?.map_or(Phase::Returned, Phase::Back)
            }
            Phase::Returned | Phase::ReturnCapture => {
                let active = world.resource::<PresetWorkspaceState>().active_tab;
                if active != PresetWorkspaceTab::Scene || world.resource::<AssetPreviewWorkspace>().active(active)
                    || !open_scene_tree(world)? || scene_row(world, &run.id, false).is_none()
                { return Ok(None); }
                if world.resource::<SceneEditorState>().dirty { return Err("模型定位不应修改场景".into()); }
                if run.entry == Entry::File && !source_roundtrip() {
                    run.entry = if chosen_glb::skinned() { Entry::Morph } else { Entry::Rig };
                    run.phase = Phase::Expand(0);
                    return Ok(None);
                }
                if run.view.is_some() {
                    let entry = &run.proof["startup"]["source_glb_entry"];
                    if run.scene != digest(world, "scenes/M1-SAMPLE/scene.glb")?
                        || entry["saved_sequence_after"] != world.resource::<EditorAuthoringSession>().successful_save_sequence
                    { return Err("原地编辑触发了主场景保存".into()); }
                    if run.entry == Entry::Mesh {
                        let Some(positions) = native_mesh::instance_positions_at(world, &run.id, chosen_glb::asset_path())
                            .filter(|positions| *positions == run.versions[run.version]) else { return Ok(None); };
                        run.proof["startup"]["source_glb_entry"]["mesh_edit"] = json!({
                            "placement":run.id, "before":run.versions[0], "after":positions, "undo_redo":true,
                            "handles":true, "screenshot":"scene-tree-source-glb-mesh.png",
                        });
                    } else if !chosen_glb::humanoid() && run.source != digest(world, chosen_glb::asset_path())? {
                        return Err("工具验收未执行保存却改写了源文件".into());
                    }
                    if matches!(run.entry, Entry::Morph | Entry::Weights) {
                        // 首次用形态工具确定可见顶点并撤销。权重工具不能借用位置形态的静态遮挡，
                        // 先保存真实笔画，再在同一顶点重建形态键，最后移动网格。
                        match run.entry {
                            Entry::Morph if !run.reapply => run.entry = Entry::Weights,
                            Entry::Weights => run.entry = Entry::Morph,
                            _ => { run.entry = Entry::Mesh; run.reapply = false; }
                        }
                        run.phase = Phase::Expand(0);
                        return Ok(None);
                    }
                    run.proof["startup"]["source_glb_entry"]["same_scene_view_and_tabs"] = json!(true);
                }
                if source_roundtrip() {
                    let Some(after) = instances(world) else { return Ok(None); };
                    let entry = &run.proof["startup"]["source_glb_entry"];
                    if after["positions"] == entry["before"]["positions"] { return Ok(None); }
                    if after["ids"] != entry["before"]["ids"]
                        || entry["saved_sequence_after"] != world.resource::<EditorAuthoringSession>().successful_save_sequence
                    { return Err("独立模型保存改变了主场景或摆放".into()); }
                    if phase == Phase::Returned {
                        run.proof["startup"]["source_glb_entry"]["after"] = after;
                        request_screenshot(world, "scene-glb-roundtrip-return.png")?;
                        run.phase = Phase::ReturnCapture;
                        return Ok(None);
                    }
                    if !native_mesh::screenshot_done(world)? { return Ok(None); }
                    if run.scene != digest(world, "scenes/M1-SAMPLE/scene.glb")?
                        || entry["saved_sha256"] != digest(world, chosen_glb::asset_path())?
                    { return Err("返回场景后，主场景或已保存的模型文件发生变化".into()); }
                    if entry["after"] != after {
                        return Err("截图期间同源摆放再次变化".into());
                    }
                }
                run.proof["startup"]["source_glb_entry"]["returned_to_scene"] = json!(true);
                return Ok(Some(std::mem::take(&mut run.proof)));
            }
        };
        if phase != run.phase { eprintln!("源网格定位验收 {phase:?} → {:?}", run.phase); }
        Ok(None)
    })
}

fn mesh_handles(world: &World) -> bool {
    use crate::viewport::tool_preview::{AuthorToolFrame, foreground::Foreground};
    world.resource::<Foreground>().vertex_count() > 0 && world.resource::<AuthorToolFrame>().preview.items
        .iter().any(|tool| matches!(tool, feathrise_author_tools::AuthorTool::Transform(_)))
}

/// 表单先于静置网格异步发布。只接受同版模型、可拾取顶点和真实窗口同时就绪的画面。
fn morph_corners(world: &mut World) -> Result<Option<Vec<Vec2>>, String> {
    use crate::viewport::{placement_move::MoveCamera, tool_preview::foreground::Foreground};
    let state = world.resource::<MeshEditState>();
    let Some(base) = state.native_model_base() else { return Ok(None); };
    let preview = world.resource::<AssetPreviewState>();
    if let Some(error) = preview.modeling_base_mesh_error(&base.document, base.node, base.entity, base.world) {
        return Err(error.into());
    }
    if !preview.modeling_base_mesh_ready(&base.document, base.node, base.entity, base.world)
        || world.resource::<Foreground>().vertex_count() == 0 { return Ok(None); }
    let Some(vertices) = modeling_positions(world) else { return Ok(None); };
    let (canvas, layout) = world.query_filtered::<(&ComputedNode, &UiGlobalTransform), With<SceneEditorViewport>>()
        .single(world).map_err(|_| "形态键验收缺少唯一场景画布")?;
    let (size, center, inverse_scale) = (canvas.size(), layout.translation, canvas.inverse_scale_factor());
    let Some(camera) = MoveCamera::new(world.resource::<SceneEditorState>(),
        world.resource::<SceneEditorViewportState>(), inverse_scale) else { return Ok(None); };
    let corners: Vec<_> = vertices.iter().filter_map(|p| camera.project(base.world.transform_point3(Vec3::from(*p))))
        .filter(|p| p.abs().max_element() < 0.5).map(|p| center + p * size).collect();
    if corners.len() != vertices.len() || vertices.len() != 4 { return Ok(None); }
    Ok(Some(corners))
}

// 同一根节点、镜头和四个顶点。热力图必须画在形态键的实窗位置，不能只认材质句柄。
fn capture_surface(world: &mut World, name: &str, corners: Vec<Vec2>, heat: bool, visible: Arc<AtomicBool>) -> Result<(), String> {
    use image::GenericImageView;
    let middle = corners.iter().copied().sum::<Vec2>() / corners.len() as f32;
    request_checked_screenshot(world, name, super::Screenshot::primary_window(), move |image| {
        let pixel = |p: Vec2| image.get_pixel(p.x as u32, p.y as u32).0;
        let blue = corners.iter().filter(|&&p| {
            let [r,g,b,_] = pixel(p.lerp(middle, 0.6));
            // 夹具的四点只由左前臂驱动，默认根骨骼是零权重，色标沿用权重专项的深蓝判据。
            if heat { b < 166 && b > g.saturating_add(15) && b > r.saturating_add(25) }
            else { b > r.saturating_add(8) && b > g.saturating_add(4) }
        }).count();
        let markers = corners.iter().filter(|&&p| {
            let [r,g,b,_] = pixel(p);
            r.max(g).max(b) < 32 && r.abs_diff(b) < 10
        }).count();
        visible.store(blue >= 2 && (heat || markers >= 2), Ordering::Release);
        Ok(())
    })
}

fn mesh_shortcut(world: &mut World, code: KeyCode, name: &str, state: ButtonState) -> Result<(), String> {
    let window = world.query_filtered::<Entity, With<PrimaryWindow>>().single(world).map_err(|_| "缺少原场景窗口")?;
    native_mesh::chord(world, window, code, name, state);
    Ok(())
}

fn modeling_positions(world: &World) -> Option<Vec<[f32; 3]>> {
    let base = world.resource::<MeshEditState>().native_model_base()?;
    let preview = world.resource::<AssetPreviewState>();
    if source_roundtrip() {
        if !preview.render_visible || preview.scene_tool_active() || preview.selected_tab != Some(base.tab)
            || base.node != 0 || base.source != world.resource::<DocumentState>().asset_root().join(chosen_glb::asset_path())
        { return None; }
        return native_mesh::visible_positions(world, base.entity);
    }
    let source = world.resource::<AssetPreviewWorkspace>().scene_animation.as_ref()?;
    if !preview.scene_tool_active() || base.tab != source.id || base.node != 5
        || base.source != source.asset_root.join(&source.path) || !base.world.abs_diff_eq(source.world, 0.001)
    { return None; }
    crate::ui::asset_preview::project_browser_validation::visible_modeling_positions(world, base.entity, 5)
}

/// 必须等当前文档的实际表面完成交接。逐笔核对历史、延迟编码状态和独立源文件。
fn settled_mesh(world: &World, run: &Run, version: usize) -> Result<Option<Vec<[f32; 3]>>, String> {
    let animation = world.resource::<AnimationEditorState>();
    let mesh = world.resource::<MeshEditState>();
    let preview = world.resource::<AssetPreviewState>();
    let Some(base) = mesh.native_model_base() else { return Ok(None); };
    let Some(session) = animation.sessions.get(&base.source) else { return Ok(None); };
    if animation.busy() || !mesh.input_ready() || mesh.releasing_mouse() || session.cursor != run.cursor + version
        || session.dirty() != (version != 0) || !Arc::ptr_eq(&base.document, &session.document)
        || preview.displayed_gesture.is_some()
        || !preview.modeling_base_mesh_ready(&base.document, base.node, base.entity, base.world)
    { return Ok(None); }
    if version != 0 && !session.document.has_structure_draft() { return Err("网格历史未包含结构草稿".into()); }
    if run.entry == Entry::File && session.document.has_deferred_geometry() != (version != 0) {
        return Err(format!("独立模型第 {version} 个网格版本的延迟编码状态不符"));
    }
    if run.source != digest(world, chosen_glb::asset_path())? { return Err("网格编辑在点击保存前改写了源文件".into()); }
    Ok(modeling_positions(world))
}

pub(super) fn scene_tab(world: &mut World) -> Option<Entity> {
    world.query::<(Entity, &SceneDocumentButton)>().iter(world).find_map(|(entity, button)|
        (matches!(button, SceneDocumentButton::Activate(scene) if scene.as_str() == "M1-SAMPLE")
            && ui_visible(world, entity)).then_some(entity))
}

pub(super) fn editor_button(world: &mut World, action: EditorAction) -> Option<Entity> {
    world.query_filtered::<(Entity, &SceneEditorActionButton), Without<bevy::ui::InteractionDisabled>>()
        .iter(world).find_map(|(entity, button)| (button.0 == action && ui_visible(world, entity)).then_some(entity))
}

fn rig_button(world: &mut World, wanted: RigAction) -> Option<Entity> {
    world.query_filtered::<(Entity, &RigAction), Without<bevy::ui::InteractionDisabled>>().iter(world)
        .find_map(|(entity, action)| (*action == wanted && ui_visible(world, entity)).then_some(entity))
}

fn tool_exit(world: &mut World, entry: Entry) -> Option<Entity> {
    let preview = world.resource::<AssetPreviewState>();
    let path = chosen_glb::asset_path();
    if !preview.scene_tool_active() || preview.selected_path.as_deref() != Some(path) { return None; }
    if entry == Entry::Rig {
        let status = world.resource::<RiggingState>().validation_status();
        if !status.open || status.busy || status.source != Some(path) { return None; }
        return rig_button(world, RigAction::Close);
    }
    let absolute = world.resource::<DocumentState>().asset_root().join(path);
    let session = world.resource::<AnimationEditorState>().sessions.get(&absolute)?;
    if preview.modeling_base_document(&session.document).is_none() || session.dirty() || session.timeline_open { return None; }
    if entry == Entry::Morph {
        let state = world.resource::<MeshEditState>();
        let base = state.native_model_base()?;
        let morph = world.resource::<MorphTool>().editing_source()?;
        if !state.input_ready() || base.source != absolute || base.node != 5
            || !morph.matches(state) || morph.primitive.mesh != 0 || morph.primitive.primitive != 0
            || preview.selected_tab != Some(base.tab) || !std::sync::Arc::ptr_eq(&base.document, &session.document)
        { return None; }
        world.query::<(Entity, &MorphAction)>().iter(world).find_map(|(entity, action)|
            (matches!(action, MorphAction::Cancel) && ui_visible(world, entity)).then_some(entity))
    } else {
        let picks = world.resource::<WeightEditor>().selected_tree(preview.selected_tab)?;
        if !matches!(picks[1], TreePick::Mesh { node: 5, mesh: 0, primitive: Some(0) }) { return None; }
        weight_button(world, WeightAction::Close)
    }
}

fn weight_button(world: &mut World, wanted: WeightAction) -> Option<Entity> {
    world.query_filtered::<(Entity, &WeightAction), Without<bevy::ui::InteractionDisabled>>().iter(world)
        .find_map(|(entity, action)| (*action == wanted && ui_visible(world, entity)).then_some(entity))
}

// 同时读取全部同源摆放当前可见的图元。等待真正的画面采用，不强制刷新或替换场景实体。
pub(super) fn instances(world: &mut World) -> Option<Value> {
    let session = world.resource::<EditorAuthoringSession>();
    let mut ids: Vec<_> = session.draft.as_ref()?.placements.placements.iter()
        .filter(|p| p.asset_path == chosen_glb::asset_path() && p.asset_target.is_scene0())
        .map(|p| p.id.clone()).collect();
    ids.sort();
    let positions = native_mesh::instance_positions(world, ids.first()?)?;
    mesh_instances::matches_all(world, &ids[1..], &positions)
        .then(|| json!({"ids":ids,"positions":positions}))
}

pub(super) fn model_canvas(world: &mut World, entry: Entry) -> Result<Option<(Entity, DVec2)>, String> {
    let window = world.query_filtered::<Entity, With<PrimaryWindow>>().single(world).map_err(|_| "缺少验收窗口")?;
    let (center, cursor) = if entry == Entry::Mesh {
        let Some(scene) = native_mesh::canvas(world) else { return Ok(None); };
        scene
    } else {
        let Ok((layout, cursor)) = world.query_filtered::<(&UiGlobalTransform, &RelativeCursorPosition), With<AssetPreviewCanvas>>()
            .single(world) else { return Ok(None); };
        (layout.translation.as_dvec2(), *cursor)
    };
    if !cursor.cursor_over() {
        move_cursor(world, window, center);
        return Ok(None);
    }
    Ok(Some((window, center)))
}

// 仅对已核验归属的小型双图元样例做逐文件比对。
fn digest(world: &World, file: &str) -> Result<String, String> {
    let path = world.resource::<DocumentState>().asset_root().join(file);
    std::fs::read(path).map(|bytes| bytes_hash(&bytes)).map_err(|e| e.to_string())
}

fn observed_node(world: &mut World, mesh: &EditorGltfMeshSelection) -> Result<Option<Value>, String> {
    let node = mesh.node_index.ok_or("场景网格缺少源节点编号")?;
    let index = mesh.mesh_index.ok_or("场景网格缺少源网格编号")?;
    let name = mesh.node_path.last().ok_or("场景网格缺少源对象名称")?;
    let path = chosen_glb::asset_path();
    let absolute = world.resource::<DocumentState>().asset_root().join(path);
    let active = world.resource::<PresetWorkspaceState>().active_tab;
    let preview = world.resource::<AssetPreviewState>();
    if gltf_tree::central_glb(world.resource::<AssetPreviewWorkspace>(), active) != Some(path)
        || preview.selected_path.as_deref() != Some(path) || !preview.render_visible
        || !matches!(preview.content, AssetPreviewContent::Model { phase: AssetPreviewPhase::Ready, .. })
    { return Ok(None); }
    let animation = world.resource::<AnimationEditorState>();
    if animation.timeline_shown() || animation.editing_animation() || animation.directory_pick.is_some()
        || feathrise_editor_animation::timeline_dock_probe(world).is_some()
    { return Err("打开网格对象不应启动动画或展开时间轴".into()); }
    // 目录解析、行池换绑和右栏文字更新分帧完成，核对实际选区、可见行及其背景色。
    let pick = world.resource::<GlbTreeSelection>();
    if pick.path.as_deref() != Some(absolute.as_path())
        || pick.single_item() != Some(ContentItem { kind: ContentKind::Node, id: node })
        || !gltf_tree::validation_tree_settled(world, &absolute)
        || gltf_tree::validation_node_row(world, node).is_none_or(|row| !ui_visible(world, row))
    { return Ok(None); }
    let fields = validation_item_fields(world);
    if !fields.first().is_some_and(|title| title == "来源信息") || !fields.contains(name)
        || !fields.contains(&format!("Node{node}")) || !fields.contains(&format!("Mesh{index}"))
        || source_name_input_for_validation(world).is_none()
        || !matches!(source_position_field_for_validation(world), Some((_, "源 GLB")))
    {
        return Ok(None);
    }
    let Some(axes) = file_axes_for_validation(world, name, None) else { return Ok(None); };
    Ok(Some(json!({"placement":mesh.placement_id, "path":path, "node":node, "mesh":index,
        "fields":fields, "source_glb_axes":axes, "visible_selected":true, "timeline_closed":true, "screenshot":SCREENSHOT})))
}
