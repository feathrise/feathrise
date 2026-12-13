//! 场景树打开独立 GLB 时先观察自动定位，再按验收模式编辑、保存并回到场景。

use super::{
    branch_collapsed, chosen_glb, click_control, key, mesh_instances, move_cursor, native_mesh,
    open_scene_tree, request_checked_screenshot, request_screenshot, source_roundtrip,
    right_click_tree, row_arrow, row_name, scene_row, source_glb_entry, ui_visible,
};
use crate::{
    authoring::{EditorAuthoringSession, mesh_edit::MeshEditState},
    components::SceneEditorActionButton,
    types::EditorAction,
    resources::SceneEditorState,
    ui::{
        asset_preview::{AnimationEditorState, AssetPreviewState, AssetPreviewWorkspace, DocumentState,
            gltf_tree, morph_author::{Action as MorphAction, Tool as MorphTool},
            validation_item_fields, weights::{TreePick, WeightEditor}},
        gltf_browser::{EditorGltfBrowserState, EditorGltfMeshSelection},
        scene_context_menu::{SceneMenuAction, visible_action_for_validation},
        scene_documents::SceneDocumentButton,
        scene_source_glb::{file_axes_for_validation, source_name_input_for_validation, source_position_field_for_validation},
        vegetation_preset_editor::VegetationPresetEditorState,
    },
};
use bevy::{input::keyboard::Key, math::DVec2, prelude::*,
    ui::{RelativeCursorPosition, UiGlobalTransform}, window::PrimaryWindow};
use feathrise_scene_content::authoring_io::bytes_hash;
use feathrise_editor_animation_model::{
    data::{ContentItem, ContentKind},
    media::{AssetPreviewCamera, AssetPreviewCanvas, AssetPreviewContent, AssetPreviewPhase},
    request::GlbTreeSelection,
};
use feathrise_editor_core::PresetWorkspaceTab;
use feathrise_editor_weights_model::components::Action as WeightAction;
use serde_json::{Value, json};
use std::sync::{Arc, atomic::{AtomicBool, Ordering}};

const SCREENSHOT: &str = "scene-tree-source-glb-node.png";

#[derive(Clone, Copy, Debug, PartialEq)]
enum Phase {
    Expand(u8), Select(u8), Menu(u8), Open(u8), Locate, Capture,
    Tool, CloseTool(u8), ClosedTool,
    Enter, SelectVertices, Move, Drag, Preview, Confirm, Committed, Save(u8), Saved,
    Back(u8), Returned, ReturnCapture,
}

#[derive(Resource)]
struct Run {
    phase: Phase,
    action: SceneMenuAction,
    id: String,
    mesh: Option<EditorGltfMeshSelection>,
    morph_visible: Arc<AtomicBool>,
    proof: Value,
    source: String,
    scene: String,
}

pub(in crate::standalone::validation_fixture) fn advance_saved_source_glb(world: &mut World) -> Result<Option<Value>, String> {
    if !world.contains_resource::<Run>() {
        // 先完整走完原脏场景拦截、保存、文件根打开和关闭重开，再测试同一个摆放的对象入口。
        let Some(proof) = source_glb_entry::advance_saved(world)? else { return Ok(None); };
        let id = chosen_glb::record(world).ok_or("返回场景时缺少刚保存的摆放")?.id.clone();
        world.insert_resource(Run { phase: Phase::Expand(0), action: SceneMenuAction::EditSourceGlb,
            id, mesh: None, morph_visible: default(), proof, source: String::new(), scene: String::new() });
    }
    world.resource_scope(|world, mut run: Mut<Run>| {
        let phase = run.phase;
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
                click_control(world, name, frame)?.map_or(Phase::Menu(0), Phase::Select)
            }
            Phase::Menu(frame) => {
                if frame == 0 {
                    let Some(mesh) = world.resource::<EditorGltfBrowserState>().transform_source_node()
                        .filter(|mesh| mesh.placement_id == run.id) else { return Ok(None); };
                    run.mesh = Some(mesh.clone());
                }
                let Some(row) = scene_row(world, &run.id, true) else { return Ok(None); };
                let Some(name) = row_name(world, row) else { return Ok(None); };
                right_click_tree(world, Some(row), name, frame)?.map_or(Phase::Open(0), Phase::Menu)
            }
            Phase::Open(3) => if run.action == SceneMenuAction::EditSourceGlb { Phase::Locate } else { Phase::Tool },
            Phase::Open(frame) => {
                let Some(button) = visible_action_for_validation(world, run.action)
                    else { return Ok(None); };
                Phase::Open(click_control(world, button, frame)?.unwrap_or(3))
            }
            Phase::CloseTool(3) => Phase::ClosedTool,
            Phase::Tool | Phase::CloseTool(_) => {
                // 不补点源文件按钮。只有真实工具已接管正确节点、图元及画布才操作关闭。
                let Some(button) = tool_exit(world, run.action) else { return Ok(None); };
                if let Phase::CloseTool(frame) = phase {
                    // 截图回执只消费一次。后续按下和松开必须继续走同一轮指针点击。
                    if frame == 0 {
                        if !native_mesh::screenshot_done(world)? { return Ok(None); }
                        // 视锥可见不保证首帧着色管线已经编译完成。仅按实窗回读结果重采，期间不关闭工具。
                        if run.action == SceneMenuAction::NewSourceMorph && !run.morph_visible.load(Ordering::Acquire) {
                            run.phase = Phase::Tool;
                            return Ok(None);
                        }
                    }
                    Phase::CloseTool(click_control(world, button, frame)?.unwrap_or(3))
                } else {
                    let (tool, name) = if run.action == SceneMenuAction::NewSourceMorph {
                        ("morph", "scene-tree-source-glb-morph.png")
                    } else { ("weights", "scene-tree-source-glb-weights.png") };
                    let mut proof = json!({"node":5,"mesh":0,"primitive":0,"screenshot":name});
                    if run.action == SceneMenuAction::NewSourceMorph {
                        let Some(visible) = capture_morph(world, name, run.morph_visible.clone())? else { return Ok(None); };
                        proof["visible_mesh"] = visible;
                    } else {
                        request_screenshot(world, name)?;
                    }
                    run.proof["startup"]["source_glb_entry"][tool] = proof;
                    Phase::CloseTool(0)
                }
            }
            Phase::ClosedTool => {
                if world.resource::<MeshEditState>().active()
                    || world.resource::<WeightEditor>().selected_tree(world.resource::<AssetPreviewState>().selected_tab).is_some()
                    || tool_exit(world, run.action).is_some()
                { return Ok(None); }
                Phase::Back(0)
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
                let Some((window, center)) = model_canvas(world)? else { return Ok(None); };
                move_cursor(world, window, center);
                key(world, KeyCode::Tab, Key::Tab, None)?;
                Phase::SelectVertices
            }
            Phase::SelectVertices => {
                if !world.resource::<MeshEditState>().input_ready() { return Ok(None); }
                key(world, KeyCode::KeyA, Key::Character("a".into()), None)?;
                Phase::Move
            }
            Phase::Move => {
                if world.resource::<MeshEditState>().selected_count() == 0 { return Ok(None); }
                key(world, KeyCode::KeyG, Key::Character("g".into()), None)?;
                Phase::Drag
            }
            Phase::Drag => {
                if !world.resource::<MeshEditState>().moving() { return Ok(None); }
                let Some((window, center)) = model_canvas(world)? else { return Ok(None); };
                move_cursor(world, window, center + DVec2::new(35.0, 15.0));
                Phase::Preview
            }
            Phase::Preview => {
                if world.resource::<AssetPreviewState>().displayed_gesture.is_none() { return Ok(None); }
                request_screenshot(world, "scene-glb-roundtrip-drag.png")?;
                Phase::Confirm
            }
            Phase::Confirm => {
                if !native_mesh::screenshot_done(world)? { return Ok(None); }
                key(world, KeyCode::Enter, Key::Enter, None)?;
                Phase::Committed
            }
            Phase::Committed => {
                let path = world.resource::<DocumentState>().asset_root().join(chosen_glb::asset_path());
                let animation = world.resource::<AnimationEditorState>();
                let Some(session) = animation.sessions.get(&path) else { return Ok(None); };
                if animation.busy() || !session.dirty() || !session.document.has_structure_draft()
                    || world.resource::<AssetPreviewState>().modeling_base_document(&session.document).is_none()
                { return Ok(None); }
                if run.source != digest(world, chosen_glb::asset_path())? {
                    return Err("模型草稿在点击保存之前改写了源文件".into());
                }
                key(world, KeyCode::Tab, Key::Tab, None)?;
                Phase::Save(0)
            }
            Phase::Save(3) => Phase::Saved,
            Phase::Save(frame) => {
                if world.resource::<MeshEditState>().active() { return Ok(None); }
                let Some(button) = world.query_filtered::<(Entity, &SceneEditorActionButton), Without<bevy::ui::InteractionDisabled>>()
                    .iter(world).find_map(|(entity, button)| (button.0 == EditorAction::Save && ui_visible(world, entity)).then_some(entity))
                    else { return Ok(None); };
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
                Phase::Back(0)
            }
            Phase::Back(3) => Phase::Returned,
            Phase::Back(frame) => {
                // 子项属性页不显示文件的更多菜单，直接单击原场景标签返回。
                let Some(tab) = world.query::<(Entity, &SceneDocumentButton)>().iter(world).find_map(|(entity, button)|
                    (matches!(button, SceneDocumentButton::Activate(scene) if scene.as_str() == "M1-SAMPLE")
                        && ui_visible(world, entity)).then_some(entity)) else { return Ok(None); };
                click_control(world, tab, frame)?.map_or(Phase::Returned, Phase::Back)
            }
            Phase::Returned | Phase::ReturnCapture => {
                let active = world.resource::<VegetationPresetEditorState>().active_tab;
                if active != PresetWorkspaceTab::Scene || world.resource::<AssetPreviewWorkspace>().active(active)
                    || !open_scene_tree(world)? || scene_row(world, &run.id, false).is_none()
                { return Ok(None); }
                if world.resource::<SceneEditorState>().dirty { return Err("模型定位不应修改场景".into()); }
                if chosen_glb::skinned() && run.action != SceneMenuAction::RigOrWeights {
                    run.action = if run.action == SceneMenuAction::EditSourceGlb {
                        SceneMenuAction::NewSourceMorph
                    } else { SceneMenuAction::RigOrWeights };
                    run.phase = Phase::Expand(0);
                    return Ok(None);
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

/// 表单先于静置网格异步发布。只接受同版模型、可拾取顶点和真实窗口同时就绪的画面。
fn capture_morph(world: &mut World, name: &str, visible: Arc<AtomicBool>) -> Result<Option<Value>, String> {
    use crate::ui::asset_preview::project_browser_validation::visible_modeling_positions;
    use crate::viewport::{placement_move::MoveCamera, tool_preview::foreground::Foreground};
    use image::GenericImageView;
    let state = world.resource::<MeshEditState>();
    let Some(base) = state.native_model_base() else { return Ok(None); };
    let preview = world.resource::<AssetPreviewState>();
    if let Some(error) = preview.modeling_base_mesh_error(&base.document, base.node, base.entity, base.world) {
        return Err(error.into());
    }
    if !preview.modeling_base_mesh_ready(&base.document, base.node, base.entity, base.world)
        || world.resource::<Foreground>().vertex_count() == 0 { return Ok(None); }
    let Some(vertices) = visible_modeling_positions(world, base.entity, 5) else { return Ok(None); };
    let (canvas, layout) = world.query_filtered::<(&ComputedNode, &UiGlobalTransform), With<AssetPreviewCanvas>>()
        .single(world).map_err(|_| "形态键验收缺少唯一模型画布")?;
    let (size, center, inverse_scale) = (canvas.size(), layout.translation, canvas.inverse_scale_factor());
    let (projection, pose, global) = world.query_filtered::<(&Projection, &Transform, &GlobalTransform), With<AssetPreviewCamera>>()
        .single(world).map_err(|_| "形态键验收缺少唯一模型相机")?;
    if global.to_matrix() != GlobalTransform::from(*pose).to_matrix() { return Ok(None); }
    let Some(camera) = MoveCamera::from_projection(projection, global, size, inverse_scale) else { return Ok(None); };
    let corners: Vec<_> = vertices.iter().filter_map(|p| camera.project(base.world.transform_point3(Vec3::from(*p))))
        .filter(|p| p.abs().max_element() < 0.5).map(|p| center + p * size).collect();
    if corners.len() != vertices.len() || corners.is_empty() { return Ok(None); }
    let middle = corners.iter().copied().sum::<Vec2>() / corners.len() as f32;
    // 该夹具只有一块蓝色矩形。查它的投影内部和真实顶点深色圆心，避免把网格地面或工具栏算作模型。
    request_checked_screenshot(world, name, super::Screenshot::primary_window(), move |image| {
        let pixel = |p: Vec2| image.get_pixel(p.x as u32, p.y as u32).0;
        let blue = corners.iter().filter(|&&p| {
            let [r,g,b,_] = pixel(p.lerp(middle, 0.6));
            b > r.saturating_add(8) && b > g.saturating_add(4)
        }).count();
        let markers = corners.iter().filter(|&&p| {
            let [r,g,b,_] = pixel(p);
            r.max(g).max(b) < 32 && r.abs_diff(b) < 10
        }).count();
        visible.store(blue >= 2 && markers >= 2, Ordering::Release);
        Ok(())
    })?;
    Ok(Some(json!({"vertices":vertices.len(),"in_view":true,"pixel_check":true})))
}

fn tool_exit(world: &mut World, action: SceneMenuAction) -> Option<Entity> {
    let preview = world.resource::<AssetPreviewState>();
    let path = chosen_glb::asset_path();
    let absolute = world.resource::<DocumentState>().asset_root().join(path);
    let session = world.resource::<AnimationEditorState>().sessions.get(&absolute)?;
    if preview.selected_path.as_deref() != Some(path) || preview.modeling_base_document(&session.document).is_none()
        || session.dirty() || session.timeline_open { return None; }
    if action == SceneMenuAction::NewSourceMorph {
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
        world.query_filtered::<(Entity, &WeightAction), Without<bevy::ui::InteractionDisabled>>().iter(world)
            .find_map(|(entity, action)| (*action == WeightAction::Close && ui_visible(world, entity)).then_some(entity))
    }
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

fn model_canvas(world: &mut World) -> Result<Option<(Entity, DVec2)>, String> {
    let window = world.query_filtered::<Entity, With<PrimaryWindow>>().single(world).map_err(|_| "缺少验收窗口")?;
    let Ok((layout, cursor)) = world.query_filtered::<(&UiGlobalTransform, &RelativeCursorPosition), With<AssetPreviewCanvas>>()
        .single(world) else { return Ok(None); };
    let center = layout.translation.as_dvec2();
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
    let active = world.resource::<VegetationPresetEditorState>().active_tab;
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
