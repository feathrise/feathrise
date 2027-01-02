//! 在真实窗口核对空气墙的工具页、属性页、树行和选择/编辑模式，再走公共保存及重开。
use super::{
    StartupScreenshot, canvas, check_ready, click_control, move_cursor, named_button, pointer_click,
    viewport_point as project,
    pointer_context, request_screenshot, ui_visible, visible_text,
};
use crate::{
    authoring::{BoundaryEditState, EditorAuthoringSession, EditorCommand, mesh_edit::{MeshEditState, MeshElementKind, VertexWireSample}},
    components::SceneEditorViewport,
    resources::{SceneCursorHit, SceneEditorState, SceneEditorViewportState},
    ui::{
        file_manager_validation::{click, fixture_focus},
        scene_context_menu::{SceneMenuAction, SceneObjectKey, SceneObjectRow, visible_action_for_validation},
        sidebars::{EditorLeftSidebarTab, EditorRightSidebarTab, EditorSidebarTab, SceneConfigEntries, SceneEditorSidebarTabButton},
        tooltips::{EditorTooltipTarget, TooltipAction},
    },
    types::EditorAction,
    viewport::{modes::{ViewportMode, ViewportModeState}, placement_move::{MoveAxis, scene_move_camera, MoveHandle}},
};
use bevy::{input::{ButtonState, keyboard::Key}, math::DVec2, prelude::*, window::WindowFocused};
use feathrise_editor_core::{EditorSelectionColor, EditorSettings};
use feathrise_editor_ui::UiInteraction;
use feathrise_scene::author_view::SelectionOutline;
use feathrise_scene_content::{SceneBoundaryPath, SceneBoundaryRole};
use serde_json::Value;

#[path = "air_wall/grid_body.rs"]
mod grid_body;
#[path = "air_wall/subdivision.rs"]
pub(in crate::standalone::validation_fixture) mod subdivision;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(in crate::standalone::validation_fixture) enum Step {
    SelectObject(u8),
    ObjectOutline(u8),
    ObjectCaptured,
    ExpandToolbar(u8),
    OpenPalette(Option<(Entity, bool)>),
    HoverPalette,
    LeavePalette(u8),
    PaletteCaptured,
    ChooseColor(Option<(Entity, bool)>),
    ColorOutline(u8),
    ColorCaptured,
    CollisionRow(u8),
    CollisionCaptured,
    MoveObject(u8),
    DragObject(u8),
    UndoObject(u8),
    EndObject(u8),
    EnterGrid,
    Subdivision(subdivision::Step),
    GridPoint(u8),
    GridFocus(u8),
    GridMarkersCaptured,
    GridTool(u8),
    CheckGrid(u8),
    GridCapture,
    GridMove(u8),
    GridDrag(u8),
    GridSaveKey(Entity, ButtonState),
    GridReleased,
    GridReleasedCapture,
    GridHistory(EditorAction),
    GridHistoryClick(EditorAction, Entity, u8),
    GridHistoryApplied(EditorAction),
    GridDoneCapture,
    Module(u8),
    Tool(u8),
    Create(u8),
    First(bool, u8),
    Hover(bool, u8),
    Preview,
    Drop(bool, u8),
    Bend(u8),
    Finish(bool, u8),
    Placed(bool),
    Arrow(u8),
    Tools(u8),
    OtherTool(u8),
    SelectWall(u8),
    MoveWall(u8),
    WallHandle(u8),
    WallHandleCapture,
    DragWall(bool, u8),
    UndoWall(u8),
    StartTab,
    SelectPoint(u8),
    PointTool(u8),
    PointHandle(u8),
    PointHandleCapture,
    ExitTab,
    TreeMenu(bool, u8),
    OpenNew(bool, u8),
    NewWall(bool, u8),
    Focus(u8, u8),
    Focused(u8),
    AllPoints(u8),
    EdgeTool(u8),
    PickEdge(usize, u8),
    CheckEdge(usize),
    EdgePhoto(u8),
    EdgeCaptured,
    AllEdges(u8),
    AllFaces(u8),
    FaceOutline(u8),
    FaceOutlineCaptured,
    FaceHandle(u8),
    FaceCapture,
    DragFace(u8),
    DeleteMenu(bool, u8),
    DeleteWall(bool, u8),
    UndoDelete(u8),
    CheckUndoDelete(u8),
    Capture,
    SelectTerrain(u8),
    TerrainOutline(u8),
    TerrainCaptured,
}

#[derive(Resource)]
struct ObjectMove {
    before: Vec3,
    undo_len: usize,
    pointer: (Entity, DVec2, DVec2),
}

#[derive(Resource)]
struct PlacedWall {
    path: SceneBoundaryPath,
    undo_len: usize,
}

#[derive(Resource)]
struct DeleteProof {
    walls: Value,
    undo_len: usize,
}

#[derive(Resource)]
struct WallPointer((Entity, DVec2, DVec2));

#[derive(Resource)]
struct GridPreview {
    before: Vec<[f32; 3]>,
    positions: Vec<[f32; 3]>,
    undo_len: usize,
    vertex: usize,
    body: grid_body::GridBody,
    wire_target: Vec3,
    wire_frames: usize,
    wire_confirming: usize,
    wire_lines: usize,
    handle_before: Vec3,
    handle_handoff: Option<Vec3>,
    handle_frames: usize,
    drawn_axes: u8,
    shortcut_sequence: Option<u64>,
}

fn take_wire_frame(world: &mut World) -> VertexWireSample {
    let mut wire = world.resource_mut::<VertexWireSample>();
    let vertex = wire.vertex;
    std::mem::replace(&mut *wire, VertexWireSample { vertex, ..default() })
}

/// 帧号 0 为松手前的最后一次预览。只认网格本次提交的移动手柄及其后真实追加的前景几何。
fn vertex_handles(world: &World, wire: &VertexWireSample, frame: usize) -> Result<(Vec3, u8), String> {
    use crate::viewport::{placement_move::transform_axis_color, tool_preview::{AuthorToolFrame, foreground::Foreground}};
    use feathrise_author_tools::{AuthorTool, TransformPreview};
    let tools = world.resource::<AuthorToolFrame>();
    let (index, drawn) = world.resource::<Foreground>().move_sample
        .ok_or_else(|| format!("拖动第 {frame} 帧缺少顶点手柄的前景绘制记录"))?;
    let item = tools.preview.items.get(index);
    let Some(AuthorTool::Transform(TransformPreview::Move {
        spatial: false, axes: 0b111, origin, axis_colors, active_axes, color_active, ..
    })) = item else {
        return Err(format!("顶点 {} 拖动第 {frame} 帧未提交 XYZ 移动轴，工具错误 {:?}", wire.vertex, tools.error));
    };
    let origin = Vec3::from_array(*origin);
    let colors_match = MoveAxis::ALL.into_iter().all(|axis| {
        let active = *active_axes & (1 << axis.index()) != 0;
        let tint = if active { *color_active } else { axis_colors[axis.index()] };
        tint == transform_axis_color(axis, active).to_linear().to_f32_array()
    });
    if !colors_match || tools.error.is_some() || drawn != 0b111
        || wire.endpoint.is_none_or(|point| !point.abs_diff_eq(origin, 0.001))
    {
        return Err(format!("拖动第 {frame} 帧实际绘制轴 {drawn:03b}，顶点 {:?}，手柄 {origin:?}，轴色匹配 {colors_match}",
            wire.endpoint));
    }
    Ok((origin, drawn))
}

pub(super) fn walls(world: &World) -> Option<Value> {
    let paths = &world
        .resource::<EditorAuthoringSession>()
        .draft
        .as_ref()?
        .boundaries
        .as_ref()?
        .paths;
    serde_json::to_value(paths).ok()
}

fn tab(world: &mut World, tab: EditorSidebarTab) -> Option<Entity> {
    world.query::<(Entity, &SceneEditorSidebarTabButton)>().iter(world)
        .find_map(|(entity, button)| (button.0 == tab && ui_visible(world, entity)).then_some(entity))
}

pub(super) fn mode_button(world: &mut World, mode: ViewportMode) -> Option<Entity> {
    world.query::<(Entity, &EditorTooltipTarget)>().iter(world)
        .find_map(|(entity, tip)| (matches!(tip.0, TooltipAction::ViewportMode(value) if value == mode)
            && ui_visible(world, entity)).then_some(entity))
}

fn object_position(world: &World, id: &str) -> Option<Vec3> {
    let draft = world.resource::<EditorAuthoringSession>().draft.as_ref()?;
    let record = draft.placements.placements.iter().find(|record| record.id == id)?;
    crate::authoring::placement_pose::placement_record_world_position(draft, record).ok()
}

// 夹具的对照姿态来自摆放记录，图元实际姿态独立取自本帧 GlobalTransform。
fn grid_shape(world: &World, id: &str) -> Option<(feathrise_scene_content::EditableMeshGeometry, Mat4)> {
    let draft = world.resource::<EditorAuthoringSession>().draft.as_ref()?;
    let record = draft.placements.placements.iter().find(|record| record.id == id)?;
    let geometry = record.asset_target.editable_geometry()?;
    let frame = crate::authoring::placement_pose::placement_record_frame(draft, record).ok()?.as_transform();
    let rotation = crate::authoring::placement_pose::placement_rotation(record);
    let local = Mat4::from_scale_rotation_translation(Vec3::from_array(record.scale), rotation, Vec3::from_array(record.translation));
    Some((geometry, frame.to_matrix() * local))
}

// 夹具立方体的最近角点无遮挡。使用作者记录和当前相机，复现鼠标选点。
fn closest_grid_vertex(world: &World, id: &str) -> Option<Vec3> {
    let (geometry, pose) = grid_shape(world, id)?;
    let editor = world.resource::<SceneEditorState>();
    let view = world.resource::<SceneEditorViewportState>();
    let (_, camera) = crate::viewport::editor_camera_pose(editor.orthographic, view);
    geometry.vertices().iter().map(|point| {
        let local = Vec3::from_array(point.map(|axis| axis as f32 * 0.0005));
        pose.transform_point3(local)
    }).min_by(|a, b| a.distance_squared(camera.translation).total_cmp(&b.distance_squared(camera.translation)))
}

/// 立方体和空气墙沿同一个实际手柄发送鼠标按下、拖动和释放。
fn x_axis_drag(world: &mut World, origin: Vec3) -> Option<(Entity, DVec2, DVec2)> {
    axis_drag(world, origin, MoveAxis::X, 2.0)
}

pub(super) fn axis_drag(
    world: &mut World, origin: Vec3, axis: MoveAxis, distance: f32,
) -> Option<(Entity, DVec2, DVec2)> {
    let canvas = world.query_filtered::<Entity, With<SceneEditorViewport>>().single(world).ok()?;
    let (window, center) = pointer_context(world, canvas).ok()?;
    let node = world.get::<ComputedNode>(canvas)?;
    let camera = scene_move_camera(world.resource::<SceneEditorState>(),
        world.resource::<SceneEditorViewportState>(), node.inverse_scale_factor())?;
    let handle = MoveHandle::Axis(axis);
    let direction = axis.direction();
    let (point, from) = [0.76, 0.88, 0.65].into_iter().find_map(|fraction| {
        let point = origin + direction * camera.handle_length(origin)? * fraction;
        let pixel = camera.project(point)?;
        (camera.pick_mesh_move(origin, pixel, false) == Some(handle)).then_some((point, pixel))
    })?;
    let to = camera.project(point + direction * distance)?;
    let pixel = |p: Vec2| center + (p * node.size()).as_dvec2();
    (from.abs().max_element() < 0.49 && to.abs().max_element() < 0.49)
        .then_some((window, pixel(from), pixel(to)))
}

pub(super) fn drag(world: &mut World, (window, from, to): (Entity, DVec2, DVec2), frame: u8) {
    move_cursor(world, window, if frame < 2 { from } else { to });
    match frame {
        1 => super::mouse(world, window, bevy::input::ButtonState::Pressed),
        3 => super::mouse(world, window, bevy::input::ButtonState::Released),
        _ => {}
    }
}

fn wall_row(world: &mut World, index: usize) -> Option<Entity> {
    world.query::<(Entity, &SceneObjectRow)>().iter(world).find_map(|(entity, row)| {
        row.0.as_ref().filter(|row| matches!(row.key, SceneObjectKey::Boundary { index: slot, .. }
            if slot == index) && ui_visible(world, entity)).map(|_| entity)
    })
}

fn selected_outline(world: &World) -> Option<&SelectionOutline> {
    world.get(world.resource::<SceneEditorViewportState>().camera)
}

fn collision_row(world: &mut World) -> Result<bool, String> {
    let Some(toggle) = named_button(world, "碰撞") else { return Ok(false); };
    let selector = world.query::<(Entity, &Text)>().iter(world).find_map(|(entity, text)| {
        (text.starts_with("碰撞层　") && ui_visible(world, entity))
            .then(|| world.get::<ChildOf>(entity).map(ChildOf::parent)).flatten()
    });
    let Some(selector) = selector else { return Ok(false); };
    let (_, toggle) = pointer_context(world, toggle)?;
    let (_, selector) = pointer_context(world, selector)?;
    if (toggle.y - selector.y).abs() > 1.0 || toggle.x >= selector.x {
        return Err(format!("碰撞开关和层选择器应为左右同一行，实际位置 {toggle:?} 和 {selector:?}"));
    }
    Ok(true)
}

fn grid_window_focus(world: &mut World, window: Entity, focused: bool) -> Result<(), String> {
    world.get_mut::<Window>(window).ok_or("网格编辑验收窗口已关闭")?.focused = focused;
    // 通过正式窗口事件进入网格焦点门，保持与原生后端相同的两路消息。
    crate::standalone::validation_fixture::window_event(world, WindowFocused { window, focused });
    Ok(())
}

fn wall_edge(world: &mut World, edge: usize) -> Result<(usize, Entity, DVec2), String> {
    let surface = wall(world, 1).ok_or("缺少要逐边点选的折墙")?.editable_surface()?;
    // 墙体记录和工作网格独立编号。先由墙体确定要点的顶边，再按两个端点核对实际选区。
    let [start, end] = [[1, 3], [3, 5]][edge].map(|id| surface.world_point(id));
    let mesh = world.resource::<MeshEditState>().validation_mesh().ok_or("折墙尚未进入网格编辑")?;
    let index = mesh.edges().iter().position(|pair| {
        let [a, b] = pair.map(|id| mesh.vertices()[id]);
        (a.abs_diff_eq(start, 1e-5) && b.abs_diff_eq(end, 1e-5))
            || (a.abs_diff_eq(end, 1e-5) && b.abs_diff_eq(start, 1e-5))
    }).ok_or("工作网格缺少折墙的预期顶边")?;
    let point = start.lerp(end, 0.5);
    let (window, cursor) = project(world, point)?;
    Ok((index, window, cursor))
}

fn wall_fields_visible(world: &mut World) -> bool {
    world.query_filtered::<(Entity, &Children), With<crate::authoring::BoundaryThicknessInputSlot>>()
        .iter(world).any(|(_, children)| children.iter().any(|child| ui_visible(world, child)))
}

fn verify_standard_row(world: &World, row: Entity) -> Result<(), String> {
    let config = std::iter::successors(Some(row), |entity| world.get::<ChildOf>(*entity).map(ChildOf::parent))
        .any(|entity| world.get::<SceneConfigEntries>(entity).is_some());
    if config || world.get::<Node>(row).is_none_or(|node| node.height != px(24))
        || !super::row_has_icon(world, row, "icons/editor/tree_object.png")
    {
        return Err("空气墙没有使用主场景标准 24 像素树行".into());
    }
    Ok(())
}

fn cursor(world: &mut World, second_wall: bool, second: bool) -> Result<(Entity, DVec2), String> {
    let (window, center, size) = canvas(world)?;
    let offset = match (second_wall, second) {
        (false, false) => Vec2::new(-0.13, -0.035),
        (false, true) => Vec2::new(-0.055, 0.045),
        (true, false) => Vec2::new(0.04, -0.07),
        (true, true) => Vec2::new(0.16, 0.08),
    };
    Ok((window, center + (offset * size).as_dvec2()))
}

fn wall(world: &World, index: usize) -> Option<&SceneBoundaryPath> {
    world.resource::<EditorAuthoringSession>().draft.as_ref()?.boundaries.as_ref()?.paths.get(index)
}

fn vertex(wall: &SceneBoundaryPath) -> Vec3 {
    let [x, z] = wall.points[0];
    Vec3::new(x, wall.top_y, z)
}

fn wall_origin(wall: &SceneBoundaryPath) -> Vec3 {
    let mid = (Vec2::from_array(wall.points[0]) + Vec2::from_array(*wall.points.last().unwrap())) * 0.5;
    Vec3::new(mid.x, (wall.bottom_y + wall.top_y) * 0.5, mid.y)
}

/// 用绘制轮廓的相机把可见墙顶点转换为窗口像素。
fn verify_wall_drag(world: &World, point_only: bool, revision: u64) -> Result<(), String> {
    let placed = world.resource::<PlacedWall>();
    let session = world.resource::<EditorAuthoringSession>();
    let current = wall(world, 0).ok_or("拖动后未找到空气墙")?;
    let mut expected = placed.path.clone();
    let matches_geometry = if point_only {
        let source = placed.path.editable_surface()?;
        let surface = current.surface.as_ref().ok_or("点移动后没有保存网格")?;
        let edits_match = surface.geometry.vertex_count() == source.geometry.vertex_count()
            && surface.geometry.faces() == source.geometry.faces()
            && source.geometry.vertices().iter().enumerate().all(|(index, _)| {
                let expected = source.world_point(index)
                    + if index == 1 { Vec3::Y * 2.0 } else { Vec3::ZERO };
                surface.world_point(index).abs_diff_eq(expected, 0.25)
            });
        expected.surface.clone_from(&current.surface);
        expected.points.clear();
        edits_match
    } else {
        for point in &mut expected.points { point[0] += 2.0; }
        let matches_points = current.points.len() == expected.points.len()
            && current.points.iter().zip(&expected.points)
                .all(|(p,q)| Vec2::from_array(*p).abs_diff_eq(Vec2::from_array(*q), 0.25));
        expected.points.clone_from(&current.points);
        matches_points
    };
    if session.revision != revision + 1 || session.undo.len() != placed.undo_len + 1
        || !matches_geometry || current != &expected
        || !matches!(session.undo.last(), Some(EditorCommand::BoundaryPathChanged {
            before: Some(before), after: Some(after), ..
        }) if before == &placed.path && after == current)
    {
        return Err(format!(
            "公共移动没有按预期修改空气墙，编辑点 {point_only}，轮廓 {:?} → {:?}，修订 {}，状态 {}",
            placed.path.points, current.points, session.revision, world.resource::<SceneEditorState>().status
        ));
    }
    Ok(())
}

pub(super) fn captured(world: &mut World) -> Result<bool, String> {
    let Some(result) = world
        .get_resource_mut::<StartupScreenshot>()
        .and_then(|mut c| check_ready(&mut c.0))
    else {
        return Ok(false);
    };
    result?;
    world.remove_resource::<StartupScreenshot>();
    Ok(true)
}

pub(super) fn advance(
    world: &mut World,
    step: &mut Step,
    cube: &str,
    revision: &mut u64,
) -> Result<Option<Value>, String> {
    // Last 紧接本帧 PostUpdate 绘制。不能为了验收等待一帧，再发首次保存快捷键。
    if matches!(*step, Step::GridSaveKey(..) | Step::GridReleased) {
        let wire = take_wire_frame(world);
        let endpoint = wire.endpoint;
        let edit = world.resource::<MeshEditState>();
        let confirming = edit.confirming();
        let ready = edit.input_ready();
        let preview = world.resource::<GridPreview>();
        if endpoint.is_none_or(|point| !point.abs_diff_eq(preview.wire_target, 0.001)) {
            return Err(format!("松手第 {} 帧顶点 {} 线框缺失或闪回，落点 {:?}，本帧 {:?}，确认中 {confirming}，编辑 {}，就绪 {ready}，{}，{}",
                preview.wire_frames + 1, preview.vertex, preview.wire_target, endpoint, edit.active(),
                edit.validation_motion_status(), world.resource::<SceneEditorState>().status));
        }
        let (origin, drawn) = vertex_handles(world, &wire, preview.wire_frames + 1)?;
        world.resource_scope(|world, mut preview: Mut<GridPreview>| preview.body.observe(world, cube, wire.work_mesh && ready))?;
        let mut preview = world.resource_mut::<GridPreview>();
        preview.drawn_axes &= drawn;
        if wire.work_mesh && ready { preview.handle_handoff = Some(origin); }
        preview.handle_frames += 1;
        preview.wire_frames += 1;
        preview.wire_confirming += usize::from(confirming);
        preview.wire_lines += wire.lines;
    }
    *step = match *step {
        Step::SelectObject(frame) => {
            let Some(row) = super::scene_row(world, cube, false) else { return Ok(None); };
            let Some(name) = super::row_name(world, row) else { return Ok(None); };
            click_control(world, name, frame)?.map_or(Step::ObjectOutline(0), Step::SelectObject)
        }
        Step::ObjectOutline(frame) => {
            if selected_outline(world).is_none() { return Ok(None); }
            if subdivision::enabled() && !subdivision::buttons_ready(world, cube) { return Ok(None); }
            if super::cube_mesh_only() { Step::EnterGrid }
            else if frame < 8 { Step::ObjectOutline(frame + 1) } else {
                request_screenshot(world, "mesh-object-outline.png")?;
                Step::ObjectCaptured
            }
        }
        Step::ObjectCaptured if captured(world)? => {
            // 工具栏按实际窗口焦点接收输入，菜单点击也要等可见控件真实悬停、按下。
            fixture_focus(world);
            if named_button(world, "选中颜色").is_some() { Step::OpenPalette(None) }
            else { Step::ExpandToolbar(0) }
        }
        Step::ExpandToolbar(frame) => {
            let button = world.query::<(Entity, &Name)>().iter(world).find_map(|(entity, name)| {
                (name.as_str() == "工具栏换行" && ui_visible(world, entity)).then_some(entity)
            });
            let Some(button) = button else { return Ok(None); };
            click_control(world, button, frame)?.map_or(Step::OpenPalette(None), Step::ExpandToolbar)
        }
        Step::OpenPalette(mut pending) => {
            let (window, ..) = canvas(world)?;
            let button = named_button(world, "选中颜色");
            if click(world, &mut pending, window, button) { Step::HoverPalette }
            else { Step::OpenPalette(pending) }
        }
        Step::HoverPalette => {
            let Some(button) = named_button(world, "青色") else { return Ok(None); };
            if world.get::<UiInteraction>(button) != Some(&UiInteraction::Hovered) {
                let (window, position) = pointer_context(world, button)?;
                move_cursor(world, window, position);
                return Ok(None);
            }
            Step::LeavePalette(0)
        }
        Step::LeavePalette(frame) => {
            let button = named_button(world, "青色").ok_or("鼠标移出后选择颜色菜单意外关闭")?;
            // 窗口后端可能在同帧重报上一位置。持续向菜单外发送移动，等按钮确实退出悬停。
            let (window, center, size) = canvas(world)?;
            move_cursor(world, window, center + (size * Vec2::new(0.3, 0.28)).as_dvec2());
            if world.get::<UiInteraction>(button) != Some(&UiInteraction::None) { return Ok(None); }
            if frame < 6 { Step::LeavePalette(frame + 1) } else {
                // 鼠标留在菜单外，截取导致整块工作台被遮挡的实际渲染帧。
                request_screenshot(world, "selection-color-pointer-outside.png")?;
                Step::PaletteCaptured
            }
        }
        Step::PaletteCaptured if captured(world)? => Step::ChooseColor(None),
        Step::ChooseColor(mut pending) => {
            let (window, ..) = canvas(world)?;
            let button = named_button(world, "青色");
            if click(world, &mut pending, window, button) { Step::ColorOutline(0) }
            else { Step::ChooseColor(pending) }
        }
        Step::ColorOutline(frame) if frame < 8 => Step::ColorOutline(frame + 1),
        Step::ColorOutline(_) => {
            let settings = world.resource::<EditorSettings>();
            if settings.editor_selection_color != EditorSelectionColor::Cyan {
                return Err("顶栏选择青色后没有更新编辑器偏好".into());
            }
            let sources = &world.resource::<crate::viewport::SelectedPlacementViewportState>().outline_sources;
            let color = crate::viewport::selection_outline::selection_color(Some(settings));
            if sources.is_empty() || selected_outline(world) != Some(&SelectionOutline::new(sources.clone()).with_color(color)) {
                return Err("普通网格的视口描边没有使用工具栏选择的颜色".into());
            }
            request_screenshot(world, "mesh-object-outline-cyan.png")?;
            Step::ColorCaptured
        }
        Step::ColorCaptured if captured(world)? => Step::CollisionRow(0),
        Step::CollisionRow(frame) => {
            if !collision_row(world)? { return Ok(None); }
            if frame < 6 { Step::CollisionRow(frame + 1) } else {
                request_screenshot(world, "mesh-collision-row.png")?;
                Step::CollisionCaptured
            }
        }
        Step::CollisionCaptured if captured(world)? => Step::MoveObject(0),
        Step::MoveObject(frame) => {
            let Some(button) = mode_button(world, ViewportMode::Move) else { return Ok(None); };
            click_control(world, button, frame)?.map_or(Step::DragObject(0), Step::MoveObject)
        }
        Step::DragObject(0) => {
            let Some(before) = object_position(world, cube) else { return Ok(None); };
            let Some(pointer) = x_axis_drag(world, before) else { return Ok(None); };
            let undo_len = world.resource::<EditorAuthoringSession>().undo.len();
            world.insert_resource(ObjectMove { before, undo_len, pointer });
            drag(world, pointer, 0);
            Step::DragObject(1)
        }
        Step::DragObject(frame) if frame <= 3 => {
            let pointer = world.resource::<ObjectMove>().pointer;
            drag(world, pointer, frame);
            Step::DragObject(frame + 1)
        }
        Step::DragObject(_) => {
            let before = world.resource::<ObjectMove>();
            let expected = before.before + Vec3::X * 2.0;
            let session = world.resource::<EditorAuthoringSession>();
            if session.undo.len() != before.undo_len + 1
                || object_position(world, cube).is_none_or(|pos| !pos.abs_diff_eq(expected, 0.25))
            {
                return Err(format!("普通立方体未沿公共 X 轴移动两米并记录一次撤销，现场位置 {:?}，目标 {expected:?}，状态 {}",
                    object_position(world, cube), world.resource::<SceneEditorState>().status));
            }
            Step::UndoObject(0)
        }
        Step::UndoObject(frame) => {
            let Some(button) = crate::standalone::scene_format_validation::action_button(world, EditorAction::Undo)
                else { return Ok(None); };
            click_control(world, button, frame)?.map_or(Step::EndObject(0), Step::UndoObject)
        }
        Step::EndObject(frame) => {
            let before = world.resource::<ObjectMove>();
            let session = world.resource::<EditorAuthoringSession>();
            if session.undo.len() != before.undo_len || object_position(world, cube) != Some(before.before) {
                return Err("普通立方体使用顶栏撤销后未恢复原位置".into());
            }
            *revision = session.revision;
            let Some(button) = mode_button(world, ViewportMode::Select) else { return Ok(None); };
            click_control(world, button, frame)?.map_or(Step::EnterGrid, Step::EndObject)
        }
        Step::EnterGrid => {
            let (window, position, _) = canvas(world)?;
            move_cursor(world, window, position);
            super::key(world, KeyCode::Tab, Key::Tab, None)?;
            if subdivision::enabled() { Step::Subdivision(subdivision::Step::Ready(0)) } else { Step::GridPoint(0) }
        }
        Step::Subdivision(mut current) => {
            let proof = subdivision::advance(world, &mut current, cube, revision)?;
            *step = Step::Subdivision(current);
            return Ok(proof);
        }
        Step::GridPoint(frame) => {
            let edit = world.resource::<MeshEditState>();
            if !edit.input_ready() { return Ok(None); }
            if edit.mesh_counts() != Some([8, 12, 6]) || edit.native_mesh_parts().is_none() {
                return Err("内置立方体没有按八点、十二边、六个四边面进入浮点网格".into());
            }
            if frame == 0 && (edit.selected_count() != 0 || edit.kind != crate::authoring::mesh_edit::MeshElementKind::Vertex) {
                return Err("首次进入普通网格编辑应处在空选的点模式".into());
            }
            let vertex = closest_grid_vertex(world, cube).ok_or("无法定位验收立方体顶点")?;
            let (window, position) = project(world, vertex)?;
            let mut action = Some((position, frame));
            pointer_click(world, &mut action, window, position, MouseButton::Left);
            let next = if super::cube_mesh_only() { Step::GridMove(0) } else { Step::GridFocus(0) };
            action.map_or(next, |(_, f)| Step::GridPoint(f))
        }
        Step::GridFocus(frame) => {
            let edit = world.resource::<MeshEditState>();
            if !edit.active() || edit.kind != MeshElementKind::Vertex || edit.selected_count() != 1
                || edit.moving() || world.resource::<EditorAuthoringSession>().revision != *revision
            {
                return Err(format!("失焦期间点模式、已选顶点或场景修订发生变化，第 {frame} 帧"));
            }
            let (window, _, _) = canvas(world)?;
            if frame == 0 {
                grid_window_focus(world, window, false)?;
                // 覆盖切窗时仍有 Tab 事件进入队列的情形。
                super::key(world, KeyCode::Tab, Key::Tab, None)?;
            } else if frame == 3 {
                grid_window_focus(world, window, true)?;
            }
            if frame < 10 { Step::GridFocus(frame + 1) } else {
                request_screenshot(world, "mesh-vertex-markers.png")?;
                Step::GridMarkersCaptured
            }
        }
        Step::GridMarkersCaptured if captured(world)? => Step::GridTool(0),
        Step::GridTool(frame) => {
            if world.resource::<MeshEditState>().selected_count() != 1 {
                return Err("普通网格的真实顶点点击应只选中一个点".into());
            }
            if mode_button(world, ViewportMode::Scale).is_some() {
                return Err("普通网格点模式仍显示缩放按钮".into());
            }
            let Some(button) = mode_button(world, ViewportMode::Transform) else { return Ok(None); };
            click_control(world, button, frame)?.map_or(Step::CheckGrid(0), Step::GridTool)
        }
        Step::CheckGrid(frame) => {
            let edit = world.resource::<MeshEditState>();
            if edit.tool != ViewportMode::Transform { return Err("点击工具栏后未进入公共变换模式".into()); }
            if edit.moving() || world.resource::<EditorAuthoringSession>().revision != *revision {
                return Err("点模式缩放快捷键修改了几何或进入预览".into());
            }
            if frame == 0 {
                let (window, position, _) = canvas(world)?;
                move_cursor(world, window, position);
                super::key(world, KeyCode::KeyS, Key::Character("s".into()), None)?;
            }
            if frame < 6 {
                Step::CheckGrid(frame + 1)
            } else {
                request_screenshot(world, "mesh-vertex-transform.png")?;
                Step::GridCapture
            }
        }
        Step::GridCapture if captured(world)? => {
            super::key(world, KeyCode::Tab, Key::Tab, None)?;
            Step::Module(0)
        }
        Step::GridMove(frame) => {
            if world.resource::<MeshEditState>().selected_count() != 1 { return Err("未选中最近的立方体角点".into()); }
            let Some(button) = mode_button(world, ViewportMode::Move) else { return Ok(None); };
            click_control(world, button, frame)?.map_or(Step::GridDrag(0), Step::GridMove)
        }
        Step::GridDrag(frame) => {
            // 只取本帧实际绘制的端点。窗口尚未采到落点时不要把上一帧的线框当作最终预览。
            let wire = (frame == 4).then(|| take_wire_frame(world));
            // 把最近的角点拖向中心，再越过相邻顶点。保留松手前的真实预览供重开核对。
            let origin = closest_grid_vertex(world, cube).ok_or("缺少拖动前的角点")?;
            let toward_center = object_position(world, cube).ok_or("缺少立方体中心")?.x - origin.x;
            let point = |world: &mut World, factor| axis_drag(world, origin, MoveAxis::X, toward_center * factor)
                .ok_or("无法投影顶点的移动手柄");
            let pointer = point(world, if frame < 3 { 0.75 } else { 2.5 })?;
            // 窗口可能合并相邻的移动事件。只重送未被画布采到的位置，不能重复按下或提前松手。
            let expected = match frame {
                1 => Some(pointer.1),
                3 => Some(point(world, 0.75)?.2),
                4 => Some(pointer.2),
                _ => None,
            };
            if let Some(position) = expected
                && !crate::standalone::validation_fixture::canvas_sampled_cursor::<SceneEditorViewport>(world, pointer.0, position)
            {
                move_cursor(world, pointer.0, position);
                return Ok(None);
            }
            if frame >= 3 {
                let edit = world.resource::<MeshEditState>();
                let before = edit.local_positions().ok_or("未读取创建时的浮点图元")?;
                let candidate = edit.native_surface_candidate()
                    .or_else(|| edit.native_scene_surface_candidate().map(|surface| surface.input));
                let Some(parts) = candidate.as_ref().and_then(|input| input.drag_positions()) else { return Ok(None); };
                let positions: Vec<_> = parts.iter().flat_map(|part| part.positions.iter().map(|p| p.to_array())).collect();
                // 同一控制点可以有多个法线和 UV 角。所有拆角必须一起越过正对的顶点。
                let changes: Vec<_> = before.iter().zip(&positions).filter(|(a,b)| a != b).collect();
                if changes.is_empty() || before.len() != positions.len() || changes.iter().any(|(a,b)|
                    a != &changes[0].0 || b != &changes[0].1 || (a[0] * b[0] < -a[0].powi(2)) != (frame == 4)) {
                    return Err(format!("角点穿透预览异常，阶段 {frame}，{changes:?}，{}", edit.validation_motion_status()));
                }
                let vertex = (0..8).find(|&i| edit.selected_only(MeshElementKind::Vertex, i))
                    .ok_or("松手前未保留唯一选点")?;
                if let Some(wire) = wire {
                    // 以真实交给 Gizmos 的落点为后续所有帧的对照，避免重复读取待测的提交状态。
                    let Some(wire_target) = wire.endpoint else { return Ok(None); };
                    if vertex != wire.vertex || (wire_target.x - origin.x) * toward_center <= 2.0 * toward_center.powi(2) {
                        return Err(format!("松手前顶点 {vertex} 的线框尚未穿过对端，{origin:?} → {wire_target:?}"));
                    }
                    let (handle_before, drawn_axes) = vertex_handles(world, &wire, 0)?;
                    let changed = before.iter().zip(&positions).position(|(a, b)| a != b).ok_or("缺少移动的面角")?;
                    let body = grid_body::GridBody::begin(world, cube, &positions, changed)?;
                    let session = world.resource::<EditorAuthoringSession>();
                    world.insert_resource(GridPreview {
                        before, positions, undo_len: session.undo.len(), vertex, body,
                        wire_target, wire_frames: 0, wire_confirming: 0, wire_lines: 0,
                        handle_before, handle_handoff: None, handle_frames: 1, drawn_axes,
                        shortcut_sequence: super::mesh_drag_save().then_some(session.successful_save_sequence),
                    });
                } else {
                    world.insert_resource(VertexWireSample { vertex, ..default() });
                }
            }
            drag(world, pointer, if frame < 3 { frame } else { frame - 1 });
            if frame < 4 { Step::GridDrag(frame + 1) }
            else if super::mesh_drag_save() { Step::GridSaveKey(pointer.0, ButtonState::Pressed) }
            else { Step::GridReleased }
        }
        Step::GridSaveKey(window, state) => {
            // 在松手被处理后的首帧按键，不能等入栈后再按，也不能让 Ctrl 改变松手时的吸附。
            if state == ButtonState::Pressed {
                let session = world.resource::<EditorAuthoringSession>();
                if !world.resource::<MeshEditState>().confirming() || session.revision != *revision
                    || session.saving || world.resource::<SceneEditorState>().save_requested
                {
                    return Err("Ctrl+S 未落在首次松手与网格入栈之间，或场景已有保存请求".into());
                }
            }
            super::native_mesh::chord(world, window, KeyCode::KeyS, "s", state);
            if state == ButtonState::Pressed { Step::GridSaveKey(window, ButtonState::Released) }
            else { Step::GridReleased }
        }
        Step::GridReleased => {
            let session = world.resource::<EditorAuthoringSession>();
            let preview = world.resource::<GridPreview>();
            let edit = world.resource::<MeshEditState>();
            // 保存成功会清空历史，快捷键专项由公共保存回执、落盘与重开核对这次唯一修订。
            let shortcut = preview.shortcut_sequence.is_some();
            // 快捷键已在确认首帧发送。两项都继续采样到工作网格真正接手，不能只验证临时线框。
            if edit.confirming() || edit.active() && !edit.input_ready() { return Ok(None); }
            if preview.handle_handoff.is_none() { return Err("工作网格接手时没有提交顶点手柄".into()); }
            if session.revision != *revision + 1 || !shortcut && (session.undo.len() != preview.undo_len + 1
                || !matches!(session.undo.last(), Some(EditorCommand::SourceGlbsChanged { before, after, .. })
                    if after.surface_change_since(before).is_some_and(|d| d.before.id == cube
                        && d.before.asset_target.is_builtin_mesh() && !d.after.asset_target.is_builtin_mesh())))
                || edit.local_positions().as_ref() != Some(&preview.positions)
                || !edit.selected_only(MeshElementKind::Vertex, preview.vertex)
            {
                return Err(format!("松手未一次提交穿过对端后的顶点位置，{}", world.resource::<SceneEditorState>().status));
            }
            if !preview.body.settled() { return Ok(None); }
            *revision = session.revision;
            world.remove_resource::<VertexWireSample>();
            request_screenshot(world, "mesh-vertex-released.png")?;
            if shortcut { Step::GridDoneCapture } else { Step::GridReleasedCapture }
        }
        Step::GridReleasedCapture if captured(world)? => Step::GridHistory(EditorAction::Undo),
        Step::GridHistory(action) => {
            let Some(button) = crate::standalone::scene_format_validation::action_button(world, action)
                else { return Ok(None); };
            // 重做后栈会立即变空，释放后的收尾帧仍应使用按下时的控件。
            Step::GridHistoryClick(action, button, 0)
        }
        Step::GridHistoryClick(action, button, frame) => click_control(world, button, frame)?
            .map_or(Step::GridHistoryApplied(action), |next| Step::GridHistoryClick(action, button, next)),
        Step::GridHistoryApplied(action) => {
            // 不退出点模式，核对顶栏命令实际采用的记录、工作网格和同一选点。
            let session = world.resource::<EditorAuthoringSession>();
            let edit = world.resource::<MeshEditState>();
            if session.revision == *revision || edit.active() && !edit.input_ready() { return Ok(None); }
            let preview = world.resource::<GridPreview>();
            let undo = action == EditorAction::Undo;
            let stack = if undo { &session.redo } else { &session.undo };
            let Some(EditorCommand::SourceGlbsChanged { before, after, .. }) = stack.last()
                else { return Err(format!("{action:?} 后缺少顶点移动历史")); };
            let change = after.surface_change_since(before).ok_or("缺少首笔网格转换")?;
            let expected = if undo { &change.before } else { &change.after };
            if session.revision != *revision + 1 || session.undo.len() != preview.undo_len + usize::from(!undo)
                || expected.id != cube || expected.asset_target.is_builtin_mesh() != undo
                || session.draft.as_ref().and_then(|draft| draft.placements.placements.get(change.index)) != Some(expected)
                || edit.local_positions().as_ref() != Some(if undo { &preview.before } else { &preview.positions })
                || edit.mesh_counts() != Some([8,12,6]) || !edit.selected_only(MeshElementKind::Vertex, preview.vertex)
            {
                return Err(format!("{action:?} 后未保留同一网格和选点，{}", world.resource::<SceneEditorState>().status));
            }
            *revision = session.revision;
            if undo { Step::GridHistory(EditorAction::Redo) } else {
                request_screenshot(world, "mesh-vertex-redone.png")?;
                Step::GridDoneCapture
            }
        }
        Step::GridDoneCapture if captured(world)? => {
            if !super::mesh_drag_save() { super::key(world, KeyCode::Tab, Key::Tab, None)?; }
            let preview = world.resource::<GridPreview>();
            return Ok(Some(serde_json::json!({"vertex_preview": preview.positions, "history_vertex": preview.vertex,
                "body_frames": preview.body.frames,
                "wire_target": preview.wire_target.to_array(), "wire_frames": preview.wire_frames,
                "wire_confirming": preview.wire_confirming, "wire_lines": preview.wire_lines,
                "handle_before": preview.handle_before.to_array(), "handle_frames": preview.handle_frames,
                "drawn_axes": preview.drawn_axes,
                "handle_handoff": preview.handle_handoff.map(|origin| origin.to_array()),
                "shortcut_sequence": preview.shortcut_sequence})));
        }
        Step::Module(frame) => {
            let Some(button) = tab(world, EditorSidebarTab::Left(EditorLeftSidebarTab::Gameplay)) else {
                return Ok(None);
            };
            click_control(world, button, frame)?.map_or(Step::Tool(0), Step::Module)
        }
        Step::Tool(frame) => {
            let Some(button) = named_button(world, "空气墙") else {
                return Ok(None);
            };
            click_control(world, button, frame)?.map_or(Step::Create(0), Step::Tool)
        }
        // 真实点击放开后，新建按钮让位给放置流程。
        Step::Create(3) => Step::First(false, 0),
        Step::Create(frame) => {
            let Some(button) = named_button(world, "新建空气墙") else { return Ok(None); };
            click_control(world, button, frame)?.map_or(Step::First(false, 0), Step::Create)
        }
        Step::First(second_wall, frame) => {
            if world.resource::<BoundaryEditState>().sketch.is_none() { return Ok(None); }
            let (window, position) = cursor(world, second_wall, false)?;
            let mut action = Some((position, frame));
            pointer_click(world, &mut action, window, position, MouseButton::Left);
            action.map_or(Step::Hover(second_wall, 0), |(_, f)| Step::First(second_wall, f))
        }
        Step::Hover(second_wall, frame) => {
            let (window, position) = cursor(world, second_wall, true)?;
            move_cursor(world, window, position);
            let session = world.resource::<EditorAuthoringSession>();
            if session.revision != *revision {
                return Err("待放置墙提前写入场景".into());
            }
            let Some(sketch) = world.resource::<BoundaryEditState>().sketch.as_ref() else {
                return Ok(None);
            };
            let label = format!("{}（待放置）", sketch.path.label);
            let Some(hit) = world.resource::<SceneCursorHit>().cursor_world else {
                return Ok(None);
            };
            let Some((start, end)) = sketch.preview_segment(hit) else { return Ok(None); };
            let center = (Vec2::from_array(start) + Vec2::from_array(end)) * 0.5;
            let expected = Vec3::new(center.x, (sketch.path.bottom_y + sketch.path.top_y) * 0.5, center.y);
            // 空白场景也应在落笔前出现跟手墙面，等离屏视口呈现这次悬停再截屏。
            if !world
                .query_filtered::<(&Name, &Transform, &Visibility), With<Mesh3d>>()
                .iter(world)
                .any(|(name, pose, visible)| {
                    name.as_str() == "编辑器空气墙面"
                        && *visible != Visibility::Hidden
                        && pose.translation.abs_diff_eq(expected, 0.03)
                })
            {
                return Ok(None);
            }
            if !world
                .query::<(Entity, &Text)>()
                .iter(world)
                .any(|(e, t)| t.as_str() == label && ui_visible(world, e))
            {
                return Ok(None);
            }
            if frame < 6 {
                Step::Hover(second_wall, frame + 1)
            } else if second_wall {
                Step::Drop(true, 0)
            } else {
                request_screenshot(world, "air-wall-placement.png")?;
                Step::Preview
            }
        }
        Step::Preview if captured(world)? => Step::Drop(false, 0),
        Step::Drop(second_wall, frame) => {
            let (window, position) = cursor(world, second_wall, true)?;
            let mut action = Some((position, frame));
            pointer_click(world, &mut action, window, position, MouseButton::Left);
            action.map_or(
                if second_wall { Step::Bend(0) } else { Step::Finish(false, 0) },
                |(_, f)| Step::Drop(second_wall, f),
            )
        }
        Step::Bend(frame) => {
            let (window, end) = cursor(world, true, true)?;
            let (_, start) = cursor(world, true, false)?;
            let direction = end - start;
            let position = (start + end) * 0.5 + DVec2::new(-direction.y, direction.x) * 0.28;
            let mut action = Some((position, frame));
            pointer_click(world, &mut action, window, position, MouseButton::Left);
            action.map_or(Step::Finish(true, 0), |(_, f)| Step::Bend(f))
        }
        Step::Finish(second_wall, 3) => Step::Placed(second_wall),
        Step::Finish(second_wall, frame) => {
            if world.resource::<EditorAuthoringSession>().revision != *revision {
                return Err("确认完成前，地面点击提前修改了场景".into());
            }
            let count = world.resource::<BoundaryEditState>().sketch.as_ref().map(|sketch| sketch.path.points.len());
            if count != Some(if second_wall { 3 } else { 2 }) { return Ok(None); }
            let Some(button) = named_button(world, "完成空气墙") else { return Ok(None); };
            click_control(world, button, frame)?
                .map_or(Step::Placed(second_wall), |f| Step::Finish(second_wall, f))
        }
        Step::Placed(second_wall) => {
            if world.resource::<BoundaryEditState>().sketch.is_some() {
                return Ok(None);
            }
            let session = world.resource::<EditorAuthoringSession>();
            let paths = &session
                .draft
                .as_ref()
                .ok_or("缺少空气墙场景")?
                .boundaries
                .as_ref()
                .ok_or("放置后没有墙文件")?
                .paths;
            let p = paths.last().ok_or("放置后未产生墙")?;
            if session.revision != *revision + 1
                || paths.len() != 1 + usize::from(second_wall)
                || p.closed
                || p.points.len() != if second_wall { 3 } else { 2 }
                || p.role != SceneBoundaryRole::Internal
                || !p.visible
                || !p.enabled
            {
                return Err("完成后没有保留实际点击的墙体点数".into());
            }
            let placed = PlacedWall { path: p.clone(), undo_len: session.undo.len() };
            let next_revision = session.revision;
            let Some(row) = wall_row(world, usize::from(second_wall)) else { return Ok(None); };
            verify_standard_row(world, row)?;
            if !wall_fields_visible(world) { return Ok(None); }
            if visible_text(world, "新建空气墙") || visible_text(world, "完成空气墙")
                || visible_text(world, "重画轮廓")
            {
                return Err("属性页仍然重复展示空气墙的交互命令".into());
            }
            if world.resource::<ViewportModeState>().mode != ViewportMode::Select {
                return Err("放置后没有回到选择箭头".into());
            }
            *revision = next_revision;
            world.insert_resource(placed);
            if second_wall {
                Step::Focus(0, 0)
            } else {
                Step::Arrow(0)
            }
        }
        Step::Arrow(frame) if frame < 4 => {
            let point = vertex(wall(world, 0).ok_or("缺少选择模式中的墙")?);
            let (window, from) = project(world, point)?;
            let (_, to) = project(world, point + Vec3::Z * 3.)?;
            drag(world, (window, from, to), frame);
            Step::Arrow(frame + 1)
        }
        Step::Arrow(_) => {
            let session = world.resource::<EditorAuthoringSession>();
            let placed = world.resource::<PlacedWall>();
            if session.revision != *revision || session.undo.len() != placed.undo_len
                || wall(world, 0) != Some(&placed.path)
            {
                return Err("选择箭头拖拽改变了墙体".into());
            }
            Step::Tools(0)
        }
        Step::Tools(frame) => {
            let Some(button) = tab(world, EditorSidebarTab::Right(EditorRightSidebarTab::Tools)) else {
                return Ok(None);
            };
            click_control(world, button, frame)?.map_or(Step::OtherTool(0), Step::Tools)
        }
        Step::OtherTool(frame) => {
            if frame == 0 {
                if !visible_text(world, "新建空气墙") { return Ok(None); }
                if wall_fields_visible(world) || visible_text(world, "应用名称") || visible_text(world, "重画轮廓") {
                    return Err("交互页仍重复放置属性或轮廓编辑命令".into());
                }
            }
            let Some(button) = named_button(world, "传送点") else { return Ok(None); };
            click_control(world, button, frame)?.map_or(Step::SelectWall(0), Step::OtherTool)
        }
        Step::SelectWall(frame) => {
            let Some(row) = wall_row(world, 0) else { return Ok(None); };
            click_control(world, row, frame)?.map_or(Step::MoveWall(0), Step::SelectWall)
        }
        Step::MoveWall(frame) => {
            if !wall_fields_visible(world) { return Ok(None); }
            let Some(button) = mode_button(world, ViewportMode::Move) else { return Ok(None); };
            click_control(world, button, frame)?.map_or(Step::WallHandle(0), Step::MoveWall)
        }
        Step::WallHandle(frame) => {
            if world.resource::<ViewportModeState>().mode != ViewportMode::Move {
                return Err("选墙后无法使用普通对象移动模式".into());
            }
            let origin = wall_origin(wall(world, 0).ok_or("缺少待移动的墙")?);
            let Some(pointer) = x_axis_drag(world, origin) else { return Ok(None); };
            move_cursor(world, pointer.0, pointer.1);
            if frame < 6 {
                Step::WallHandle(frame + 1)
            } else {
                world.insert_resource(WallPointer(pointer));
                request_screenshot(world, "air-wall-move.png")?;
                Step::WallHandleCapture
            }
        }
        Step::WallHandleCapture if captured(world)? => Step::DragWall(false, 0),
        Step::DragWall(point, frame) if frame <= 3 => {
            let pointer = world.resource::<WallPointer>().0;
            drag(world, pointer, frame);
            Step::DragWall(point, frame + 1)
        }
        Step::DragWall(point, _) => {
            verify_wall_drag(world, point, *revision)?;
            *revision = world.resource::<EditorAuthoringSession>().revision;
            if point { Step::ExitTab } else { Step::UndoWall(0) }
        }
        Step::UndoWall(frame) => {
            let Some(button) = crate::standalone::scene_format_validation::action_button(world, EditorAction::Undo)
                else { return Ok(None); };
            click_control(world, button, frame)?.map_or(Step::StartTab, Step::UndoWall)
        }
        Step::StartTab => {
            let placed = world.resource::<PlacedWall>();
            let session = world.resource::<EditorAuthoringSession>();
            if wall(world, 0) != Some(&placed.path) || session.undo.len() != placed.undo_len {
                return Err("顶栏撤销后整墙没有恢复原位".into());
            }
            *revision = session.revision;
            let point = vertex(&placed.path);
            let (window, position) = project(world, point)?;
            move_cursor(world, window, position);
            super::key(world, KeyCode::Tab, bevy::input::keyboard::Key::Tab, None)?;
            Step::SelectPoint(0)
        }
        Step::SelectPoint(frame) => {
            let state = world.resource::<MeshEditState>();
            if !state.editing_wall() { return Ok(None); }
            if frame == 0 && (state.selected_count() != 0 || mode_button(world, ViewportMode::Scale).is_some()) {
                return Err("空气墙应与普通网格一样进入空选的点模式并隐藏缩放工具".into());
            }
            let point = vertex(wall(world, 0).ok_or("缺少 Tab 编辑对象")?);
            let (window, position) = project(world, point)?;
            let mut action = Some((position, frame));
            pointer_click(world, &mut action, window, position, MouseButton::Left);
            action.map_or(Step::PointTool(0), |(_, f)| Step::SelectPoint(f))
        }
        Step::PointTool(frame) => {
            if world.resource::<MeshEditState>().selected_count() != 1 {
                return Err(format!("Tab 顶点选择没有选中墙端点，状态 {}", world.resource::<SceneEditorState>().status));
            }
            let Some(button) = mode_button(world, ViewportMode::Move) else { return Ok(None); };
            click_control(world, button, frame)?.map_or(Step::PointHandle(0), Step::PointTool)
        }
        Step::PointHandle(frame) => {
            let point = vertex(wall(world, 0).ok_or("缺少正在编辑的墙")?);
            let Some(pointer) = axis_drag(world, point, MoveAxis::Y, 2.0) else { return Ok(None); };
            move_cursor(world, pointer.0, pointer.1);
            if frame < 6 {
                Step::PointHandle(frame + 1)
            } else {
                world.insert_resource(WallPointer(pointer));
                request_screenshot(world, "air-wall-edit.png")?;
                Step::PointHandleCapture
            }
        }
        Step::PointHandleCapture if captured(world)? => Step::DragWall(true, 0),
        Step::ExitTab => {
            super::key(world, KeyCode::Tab, bevy::input::keyboard::Key::Tab, None)?;
            Step::TreeMenu(false, 0)
        }
        Step::TreeMenu(pending, frame) => {
            if world.resource::<MeshEditState>().active() { return Ok(None); }
            let Some(row) = super::main_scene_row(world) else { return Ok(None); };
            super::right_click_tree(world, Some(row), row, frame)?
                .map_or(Step::OpenNew(pending, 0), |frame| Step::TreeMenu(pending, frame))
        }
        Step::OpenNew(pending, frame) => {
            let Some(button) = visible_action_for_validation(world, SceneMenuAction::NewGlbContent)
                else { return Ok(None); };
            click_control(world, button, frame)?.map_or(Step::NewWall(pending, 0), |frame| Step::OpenNew(pending, frame))
        }
        Step::NewWall(false, 3) => Step::First(true, 0),
        Step::NewWall(true, 3) => Step::DeleteMenu(true, 0),
        Step::NewWall(pending, frame) => {
            let Some(button) = visible_action_for_validation(world, SceneMenuAction::NewBoundary)
                else { return Ok(None); };
            click_control(world, button, frame)?.map_or(Step::NewWall(pending, 3), |frame| Step::NewWall(pending, frame))
        }
        Step::Focus(press, frame) => {
            let Some(row) = wall_row(world, 1) else { return Ok(None); };
            match click_control(world, row, frame)? {
                Some(next) => Step::Focus(press, next),
                None if press == 0 => Step::Focus(1, 0),
                None => Step::Focused(0),
            }
        }
        Step::Focused(frame) => {
            let p = &world
                .resource::<EditorAuthoringSession>()
                .draft
                .as_ref()
                .unwrap()
                .boundaries
                .as_ref()
                .unwrap()
                .paths[1];
            let (min, max) = p.points.iter().copied().map(Vec2::from_array)
                .fold((Vec2::splat(f32::INFINITY), Vec2::splat(f32::NEG_INFINITY)),
                    |(min, max), point| (min.min(point), max.max(point)));
            let center = (min + max) * 0.5;
            let expected = Vec3::new(center.x, (p.bottom_y + p.top_y) * 0.5, center.y);
            if !world
                .resource::<SceneEditorViewportState>()
                .center
                .abs_diff_eq(expected, 0.001)
            {
                return Ok(None);
            }
            if selected_outline(world).is_none() { return Ok(None); }
            if frame < 8 {
                Step::Focused(frame + 1)
            } else {
                request_screenshot(world, "air-wall-placed.png")?;
                Step::Capture
            }
        }
        Step::Capture if captured(world)? => {
            if !visible_text(world, "网格编辑 Tab") {
                return Err("空气墙没有显示公共网格编辑入口".into());
            }
            let point = vertex(wall(world, 1).ok_or("缺少待全选的折线墙")?);
            let (window, position) = project(world, point)?;
            move_cursor(world, window, position);
            super::key(world, KeyCode::Tab, Key::Tab, None)?;
            Step::AllPoints(0)
        }
        Step::AllPoints(0) => {
            if !world.resource::<MeshEditState>().editing_wall() { return Ok(None); }
            super::key(world, KeyCode::KeyA, Key::Character("a".into()), None)?;
            Step::AllPoints(1)
        }
        Step::AllPoints(_) => {
            let count = world.resource::<MeshEditState>().selected_count();
            if count != 6 { return Err(format!("点模式全选应选中 6 个网格顶点，实际 {count}")); }
            super::key(world, KeyCode::Digit2, Key::Character("2".into()), None)?;
            Step::EdgeTool(0)
        }
        Step::EdgeTool(frame) => {
            let Some(button) = mode_button(world, ViewportMode::Select) else { return Ok(None); };
            click_control(world, button, frame)?.map_or(Step::PickEdge(0, 0), Step::EdgeTool)
        }
        Step::PickEdge(edge, frame) => {
            let (_, window, position) = wall_edge(world, edge)?;
            let mut action = Some((position, frame));
            pointer_click(world, &mut action, window, position, MouseButton::Left);
            action.map_or(Step::CheckEdge(edge), |(_, frame)| Step::PickEdge(edge, frame))
        }
        Step::CheckEdge(edge) => {
            let (index, _, _) = wall_edge(world, edge)?;
            let edit = world.resource::<MeshEditState>();
            if !edit.selected_only(MeshElementKind::Edge, index) {
                return Err(format!("折墙第 {} 条顶边没有选中实际索引 {index}，当前选择数 {}", edge + 1, edit.selected_count()));
            }
            if edge == 0 { Step::PickEdge(1, 0) } else { Step::EdgePhoto(0) }
        }
        Step::EdgePhoto(frame) => {
            let Some(row) = wall_row(world, 1) else { return Ok(None); };
            let (window, position) = pointer_context(world, row)?;
            move_cursor(world, window, position); // 移开悬停色，截图只保留实际选中的一条边。
            if frame < 6 { Step::EdgePhoto(frame + 1) } else {
                request_screenshot(world, "air-wall-edge.png")?;
                Step::EdgeCaptured
            }
        }
        Step::EdgeCaptured if captured(world)? => {
            let (_, window, position) = wall_edge(world, 1)?;
            move_cursor(world, window, position);
            Step::AllEdges(0)
        }
        Step::AllEdges(0) => {
            super::key(world, KeyCode::KeyA, Key::Character("a".into()), None)?;
            Step::AllEdges(1)
        }
        Step::AllEdges(_) => {
            let count = world.resource::<MeshEditState>().selected_count();
            if count != 7 { return Err(format!("边模式全选应选中 7 条网格边，实际 {count}")); }
            super::key(world, KeyCode::Digit3, Key::Character("3".into()), None)?;
            Step::AllFaces(0)
        }
        Step::AllFaces(0) => {
            super::key(world, KeyCode::KeyA, Key::Character("a".into()), None)?;
            Step::AllFaces(1)
        }
        Step::AllFaces(_) => {
            let edit = world.resource::<MeshEditState>();
            if edit.kind != crate::authoring::mesh_edit::MeshElementKind::Face || edit.selected_count() != 2 {
                return Err("面模式全选应选中折墙的 2 个四边面".into());
            }
            Step::FaceOutline(0)
        }
        Step::FaceOutline(frame) => {
            if world.resource::<MeshEditState>().tool != ViewportMode::Select {
                return Err("面边界截图必须在选择工具下采集".into());
            }
            let Some(row) = wall_row(world, 1) else { return Ok(None); };
            let (window, position) = pointer_context(world, row)?;
            move_cursor(world, window, position);
            if frame < 6 { Step::FaceOutline(frame + 1) } else {
                request_screenshot(world, "mesh-face-outline.png")?;
                Step::FaceOutlineCaptured
            }
        }
        Step::FaceOutlineCaptured if captured(world)? => Step::FaceHandle(0),
        Step::FaceHandle(frame) if frame <= 3 => {
            let Some(button) = mode_button(world, ViewportMode::Move) else { return Ok(None); };
            click_control(world, button, frame)?.map_or(Step::FaceHandle(4), Step::FaceHandle)
        }
        Step::FaceHandle(frame) => {
            // 普通网格变换以去重后的选中顶点均值为支点，折角顶点只计一次。
            let surface = wall(world, 1).ok_or("缺少待移动的折墙")?.editable_surface()?;
            let count = surface.geometry.vertex_count();
            let origin = (0..count).map(|i| surface.world_point(i)).sum::<Vec3>() / count as f32;
            let Some(pointer) = axis_drag(world, origin, MoveAxis::Y, 2.0) else { return Ok(None); };
            move_cursor(world, pointer.0, pointer.1);
            if frame < 10 {
                Step::FaceHandle(frame + 1)
            } else {
                world.insert_resource(WallPointer(pointer));
                request_screenshot(world, "air-wall-face.png")?;
                Step::FaceCapture
            }
        }
        Step::FaceCapture if captured(world)? => Step::DragFace(0),
        Step::DragFace(frame) if frame <= 3 => {
            let pointer = world.resource::<WallPointer>().0;
            drag(world, pointer, frame);
            Step::DragFace(frame + 1)
        }
        Step::DragFace(_) => {
            let current = wall(world, 1).and_then(|path| path.surface.as_ref()).ok_or("移动面后缺少实际网格")?;
            let placed = world.resource::<PlacedWall>();
            let source = placed.path.editable_surface()?;
            let session = world.resource::<EditorAuthoringSession>();
            if current.geometry.faces() != source.geometry.faces()
                || current.geometry.vertex_count() != source.geometry.vertex_count()
                || !(0..source.geometry.vertex_count()).all(|i| {
                    current.world_point(i).abs_diff_eq(source.world_point(i) + Vec3::Y * 2.0, 0.25)
                })
                || session.undo.len() != placed.undo_len + 1 || session.revision != *revision + 1
            {
                return Err("公共面模式应把选中面的顶点沿 Y 轴移动两米并只提交一次".into());
            }
            super::key(world, KeyCode::Tab, Key::Tab, None)?;
            let session = world.resource::<EditorAuthoringSession>();
            let proof = DeleteProof { walls: walls(world).ok_or("缺少空气墙删前快照")?, undo_len: session.undo.len() };
            *revision = session.revision;
            world.insert_resource(proof);
            Step::DeleteMenu(false, 0)
        }
        Step::DeleteMenu(pending, frame) => {
            if world.resource::<MeshEditState>().owns_mouse() { return Ok(None); }
            let Some(row) = wall_row(world, if pending { 2 } else { 1 }) else { return Ok(None); };
            super::right_click_tree(world, Some(row), row, frame)?
                .map_or(Step::DeleteWall(pending, 0), |frame| Step::DeleteMenu(pending, frame))
        }
        Step::DeleteWall(pending, frame) if frame >= 3 => {
            // 真实菜单释放和业务提交在不同系统阶段，给提交后的下一帧留出观测机会。
            let current = walls(world).ok_or("删除后无法读取空气墙记录")?;
            let session = world.resource::<EditorAuthoringSession>();
            let proof = world.resource::<DeleteProof>();
            let pending_sketch = world.resource::<BoundaryEditState>().sketch.is_some();
            let unchanged = current == proof.walls && session.revision == *revision && session.undo.len() == proof.undo_len;
            if frame < 12 && unchanged && (!pending || pending_sketch) {
                *step = Step::DeleteWall(pending, frame + 1);
                return Ok(None);
            }
            if pending {
                if pending_sketch || !unchanged {
                    return Err(format!("删除待放置树行应只取消草稿。仍在放置={pending_sketch}，正式墙={current}，修订={}，历史={}",
                        session.revision, session.undo.len()));
                }
                *step = Step::SelectTerrain(0);
                return Ok(None);
            }
            let remaining = current.as_array().ok_or("删除后的墙列表应为数组")?;
            if remaining.len() != 1 || remaining[0] != proof.walls[0]
                || session.revision != *revision + 1 || session.undo.len() != proof.undo_len + 1
            {
                return Err(format!("右键删除没有准确提交。删除前={}，删除后={current}，修订={}→{}，历史={}→{}，状态={}",
                    proof.walls, *revision, session.revision, proof.undo_len, session.undo.len(),
                    world.resource::<SceneEditorState>().status));
            }
            Step::UndoDelete(0)
        }
        Step::DeleteWall(pending, frame) => {
            let Some(button) = visible_action_for_validation(world, SceneMenuAction::Delete) else { return Ok(None); };
            click_control(world, button, frame)?
                .map_or(Step::DeleteWall(pending, 3), |frame| Step::DeleteWall(pending, frame))
        }
        Step::UndoDelete(frame) => {
            let Some(button) = crate::standalone::scene_format_validation::action_button(world, EditorAction::Undo)
                else { return Ok(None); };
            click_control(world, button, frame)?.map_or(Step::CheckUndoDelete(0), Step::UndoDelete)
        }
        Step::CheckUndoDelete(frame) => {
            let session = world.resource::<EditorAuthoringSession>();
            let proof = world.resource::<DeleteProof>();
            if walls(world).as_ref() != Some(&proof.walls) || session.undo.len() != proof.undo_len {
                if frame < 8 {
                    *step = Step::CheckUndoDelete(frame + 1);
                    return Ok(None);
                }
                return Err("撤销右键删除后，墙体记录应完整恢复".into());
            }
            *revision = session.revision;
            Step::TreeMenu(true, 0)
        }
        Step::SelectTerrain(frame) => {
            let mut rows = world.query::<(Entity, &SceneObjectRow)>();
            let Some(row) = rows.iter(world).find_map(|(entity, row)| {
                row.0.as_ref().filter(|row| matches!(row.key, SceneObjectKey::Terrain { index: 0, .. })
                    && ui_visible(world, entity)).map(|_| entity)
            }) else { return Ok(None); };
            // 地形树行的名称是透传文本，实际单击目标是整行。
            click_control(world, row, frame)?.map_or(Step::TerrainOutline(0), Step::SelectTerrain)
        }
        Step::TerrainOutline(frame) => {
            use crate::viewport::{LayerCandidateState, LayerTarget};
            let candidates = world.resource::<LayerCandidateState>();
            if !matches!(candidates.selected, Some(LayerTarget::TerrainObject(_))) || selected_outline(world).is_none() {
                return Ok(None);
            }
            let tools = world.resource::<crate::viewport::tool_preview::AuthorToolFrame>();
            if tools.preview.items.iter().any(|item| matches!(item, feathrise_author_tools::AuthorTool::Selection(box_) if box_.target.starts_with("terrain:"))) {
                return Err("高度地形仍提交了包围框".into());
            }
            if frame < 8 { Step::TerrainOutline(frame + 1) } else {
                request_screenshot(world, "height-terrain-outline.png")?;
                Step::TerrainCaptured
            }
        }
        Step::TerrainCaptured if captured(world)? => {
            let walls = walls(world).ok_or("地形选择后缺少保存前空气墙数据")?;
            return Ok(Some(serde_json::json!({"air_walls":walls})));
        }
        other => other,
    };
    Ok(None)
}
