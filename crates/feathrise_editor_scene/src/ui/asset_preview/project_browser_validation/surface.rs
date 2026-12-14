//! 独立 GLB 的真实表面编辑入口。还原选区 UV 后再执行原本的细分存盘断言。

use super::{*, super::{AnimationEditorState, AssetPreviewState, FileAction, FileManagerButton,
    FileManagerState, picker_row}};
use crate::authoring::mesh_edit::{MeshSurfaceAction, MeshUvPreview};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(in super::super) enum Step {
    Open, Select, Unwrap, Image, Pick, Confirm, History(usize), Release(usize), Close,
}

const HISTORY: [usize; 5] = [2, 1, 2, 1, 0];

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
fn capture_surface(world: &mut World, run: &mut Run) -> Result<bool, String> {
    if !world.resource::<MeshEditState>().surface_open()
        || validation_mesh_button(world, Some(MeshEditAction::Surface(MeshSurfaceAction::Unwrap))).is_none()
    { return Ok(false); }
    let Some(panel) = visible(world, |_: &MeshUvPreview| true) else { return Ok(false); };
    if world.get::<ImageNode>(panel).is_none_or(|image| image.image == Handle::default()) { return Ok(false); }
    let Some([min, max]) = panel_pixels(world, panel) else { return Ok(false); };
    let region = URect::from_corners(Vec2::from(min).as_uvec2(), Vec2::from(max).as_uvec2());
    super::super::capture_region(world, run, "standalone-glb-surface.png",
        Some(super::super::evidence::Region::Uv(region)))
}

fn button(world: &mut World, run: &mut Run, window: Entity, action: MeshSurfaceAction) -> bool {
    let entity = validation_mesh_button(world, Some(MeshEditAction::Surface(action)));
    click_entity(world, run, window, entity)
}

pub(super) fn advance(world: &mut World, run: &mut Run, window: Entity, step: Step) -> Result<Option<Stage>, String> {
    let next = match step {
        Step::Open => {
            if !ready(world, run, 0) { return Ok(None); }
            let Some((uv, false)) = displayed(world) else { return Ok(None); };
            run.author.uv_before = uv.to_vec();
            if !button(world, run, window, MeshSurfaceAction::Toggle) { return Ok(None); }
            Step::Select
        }
        Step::Select => {
            if !world.resource::<MeshEditState>().surface_open() { return Ok(None); }
            let entity = validation_mesh_button(world, Some(MeshEditAction::SelectAll));
            if !click_entity(world, run, window, entity) { return Ok(None); }
            Step::Unwrap
        }
        Step::Unwrap => {
            let state = world.resource::<MeshEditState>();
            if state.kind != MeshElementKind::Face || state.selected_count() == 0 { return Ok(None); }
            if !button(world, run, window, MeshSurfaceAction::Unwrap) { return Ok(None); }
            Step::Image
        }
        Step::Image => {
            if !ready(world, run, 1) { return Ok(None); }
            let Some((uv, false)) = displayed(world) else { return Ok(None); };
            if uv == run.author.uv_before || world.resource::<MeshEditState>().selected_count() == 0 {
                return Err("展开 UV 后可见坐标未改变或选面丢失".into());
            }
            run.author.uv_after = uv.to_vec();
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
                if index == 0 && !capture_surface(world, run)? { return Ok(None); }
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
            run.steps.insert("standalone_glb_surface".into(), json!({
                "uv_changed":true, "uv_count":run.author.uv_after.len(), "picked_image":"swatch.png",
                "texture_loaded":true, "history_offsets":HISTORY, "undo_redo_visible":true,
                "restored_before_mesh_save": true,
            }));
            return Ok(Some(Stage::Draft(Edit::Mesh)));
        }
    };
    Ok(Some(Stage::Surface(next)))
}
