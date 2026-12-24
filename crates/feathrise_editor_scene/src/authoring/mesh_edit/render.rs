//! 元素线框和可见点标记，沿用编辑器的 Gizmo 层、屏幕前景与正式相机投影。

use super::resources::MeshEditState;
use crate::{
    resources::SceneEditorState,
    viewport::{
        context::ViewportPointer,
        placement_move::draw_element_transform,
        selection_outline::selection_color,
        tool_preview::{self, AuthorToolFrame, AuthorToolGizmos, foreground::Foreground},
    },
};
use bevy::{camera::visibility::VisibilitySystems, prelude::*};
use feathrise_editor_core::EditorSettings;
use feathrise_editor_mesh_model::{MeshOperations, overlay::{MarkerCache, Overlay}};
#[cfg(feature = "validation")]
pub(crate) use feathrise_editor_mesh_model::overlay::VertexWireSample;
#[cfg(any(test, feature = "validation"))]
use std::sync::Arc;

pub(super) fn install(app: &mut App) {
    // 场景和源模型都在可见性传播前采用网格候选，点线面与手柄须读取同帧的显示回执。
    app.add_systems(PostUpdate, draw_elements
        .after(VisibilitySystems::VisibilityPropagate)
        .before(tool_preview::configure_host));
}

fn draw_elements(
    state: Res<MeshEditState>,
    editor: Res<SceneEditorState>,
    settings: Option<Res<EditorSettings>>,
    pointer: ViewportPointer,
    display: crate::ui::mesh_display::MeshDisplay,
    morph: Option<Res<crate::ui::asset_preview::morph_author::Tool>>,
    gizmos: Gizmos<AuthorToolGizmos>,
    ops: Res<MeshOperations>,
    renderer: Res<tool_preview::ToolRenderer>,
    mut tools: ResMut<AuthorToolFrame>,
    mut foreground: ResMut<Foreground>,
    mut markers: Local<MarkerCache>,
    #[cfg(feature = "validation")] mut wire: Option<ResMut<VertexWireSample>>,
) {
    if !editor.open || editor.close_requested || editor.scene_transition_in_progress {
        return markers.pause();
    }
    let Some(host) = state.viewport_host().filter(|host| pointer.document_host() == Some(*host))
        else { return markers.pause(); };
    let Some(mesh) = state.display_mesh().filter(|_| !display.rejects_overlay(&state))
        else { return markers.pause(); };
    if let Some(radius) = state.sculpt.active.map(|_| state.sculpt.radius).or_else(|| state.paint_radius()) {
        // 绘制和雕刻共用当前宿主的逻辑像素。候选还在后台计算时也要跟手显示笔径。
        if let Some(frame) = pointer.current_frame(host) && let Some(cursor) = frame.cursor {
            let size = frame.camera.size * frame.camera.inverse_scale;
            let (ink, previous) = state.surface.paint.tip().unwrap_or((Color::WHITE, None));
            (ops.brush_cursor)(&mut foreground, size, cursor, radius, ink, previous);
        }
        return markers.pause();
    }
    let vertices = &mesh.vertices;
    // 点线面不能早于同一手势的表面，临时位置允许显示但不能提交。
    if state.gesture(display.read()).is_some_and(|gesture| !gesture.displayed()) { return markers.pause(); }
    // 点、边、面和手柄读取同一帧视图。宿主只决定渲染层，不改变线宽、颜色或深度偏移。
    let Some(frame) = pointer.current_frame(host) else { return markers.pause(); };
    let (camera, cursor) = (frame.camera, frame.cursor);
    let selected = Color::from(selection_color(settings.as_deref()));
    let (kind, selected_elements) = state.display_selection();
    let element_hover = if state.moving() { None } else { state.hover };
    // 大网格保留精确拾取，CPU 标记按固定预算绘制，完整网格边仍由线框着色负责。
    let morph_offset = morph.as_deref().and_then(|tool| tool.world_offset(&state));
    // 等待新结果时只省略尚未核实的标记，手柄继续使用同帧相机和已确认支点。
    let visible = markers.frame(mesh, camera, kind, element_hover, selected_elements);
    (ops.draw)(Overlay {
        camera, vertices, visible, selected, selected_elements, element_hover, morph_offset,
        #[cfg(feature = "validation")]
        wire: wire.as_deref_mut(),
        #[cfg(not(feature = "validation"))]
        wire: None,
    }, gizmos, &mut foreground);
    if state.boxing() { return; } // 对象和点边面的框选区域均由文档画布绘制。
    if state.tool.transforms_placement() && let Some(origin) = state.display_origin(mesh) {
        let active = state.movement.as_ref().and_then(|movement| movement.gesture.active_handle());
        #[cfg(feature = "validation")]
        let first = tools.preview.items.len();
        draw_element_transform(&renderer, camera, origin, Mat3::IDENTITY, state.transform_handles(),
            active.or(state.handle_hover), active, cursor, &mut tools, &mut foreground);
        #[cfg(feature = "validation")]
        if let Some(sample) = wire.as_deref_mut() && tools.error.is_none() && tools.preview.items.len() > first {
            // 前景箭头由公共工具系统稍后绘制。记下网格独有的提交位置，防止误认对象或姿态手柄。
            foreground.move_sample = Some((first, 0));
            sample.work_mesh = state.world_mesh.as_ref().is_some_and(|current| Arc::ptr_eq(current, mesh));
        }
    }
    // 只标绘与当前可见候选同票的命中，不在绘制系统重做拾取。轴约束时标出真实目标点。
    if let Some(hit) = state.movement.as_ref().filter(|m| m.gesture.valid).and_then(|m| m.preview.snap_hit)
        && let Some(point) = camera.project(hit) {
        let size = camera.size * camera.inverse_scale;
        let mut canvas = foreground.canvas(size);
        let center = point * size;
        let corners = [Vec2::X, Vec2::Y, Vec2::NEG_X, Vec2::NEG_Y, Vec2::X].map(|p| center + p * 8.);
        for (width, color) in [(4., Color::BLACK), (2., Color::srgb(0.25, 1., 0.85))] {
            for edge in corners.windows(2) { canvas.line(edge[0], edge[1], width, color); }
        }
    }
}

#[test]
fn dense_markers_recheck_real_visibility_without_stealing_input_or_replaying_stale_edges() {
    use feathrise_editor_mesh::OPERATIONS;
    use super::{jobs::MeshEditJobs, selection::MeshSelection, types::MeshElementKind};
    use super::mesh_geometry::{TRIANGLE_TESTS, native_world_mesh, world_mesh};
    use crate::viewport::placement_move::interaction_tests as fixture;
    use std::time::{Duration, Instant};

    let (mut app, _, _) = fixture::app();
    app.world_mut().resource_mut::<SceneEditorState>().orthographic = true;
    let camera = fixture::camera(&app);
    let origin = Vec3::from_array(fixture::record().translation);
    let mut cache = MarkerCache::new(feathrise_editor_mesh::OPERATIONS.markers);
    let kind = MeshElementKind::Face;
    let cube = Arc::new(world_mesh(&super::tests::record()).unwrap());
    let selected = MeshSelection::single(0);
    assert!(!cache.frame(&cube, camera, kind, None, &selected).edges.is_empty());

    // 相同三个点被大量倾斜三角共用，选中最后一个面必须核对所有邻面，不能按前三个面截断。
    let points = vec![origin, origin + Vec3::X + Vec3::Z, origin + Vec3::Y + Vec3::Z];
    let mesh = Arc::new(native_world_mesh(&[(points, [0, 1, 2].repeat(4096))], Mat4::IDENTITY).unwrap());
    let mut input = MeshEditJobs::default();
    TRIANGLE_TESTS.set(0);
    assert_eq!(input.hover(OPERATIONS.input.pick, &mesh, kind, camera, Vec2::ZERO, false), None);
    let input_ticket = input.ticket();
    assert!(cache.frame(&mesh, camera, kind, Some(0), &selected).edges.is_empty());
    let last = MeshSelection::single(4095);
    assert!(cache.frame(&mesh, camera, kind, None, &last).edges.is_empty());
    let deadline = Instant::now() + Duration::from_secs(10);
    while cache.frame(&mesh, camera, kind, None, &last).edges.is_empty() {
        assert!(Instant::now() < deadline);
        std::thread::yield_now();
    }
    assert_eq!(cache.visible().edges.len(), 3);
    assert!(cache.visible().edges.iter().all(|&(_, chosen, hover)| chosen && !hover));
    assert_eq!(input.ticket(), input_ticket);
    let ticket = cache.ticket();
    assert_eq!(cache.frame(&mesh, camera, kind, None, &last).edges.len(), 3);
    assert_eq!(cache.ticket(), ticket);

    // 前景完全遮住后方三个顶点。工作网格变化时立即撤回旧高亮，只显示这次相机可见的点。
    let front = origin - *camera.ray(Vec2::ZERO).unwrap().direction * 2.;
    let points = vec![front + Vec3::new(-3., -3., 0.), front + Vec3::new(3., -3., 0.), front + Vec3::Y * 3.,
        origin, origin + Vec3::X, origin + Vec3::Y];
    let mut indices = vec![0, 1, 2];
    indices.extend([3, 4, 5].repeat(128));
    let other = Arc::new(native_world_mesh(&[(points, indices)], Mat4::IDENTITY).unwrap());
    let kind = MeshElementKind::Vertex;
    assert!(cache.frame(&other, camera, kind, None, &selected).edges.is_empty());
    while cache.frame(&other, camera, kind, None, &selected).points.is_empty() {
        assert!(Instant::now() < deadline);
        std::thread::yield_now();
    }
    assert_eq!(cache.visible().points, [0, 1, 2]);
    assert_eq!(TRIANGLE_TESTS.get(), 0, "高密度标记的遮挡检测不得回到绘制线程");
    cache.pause();
    assert!(cache.visible().points.is_empty());
}
