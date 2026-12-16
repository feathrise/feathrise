//! 独立 GLB 的真实表面编辑入口。还原选区 UV 后再执行原本的细分存盘断言。

use super::{*, super::{AnimationEditorState, AssetPreviewState, FileAction, FileManagerButton,
    FileManagerState, picker_row}};
use crate::authoring::mesh_edit::{MeshSurfaceAction, MeshUvPreview, NodeAction, NodeKind};
use crate::authoring::mesh_edit::{PaintAction, UvCheck, SWATCHES};
use crate::ui::{color_picker::{ColorSlider, Picker}, sidebars::EditorRightSidebarTab as Page};
use crate::viewport::modes::SurfaceColorChannel;
use crate::{components::SceneEditorLayoutButton, resources::SceneEditorLayoutState, types::EditorLayoutAction};
use feathrise_editor_animation_model::data::MaterialSlot;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(in super::super) enum Step {
    Open, Select, Unwrap, Image, Pick, Confirm, History(usize), Release(usize), Close,
    Inspect, InspectFaces(usize), InspectCapture,
    OpenFromHidden, Properties, ReturnToTool, ColorPreset, Palette, Slider, SliderPreview, Number, Type(Entity), Enter(Entity),
    ColorPreview, Collapse, Create, Material, ReleaseMaterial, RestoreSelection,
    Nodes(usize), NodePublished, NodeChange, NodeLoad, NodeUndo, NodeRelease, NodeClose, Reselect, Import,
    NodeLoaded, PaintColor, PaintPoint, PaintCheck, PaintVisible, PaintRelease, PaintClose,
}

const HISTORY: [usize; 5] = [2, 1, 2, 1, 0];
const CHECKS: [UvCheck; 3] = [UvCheck::Overlap, UvCheck::Stretch, UvCheck::Collapsed];
const UV_STEP: &str = "standalone_glb_uv_check";
const CUSTOM: [u8; 3] = [39, 72, 64];

/// 读取实际可见图元和已加载的材质、贴图，不使用待应用的文档数据代替画面。
fn displayed(world: &World) -> Option<(&[[f32; 2]], bool)> {
    let entity = visible_mesh(world)?;
    let mesh = &world.get::<Mesh3d>(entity)?.0;
    let material = &world.get::<MeshMaterial3d<StandardMaterial>>(entity)?.0;
    let mesh = world.resource::<Assets<Mesh>>().get(mesh)?;
    let material = world.resource::<Assets<StandardMaterial>>().get(material)?;
    if let Some(image) = &material.base_color_texture { world.resource::<Assets<Image>>().get(image)?; }
    match mesh.attribute(Mesh::ATTRIBUTE_UV_0)? {
        bevy::mesh::VertexAttributeValues::Float32x2(uv) => Some((uv, material.base_color_texture.is_some())),
        _ => None,
    }
}

pub(super) fn ready(world: &World, run: &Run, offset: usize) -> bool {
    let animation = world.resource::<AnimationEditorState>();
    !animation.busy() && world.resource::<MeshEditState>().input_ready()
        && animation.sessions.get(&run.assets.join(PATH)).is_some_and(|session| {
            session.cursor == run.author.mesh_cursor + 2 + offset
                && modeling_document_ready(world.resource::<AssetPreviewState>(), &session.document)
        })
}

/// 文档换代早于工具栏重挂，须等真实 UV 图像、按钮与 GPU 绘制证据全部到齐。
fn capture_surface(world: &mut World, run: &mut Run, nodes: bool) -> Result<bool, String> {
    let action = if nodes { MeshSurfaceAction::Nodes(NodeAction::Apply) } else { MeshSurfaceAction::Unwrap };
    if !world.resource::<MeshEditState>().surface_open()
        || validation_mesh_button(world, Some(MeshEditAction::Surface(action))).is_none()
    { return Ok(false); }
    let Some(panel) = visible(world, |_: &MeshUvPreview| true) else { return Ok(false); };
    if world.get::<ImageNode>(panel).is_none_or(|image| image.image == Handle::default()) { return Ok(false); }
    let Some([min, max]) = panel_pixels(world, panel) else { return Ok(false); };
    let region = URect::from_corners(Vec2::from(min).as_uvec2(), Vec2::from(max).as_uvec2());
    use super::super::evidence::Region;
    let (name, area) = if nodes { ("standalone-glb-material-nodes.png", Region::NodePreview(region)) }
        else if world.resource::<MeshEditState>().checking_uv() { ("standalone-glb-uv-check.png", Region::Uv(region)) }
        else { ("standalone-glb-surface.png", Region::Uv(region)) };
    super::super::capture_region(world, run, name, Some(area))
}

pub(super) fn button(world: &mut World, run: &mut Run, window: Entity, action: MeshSurfaceAction) -> bool {
    let entity = validation_mesh_button(world, Some(MeshEditAction::Surface(action)));
    click_entity(world, run, window, entity)
}

fn paint_bytes(world: &World, run: &Run) -> Result<Vec<u8>, String> {
    let doc = &world.resource::<AnimationEditorState>().sessions[&run.assets.join(PATH)].document;
    let mesh = doc.disk_mesh_index(0).ok_or("缺少绘制网格")?;
    doc.inspect_structure(|d| d.base_paint_source(0, mesh, 0))?.0.ok_or("缺少画笔贴图".into())
}

pub(super) fn advance(world: &mut World, run: &mut Run, window: Entity, step: Step) -> Result<Option<Stage>, String> {
    let next = match step {
        Step::Open => {
            if !ready(world, run, 0) { return Ok(None); }
            let Some((uv, false)) = displayed(world) else { return Ok(None); };
            run.author.uv_before = uv.to_vec();
            run.steps.insert("surface_entry_page".into(), json!(format!("{:?}", world.resource::<SceneEditorSidebarState>().right)));
            if !click(world, run, window, |b: &SceneEditorLayoutButton| b.0 == EditorLayoutAction::Inspector) {
                return Ok(None);
            }
            Step::OpenFromHidden
        }
        Step::OpenFromHidden => {
            if world.resource::<SceneEditorLayoutState>().inspector_shown() { return Ok(None); }
            if !button(world, run, window, MeshSurfaceAction::Toggle) { return Ok(None); }
            Step::Properties
        }
        Step::Properties => {
            if !world.resource::<SceneEditorLayoutState>().inspector_shown()
                || world.resource::<SceneEditorSidebarState>().right != Page::Surface
                || !click(world, run, window, |b: &SceneEditorSidebarTabButton| b.0 == EditorSidebarTab::Right(Page::Scene)) {
                return Ok(None);
            }
            Step::ReturnToTool
        }
        Step::ReturnToTool => {
            if !world.resource::<SceneEditorSidebarState>().tab_active(EditorSidebarTab::Right(Page::Scene))
                || validation_mesh_button(world, Some(MeshEditAction::Surface(MeshSurfaceAction::Unwrap))).is_some()
                || !click(world, run, window, |b: &SceneEditorSidebarTabButton| b.0 == EditorSidebarTab::Right(Page::Tools)) {
                return Ok(None);
            }
            Step::Inspect
        }
        Step::Inspect => {
            if !world.resource::<MeshEditState>().surface_open()
                || !button(world, run, window, MeshSurfaceAction::Check(UvCheck::Toggle)) { return Ok(None); }
            Step::InspectFaces(0)
        }
        Step::InspectFaces(i) => {
            // 逐项点击真实分类按钮。必须等上一次选面已经生效，不能只检查后台统计。
            let state = world.resource::<MeshEditState>();
            let Some((counts, peak)) = state.uv_check_stats() else { return Ok(None); };
            if i == 0 {
                if counts[..3].contains(&0) || counts[3] != 0 || peak < 2. {
                    return Err(format!("作者夹具未识别出重叠、拉伸与退化面，{counts:?}，峰值 {peak}"));
                }
                run.steps.insert(UV_STEP.into(), json!({
                    "overlap_faces":counts[0], "stretch_faces":counts[1], "collapsed_faces":counts[2],
                    "missing_faces":counts[3], "peak_ratio":peak,
                }));
            } else {
                if !state.surface_selected(MeshSurfaceAction::Check(CHECKS[i-1]))
                    || state.selected_count() != counts[i-1] { return Ok(None); }
                let key = ["selected_overlap", "selected_stretch", "selected_collapsed"][i-1];
                run.steps[UV_STEP][key] = json!(state.selected_count());
            }
            if i == CHECKS.len() { Step::Select } else {
                if !button(world, run, window, MeshSurfaceAction::Check(CHECKS[i])) { return Ok(None); }
                if i == 0 { Step::InspectCapture } else { Step::InspectFaces(i+1) }
            }
        }
        Step::InspectCapture => {
            if !world.resource::<MeshEditState>().surface_selected(MeshSurfaceAction::Check(UvCheck::Overlap))
                || !capture_surface(world, run, false)? { return Ok(None); }
            Step::InspectFaces(1)
        }
        Step::Select => {
            if !world.resource::<MeshEditState>().surface_open() { return Ok(None); }
            let entity = validation_mesh_button(world, Some(MeshEditAction::SelectAll));
            if !click_entity(world, run, window, entity) { return Ok(None); }
            Step::Unwrap
        }
        Step::Unwrap => {
            let state = world.resource::<MeshEditState>();
            if state.kind != MeshElementKind::Face || state.selected_count() == 0
                || state.surface_selected(MeshSurfaceAction::Check(UvCheck::Collapsed)) { return Ok(None); }
            if !button(world, run, window, MeshSurfaceAction::Unwrap) { return Ok(None); }
            Step::Image
        }
        Step::Image => {
            if !ready(world, run, 1) { return Ok(None); }
            let Some((uv, false)) = displayed(world) else { return Ok(None); };
            if uv == run.author.uv_before || world.resource::<MeshEditState>().selected_count() == 0 {
                return Err("展开 UV 后可见坐标未改变或选面丢失".into());
            }
            // 仍在原 UV 小窗，等新一代源文档对应的报告，确认展开后旧诊断和旧图均失效。
            let Some((counts, _)) = world.resource::<MeshEditState>().uv_check_stats() else { return Ok(None); };
            if counts[0] != 0 || counts[2] != 0 || counts[3] != 0 {
                return Err(format!("自动展开后检查仍有重叠、退化或缺失，{counts:?}"));
            }
            run.steps[UV_STEP]["after_unwrap_overlap"] = json!(counts[0]);
            run.author.uv_after = uv.to_vec();
            if !button(world, run, window, MeshSurfaceAction::Check(UvCheck::Toggle)) { return Ok(None); }
            Step::ColorPreset
        }
        Step::ColorPreset => {
            if !button(world, run, window, MeshSurfaceAction::Color(7)) { return Ok(None); }
            Step::Palette
        }
        Step::Palette => {
            if world.resource::<MeshEditState>().surface_color() != SWATCHES[7]
                || !button(world, run, window, MeshSurfaceAction::Palette) { return Ok(None); }
            Step::Slider
        }
        Step::Slider => {
            if !click(world, run, window, |slider: &ColorSlider|
                slider.target == Picker::Surface && slider.channel == 1) { return Ok(None); }
            Step::SliderPreview
        }
        Step::SliderPreview => {
            if !capture(world, run, "standalone-glb-color-slider.png")? { return Ok(None); }
            let green = world.resource::<MeshEditState>().surface_color()[1];
            run.steps.insert("surface_slider_green".into(), json!(green));
            if !(125..=130).contains(&green) { return Err(format!("点击 G 滑杆中点后读到 {green}")); }
            Step::Number
        }
        Step::Number => {
            let Some(field) = visible(world, |c: &SurfaceColorChannel| c.0 == 1) else { return Ok(None); };
            if !click_entity(world, run, window, Some(field)) { return Ok(None); }
            Step::Type(field)
        }
        Step::Type(field) => {
            if world.resource::<ActiveNumericInput>().entity != Some(field) { return Ok(None); }
            key(world, window, KeyCode::Digit7, Key::Character("72".into()), Some("72"));
            Step::Enter(field)
        }
        Step::Enter(field) => {
            if !world.get::<NumericInputEditState>(field).is_some_and(|e| e.editing && e.buffer == "72") { return Ok(None); }
            key(world, window, KeyCode::Enter, Key::Enter, None);
            Step::ColorPreview
        }
        Step::ColorPreview => {
            if world.resource::<MeshEditState>().surface_color() != CUSTOM
                || !capture(world, run, "standalone-glb-custom-color.png")? { return Ok(None); }
            Step::Collapse
        }
        Step::Collapse => {
            if !button(world, run, window, MeshSurfaceAction::Palette) { return Ok(None); }
            Step::Create
        }
        Step::Create => {
            if !button(world, run, window, MeshSurfaceAction::NewMaterial) { return Ok(None); }
            Step::Material
        }
        Step::Material => {
            if !ready(world, run, 2) { return Ok(None); }
            let Some(entity) = visible_mesh(world) else { return Ok(None); };
            let handle = &world.get::<MeshMaterial3d<StandardMaterial>>(entity).ok_or("未显示新建材质")?.0;
            let Some(material) = world.resource::<Assets<StandardMaterial>>().get(handle) else { return Ok(None); };
            let rgb = material.base_color.to_srgba().to_u8_array();
            if rgb[..3] != CUSTOM { return Err(format!("选面材质颜色不符，读到 {rgb:?}")); }
            run.steps.insert("surface_material_rgb".into(), json!(CUSTOM));
            key_state(world, window, KeyCode::ControlLeft, Key::Control, ButtonState::Pressed);
            key_state(world, window, KeyCode::KeyZ, Key::Character("z".into()), ButtonState::Pressed);
            Step::ReleaseMaterial
        }
        Step::ReleaseMaterial => {
            key_state(world, window, KeyCode::KeyZ, Key::Character("z".into()), ButtonState::Released);
            key_state(world, window, KeyCode::ControlLeft, Key::Control, ButtonState::Released);
            Step::RestoreSelection
        }
        Step::RestoreSelection => {
            if !ready(world, run, 1) { return Ok(None); }
            let all = validation_mesh_button(world, Some(MeshEditAction::SelectAll));
            if !click_entity(world, run, window, all) { return Ok(None); }
            Step::Nodes(0)
        }
        Step::Nodes(i) => {
            use NodeAction::*;
            // 新增渐变，A 保留棋格，B 从金色切到棋格再到深色，接粗糙度，验证实际烘焙。
            let actions = [Toggle, Select(1), Tint, Select(-1), Add(NodeKind::Gradient), Link(1), Link(1), Adjust(1), Output(1), Apply];
            if !button(world, run, window, MeshSurfaceAction::Nodes(actions[i])) { return Ok(None); }
            if i + 1 == actions.len() { Step::NodePublished } else { Step::Nodes(i+1) }
        }
        Step::NodePublished => {
            if !ready(world, run, 2) { return Ok(None); }
            let Some(entity) = visible_mesh(world) else { return Ok(None); };
            let handle = world.get::<MeshMaterial3d<StandardMaterial>>(entity).ok_or("模型缺少可见材质")?;
            let Some(material) = world.resource::<Assets<StandardMaterial>>().get(&handle.0) else { return Ok(None); };
            for map in [&material.base_color_texture, &material.metallic_roughness_texture] {
                let Some(map) = map.as_ref().and_then(|h| world.resource::<Assets<Image>>().get(h)) else { return Ok(None); };
                if map.size() != UVec2::splat(512) { return Err("节点贴图尺寸与烘焙不符".into()); }
            }
            let session = &world.resource::<AnimationEditorState>().sessions[&run.assets.join(PATH)];
            let recipe = session.document.material_nodes(session.document.material_count()-1).ok_or("材质没有节点配方")?;
            if recipe["nodes"][0]["color"] != json!(CUSTOM) || recipe["nodes"][3]["inputs"] != json!([2,0]) || recipe["nodes"][3]["amount"] != 2
                || recipe["base"] != 3 || recipe["maps"][0] != 3 || recipe != &world.resource::<MeshEditState>().node_snapshot() {
                return Err(format!("节点连接和实际输出不一致，{recipe}"));
            }
            if !capture_surface(world, run, true)? { return Ok(None); }
            Step::NodeChange
        }
        Step::NodeChange => {
            if !button(world, run, window, MeshSurfaceAction::Nodes(NodeAction::Add(NodeKind::Noise))) {
                return Ok(None);
            }
            Step::NodeLoad
        }
        Step::NodeLoad => {
            if world.resource::<MeshEditState>().node_snapshot()["base"] != 4
                || !button(world, run, window, MeshSurfaceAction::Nodes(NodeAction::Load)) { return Ok(None); }
            Step::NodeLoaded
        }
        Step::NodeLoaded => {
            if !ready(world, run, 2) { return Ok(None); }
            let recipe = world.resource::<MeshEditState>().node_snapshot();
            if recipe["base"] != 3 || recipe["maps"][0] != 3 { return Ok(None); }
            if !button(world, run, window, MeshSurfaceAction::Paint(PaintAction::Toggle)) { return Ok(None); }
            run.steps.insert("standalone_glb_material_nodes".into(), json!({
                "reloaded_recipe":recipe, "visible_base_and_metallic_roughness":true, "edge":512,
            }));
            Step::PaintColor
        }
        Step::PaintColor => {
            if !world.resource::<MeshEditState>().paint_open() { return Ok(None); }
            run.author.paint_before = paint_bytes(world, run)?;
            Step::PaintPoint
        }
        Step::PaintPoint => {
            let state = world.resource::<MeshEditState>();
            // 只在按下前等释放门。画笔按下后会主动捕获，仍须送达对应的松开事件。
            if run.author.pointer.is_none() && (!state.paint_open() || state.releasing_mouse()
                || state.surface_color() != CUSTOM) {
                return Ok(None);
            }
            let Some((_, node)) = fixture_model(world, Fixture::Static) else { return Ok(None); };
            let [a,b,c] = &run.author.mesh_topology[..3] else { return Err("缺少绘制目标面".into()); };
            let center = (Vec3::from(*a) + Vec3::from(*b) + Vec3::from(*c)) / 3.0;
            let point = world.get::<GlobalTransform>(node).ok_or("目标变换缺失")?.transform_point(center);
            let Some(cursor) = project_point(world, point) else { return Ok(None); };
            if !pointer_click(world, &mut run.author.pointer, window, cursor, MouseButton::Left) { return Ok(None); }
            Step::PaintCheck
        }
        Step::PaintCheck => {
            if !ready(world, run, 3) || !matches!(displayed(world), Some((_, true))) { return Ok(None); }
            let doc = &world.resource::<AnimationEditorState>().sessions[&run.assets.join(PATH)].document;
            let slot = doc.slot_material(MaterialSlot { node:0, primitive:0 }).flatten().ok_or("绘制后材质缺失")?;
            if doc.material_nodes(slot).is_some() { return Err("画笔结果保留了失效的节点配方".into()); }
            // 同一自定义色已参与节点烘焙，只统计这次笔触实际改变的像素。
            let decode = |bytes: &[u8]| image::load_from_memory(bytes).map(|img| img.to_rgba8()).map_err(|e| e.to_string());
            let png = decode(&paint_bytes(world, run)?)?;
            let painted = png.pixels().zip(decode(&run.author.paint_before)?.pixels())
                .filter(|(p, before)| p.0[..3] == CUSTOM && p != before).count();
            if painted == 0 || painted == png.pixels().len() { return Err("画笔未局部改变命中区域".into()); }
            run.steps.insert("standalone_glb_texture_paint".into(), json!({"brush_pixels":painted, "color":CUSTOM}));
            Step::PaintVisible
        }
        Step::PaintVisible => {
            if validation_mesh_button(world, Some(MeshEditAction::Surface(MeshSurfaceAction::Paint(PaintAction::Brush)))).is_none() {
                return Ok(None);
            }
            if !capture(world, run, "standalone-glb-texture-paint.png")? { return Ok(None); }
            key_state(world, window, KeyCode::ControlLeft, Key::Control, ButtonState::Pressed);
            key_state(world, window, KeyCode::KeyZ, Key::Character("z".into()), ButtonState::Pressed);
            Step::PaintRelease
        }
        Step::PaintRelease => {
            key_state(world, window, KeyCode::KeyZ, Key::Character("z".into()), ButtonState::Released);
            key_state(world, window, KeyCode::ControlLeft, Key::Control, ButtonState::Released);
            Step::PaintClose
        }
        Step::PaintClose => {
            if !ready(world, run, 2) { return Ok(None); }
            let doc = &world.resource::<AnimationEditorState>().sessions[&run.assets.join(PATH)].document;
            if doc.material_nodes(doc.material_count()-1) != Some(&run.steps["standalone_glb_material_nodes"]["reloaded_recipe"]) {
                return Err("撤销画笔后没有恢复烘焙材质".into());
            }
            if !button(world, run, window, MeshSurfaceAction::Paint(PaintAction::Toggle)) { return Ok(None); }
            run.steps["standalone_glb_texture_paint"]["undo_restored_nodes"] = json!(true);
            Step::NodeUndo
        }
        Step::NodeUndo => {
            if world.resource::<MeshEditState>().paint_open() || world.resource::<MeshEditState>().releasing_mouse() {
                return Ok(None);
            }
            key_state(world, window, KeyCode::ControlLeft, Key::Control, ButtonState::Pressed);
            key_state(world, window, KeyCode::KeyZ, Key::Character("z".into()), ButtonState::Pressed);
            Step::NodeRelease
        }
        Step::NodeRelease => {
            key_state(world, window, KeyCode::KeyZ, Key::Character("z".into()), ButtonState::Released);
            key_state(world, window, KeyCode::ControlLeft, Key::Control, ButtonState::Released);
            Step::NodeClose
        }
        Step::NodeClose => {
            if !ready(world, run, 1) || !matches!(displayed(world), Some((_, false))) { return Ok(None); }
            run.steps["standalone_glb_material_nodes"]["undo_visible"] = json!(true);
            Step::Reselect
        }
        Step::Reselect => {
            if world.resource::<MeshEditState>().nodes_open() { return Ok(None); }
            if world.resource::<MeshEditState>().selected_count() == 0 {
                let entity = validation_mesh_button(world, Some(MeshEditAction::SelectAll));
                if !click_entity(world, run, window, entity) { return Ok(None); }
            }
            Step::Import
        }
        Step::Import => {
            if world.resource::<MeshEditState>().selected_count() == 0 { return Ok(None); }
            if !button(world, run, window, MeshSurfaceAction::Texture) { return Ok(None); }
            Step::Pick
        }
        Step::Pick | Step::Confirm => {
            let files = world.resource::<FileManagerState>();
            let Some(picker) = files.windows.iter().find(|window| window.is_image_picker()) else { return Ok(None); };
            if let Some(error) = &picker.error { return Err(format!("图片选择窗读取失败：{error}")); }
            if picker.loading { return Ok(None); }
            let id = picker.id;
            if step == Step::Pick {
                let row = picker_row(world, id, "swatch.png");
                if !click_entity(world, run, window, row) { return Ok(None); }
                Step::Confirm
            } else {
                let confirm = visible(world, |button: &FileManagerButton| button.window == Some(id)
                    && button.action == FileAction::ChooseClip).filter(|e| world.get::<InteractionDisabled>(*e).is_none());
                if !click_entity(world, run, window, confirm) { return Ok(None); }
                Step::History(0)
            }
        }
        Step::History(index) | Step::Release(index) => {
            let offset = HISTORY[index];
            let pressed = step == Step::History(index);
            if pressed {
                if !ready(world, run, offset) { return Ok(None); }
                let Some((uv, textured)) = displayed(world) else { return Ok(None); };
                let expected = if offset == 0 { &run.author.uv_before } else { &run.author.uv_after };
                if uv != expected || textured != (offset == 2) { return Ok(None); }
                if index == 0 && !capture_surface(world, run, false)? { return Ok(None); }
                if index + 1 == HISTORY.len() {
                    if !button(world, run, window, MeshSurfaceAction::Toggle) { return Ok(None); }
                    return Ok(Some(Stage::Surface(Step::Close)));
                }
            }
            let (code, name) = if HISTORY[index + 1] > offset { (KeyCode::KeyY, "y") } else { (KeyCode::KeyZ, "z") };
            if pressed {
                key_state(world, window, KeyCode::ControlLeft, Key::Control, ButtonState::Pressed);
                key_state(world, window, code, Key::Character(name.into()), ButtonState::Pressed);
                Step::Release(index)
            } else {
                key_state(world, window, code, Key::Character(name.into()), ButtonState::Released);
                key_state(world, window, KeyCode::ControlLeft, Key::Control, ButtonState::Released);
                Step::History(index + 1)
            }
        }
        Step::Close => {
            if world.resource::<MeshEditState>().surface_open() { return Ok(None); }
            let restored = world.resource::<SceneEditorSidebarState>().right;
            if json!(format!("{restored:?}")) != run.steps["surface_entry_page"]
                || world.resource::<SceneEditorLayoutState>().inspector_shown() { return Err("退出 UV 未恢复右栏".into()); }
            if !click(world, run, window, |b: &SceneEditorLayoutButton| b.0 == EditorLayoutAction::Inspector) {
                return Ok(None);
            }
            run.steps.insert("standalone_glb_surface".into(), json!({
                "hidden_sidebar_restored":true, "properties_roundtrip":true,
                "uv_changed":true, "uv_count":run.author.uv_after.len(), "picked_image":"swatch.png",
                "texture_loaded":true, "history_offsets":HISTORY, "undo_redo_visible":true,
                "restored_before_mesh_save": true,
            }));
            return Ok(Some(Stage::Draft(Edit::Mesh)));
        }
    };
    Ok(Some(Stage::Surface(next)))
}
