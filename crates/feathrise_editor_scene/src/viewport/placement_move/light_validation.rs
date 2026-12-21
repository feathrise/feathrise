//! 光域手柄专项验收的取点。由当前视口几何计算可点击的真实像素位置。

use super::*;
use feathrise_editor_scene_model::placement::{guides::{LightDrag, LightGuide, PlacementGuides, PICK_LOGICAL_PIXELS as PICK}, local_lights::Shape};
use super::super::input;

/// 仅查找真实前景边界的可点位置。验收仍经鼠标按下、移动和松手走原所有权、投影与历史。
pub(crate) fn validation_drag_points(world: &mut World, handle: LightHandle, target: f32) -> Option<(Vec2, Vec2)> {
    use crate::{authoring::{EditorAuthoringSession, placement_pose::placement_record_frame}, components::SceneEditorViewport,
        resources::{SceneEditorState, SceneEditorViewportState}, ui::gltf_browser::EditorGltfBrowserState,
        viewport::{LayerCandidateState, modes::ViewportModeState}};
    let (&node, &transform) = world.query_filtered::<(&ComputedNode, &UiGlobalTransform), With<SceneEditorViewport>>().single(world).ok()?;
    let at_pixel = |p: Vec2| node.normalize_point(transform, (transform * (node.size() * p)).round());
    let editor = world.resource::<SceneEditorState>();
    let view = world.resource::<SceneEditorViewportState>();
    let session = world.resource::<EditorAuthoringSession>();
    let camera = crate::viewport::placement_move::scene_move_camera(editor, view, node.inverse_scale_factor())?;
    let (_, record) = input::selected_record(editor, session, world.resource::<EditorGltfBrowserState>(), world.resource::<LayerCandidateState>(), view)?;
    let frame = placement_record_frame(session.draft.as_ref()?, record).ok()?;
    let origin = frame.as_transform().transform_point(record.translation.into());
    let basis = input::placement_scale_basis(frame, record);
    let guide = LightGuide::new(origin, basis, record)?;
    let mode = world.resource::<ViewportModeState>().mode;
    let guides = world.resource::<PlacementGuides>();
    let mut preview = record.clone();
    let mut best = None;
    let size = camera.size * camera.inverse_scale;
    let inside = |p: Vec2| p.abs().max_element() < 0.36;
    guide.edges(|part, a, b| {
        if part != Some(handle) { return; }
        let middle = a.lerp(b, 0.65);
        let Some(start) = camera.project(middle).and_then(at_pixel).filter(|p| inside(*p)) else { return; };
        if input::pick_placement_handle(mode, camera, origin, basis, start, false, false, true).is_some() { return; }
        let Some((actual, grip)) = (guides.pick_light)(guide, camera, start) else { return; };
        if actual != handle { return; }
        let offset = grip - origin;
        let (from, desired) = if handle == LightHandle::Range {
            (grip, grip + offset.normalize_or_zero() * (target - guide.range))
        } else {
            let forward = -basis.z_axis;
            let Shape::Spot(angles) = guide.shape else { return; };
            let angle = angles[usize::from(handle == LightHandle::Outer)];
            let side = if angle == 0.0 { basis.x_axis }
                else { (offset - forward * offset.dot(forward)).try_normalize().unwrap_or(basis.x_axis) };
            let point = |angle: f32| {
                let (sin, cos) = angle.sin_cos();
                origin + (forward * cos + side * sin) * offset.length()
            };
            (point(angle), point(target.to_radians()))
        };
        // 透视下屏幕距离最短的整数像素未必最接近目标锥角。只用正式手柄算法选取
        // 可命中的窗口像素，后续仍由真实鼠标事件更新草稿、检查器和灯光组件。
        let Some((from, desired)) = camera.project(from).zip(camera.project(desired)) else { return; };
        let center = (transform * (node.size() * (start + (desired - from)))).round();
        for x in -1..=1 {
            for y in -1..=1 {
                let pixel = center + Vec2::new(x as f32, y as f32);
                let Some(end) = node.normalize_point(transform, pixel).filter(|p| inside(*p)) else { continue; };
                let span = ((end - start) * size).length_squared();
                if span <= PICK * PICK { continue; }
                let drag = LightDrag {
                    target: &record.asset_target, basis, world_origin: origin,
                    start_point: grip, start_cursor: start, camera,
                };
                let Ok(value) = (guides.adjust_light)(drag, handle, end) else { continue; };
                preview.asset_target = value;
                let Some(actual) = LightField::from(handle).value(&preview) else { continue; };
                let error = (actual - target).abs();
                if best.is_none_or(|(best_error, best_span, _, _)| error < best_error || error == best_error && span > best_span) {
                    best = Some((error, span, start, end));
                }
            }
        }
    });
    // 约束测试会故意把内锥拖过外锥。这里只挑最近的可达点，实际精度或限位由调用方核对。
    best.map(|(_, _, a, b)| (a, b))
}
