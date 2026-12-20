//! 元素线框和可见点标记，沿用编辑器的 Gizmo 层、屏幕前景与正式相机投影。

use super::{
    jobs::{MeshEditJobs, JobKind, Prepared, check_cancel},
    mesh_geometry::WorldMesh,
    resources::MeshEditState,
    selection::{MeshSelection, WeakSelection},
    types::MeshElementKind,
};
use crate::{
    resources::SceneEditorState,
    viewport::{
        context::ViewportPointer,
        placement_move::{MoveCamera, draw_element_transform},
        selection_outline::selection_color,
        tool_preview::{self, AuthorToolFrame, AuthorToolGizmos, foreground::Foreground},
    },
};
use bevy::{camera::visibility::VisibilitySystems, prelude::*};
use feathrise_editor_core::EditorSettings;
use std::{collections::HashMap, sync::{Arc, Weak, atomic::AtomicBool}};

pub(super) fn install(app: &mut App) {
    // 场景和源模型都在可见性传播前采用网格候选，点线面与手柄须读取同帧的显示回执。
    app.add_systems(PostUpdate, draw_elements
        .after(VisibilitySystems::VisibilityPropagate)
        .before(tool_preview::configure_host));
}

/// 仅由实窗拖动夹具挂载。验收逐帧取走真实线段和本次手柄绘制的条目，不能复用上帧结果。
#[cfg(feature = "validation")]
#[derive(Resource, Default)]
pub(crate) struct VertexWireSample {
    pub vertex: usize,
    pub endpoint: Option<Vec3>,
    pub lines: usize,
    pub move_item: Option<usize>,
    pub before_arrows: usize,
    pub work_mesh: bool,
}

fn draw_elements(
    state: Res<MeshEditState>,
    editor: Res<SceneEditorState>,
    settings: Option<Res<EditorSettings>>,
    pointer: ViewportPointer,
    display: crate::ui::mesh_display::MeshDisplay,
    morph: Option<Res<crate::ui::asset_preview::morph_author::Tool>>,
    mut gizmos: Gizmos<AuthorToolGizmos>,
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
    if let Some(radius) = state.sculpt.active.map(|_| state.sculpt.radius).or_else(|| state.paint_radius()) {
        // 绘制和雕刻共用当前宿主的逻辑像素。候选还在后台计算时也要跟手显示笔径。
        if let Some(frame) = pointer.current_frame(host) && let Some(cursor) = frame.cursor {
            let size = frame.camera.size * frame.camera.inverse_scale;
            let mut canvas = foreground.canvas(size);
            let center = cursor * size;
            let (ink, previous) = state.surface.paint.tip().unwrap_or((Color::WHITE, None));
            if let Some(previous) = previous {
                canvas.line(previous * size, center, radius * 2., ink.with_alpha(0.45));
            }
            let mut a = center + Vec2::X * radius;
            for index in 1..=64 {
                let b = center + Vec2::from_angle(std::f32::consts::TAU * index as f32 / 64.0) * radius;
                canvas.line(a, b, 3.0, Color::BLACK);
                canvas.line(a, b, 1.0, ink);
                a = b;
            }
            for axis in [Vec2::X, Vec2::Y] {
                canvas.line(center - axis * 3.0, center + axis * 3.0, 1.5, Color::WHITE);
            }
        }
        return markers.pause();
    }
    let Some(mesh) = state.display_mesh() else { return markers.pause(); };
    let vertices = &mesh.vertices;
    // 点线面不能早于同一手势的表面，临时位置允许显示但不能提交。
    if state.gesture(display.read()).is_some_and(|gesture| !gesture.displayed()) { return markers.pause(); }
    // 点、边、面和手柄读取同一帧视图。宿主只决定渲染层，不改变线宽、颜色或深度偏移。
    let Some(frame) = pointer.current_frame(host) else { return markers.pause(); };
    let (camera, cursor, depth_bias) = (frame.camera, frame.cursor, gizmos.config.depth_bias);
    let dim = Color::srgb(0.20, 0.24, 0.29);
    let selected = Color::from(selection_color(settings.as_deref()));
    let hovered = Color::srgb(1.0, 0.81, 0.36);
    let (kind, selected_elements) = state.display_selection();
    let element_hover = if state.moving() { None } else { state.hover };
    // 大网格保留精确拾取，CPU 标记按固定预算绘制，完整网格边仍由线框着色负责。
    let morph_offset = morph.as_deref().and_then(|tool| tool.world_offset(&state));
    // 等待新结果时只省略尚未核实的标记，手柄继续使用同帧相机和已确认支点。
    let visible = markers.frame(mesh, camera, kind, element_hover, selected_elements);
    for &([a, b], chosen, hover) in &visible.edges {
        let color = if chosen { selected } else if hover { hovered } else { dim };
        if chosen && let Some(delta) = morph_offset {
            for point in [vertices[a], vertices[b]] {
                gizmos.line(point, point + delta, selected);
            }
            gizmos.line(vertices[a] + delta, vertices[b] + delta, Color::WHITE);
        }
        gizmos.line(vertices[a], vertices[b], color);
        #[cfg(feature = "validation")]
        if let Some(sample) = wire.as_deref_mut() && [a, b].contains(&sample.vertex) {
            sample.endpoint = Some(vertices[sample.vertex]);
            sample.lines += 1;
        }
    }
    if kind == MeshElementKind::Vertex {
        let mut canvas = foreground.canvas(camera.size * camera.inverse_scale);
        for &index in &visible.points {
            let point = vertices[index];
            let chosen = selected_elements.contains(index);
            if chosen && let Some(delta) = morph_offset {
                gizmos.line(point, point + delta, Color::WHITE);
            }
            let hover = element_hover == Some(index);
            // 固定像素圆点不随缩放变细；深色圆心与浅色描边在网格和明暗底色上都可辨认。
            let (color, rim, mut radius) = if chosen {
                (selected, 0.008, 4.5)
            } else if hover {
                (hovered, 0.008, 4.5)
            } else {
                (Color::srgb_u8(20, 22, 24), 0.40, 3.5)
            };
            if hover { radius += 0.75; }
            canvas.point_marker(camera, point, radius, color, rim, depth_bias);
        }
    }
    if state.boxing() { return; } // 对象和点边面的框选区域均由文档画布绘制。
    if state.tool.transforms_placement() && let Some(origin) = state.display_origin(mesh) {
        let active = state.movement.as_ref().and_then(|movement| movement.active_handle());
        #[cfg(feature = "validation")]
        let first = tools.preview.items.len();
        draw_element_transform(camera, origin, Mat3::IDENTITY, state.transform_handles(),
            active.or(state.handle_hover), active, cursor, &mut tools, &mut foreground);
        #[cfg(feature = "validation")]
        if let Some(sample) = wire.as_deref_mut() && tools.error.is_none() && tools.preview.items.len() > first {
            // 前景箭头由公共工具系统稍后绘制。记下网格独有的提交位置，防止误认对象或姿态手柄。
            sample.move_item = Some(first);
            sample.before_arrows = foreground.vertex_count();
            sample.work_mesh = state.world_mesh.as_ref().is_some_and(|current| Arc::ptr_eq(current, mesh));
        }
    }
}

#[derive(Default)]
pub(super) struct Markers {
    edges: Vec<([usize; 2], bool, bool)>,
    points: Vec<usize>,
}

#[derive(Clone)]
struct MarkerRequest {
    mesh: Weak<WorldMesh>,
    camera: MoveCamera,
    kind: MeshElementKind,
    hover: Option<usize>,
    selected: WeakSelection,
}

impl MarkerRequest {
    fn build(&self, cancel: &AtomicBool) -> Result<Markers, String> {
        let mesh = self.mesh.upgrade().ok_or("标记网格已换代")?;
        let selected = self.selected.upgrade().ok_or("标记选区已换代")?;
        let mut markers = Markers::default();
        let visible = |point| mesh.visible_checked(self.camera, point, Some(cancel));
        overlay_edges(&mesh, self.kind, self.hover, &selected, cancel, |[a, b], chosen, hover| {
            if visible((mesh.vertices[a] + mesh.vertices[b]) * 0.5) {
                markers.edges.push(([a, b], chosen, hover));
            }
        })?;
        if self.kind == MeshElementKind::Vertex {
            for i in overlay_indices(mesh.vertices.len(), 512, self.hover, &selected, true) {
                check_cancel(cancel)?;
                if visible(mesh.vertices[i]) { markers.points.push(i); }
            }
        }
        check_cancel(cancel)?;
        Ok(markers)
    }
}

/// 显示不抢占点击和建模的工作槽。沿用同一单飞调度，旧任务退出后只启动最后一次请求。
#[derive(Default)]
struct MarkerCache {
    jobs: MeshEditJobs,
    request: Option<MarkerRequest>,
    visible: Markers,
}

impl MarkerCache {
    fn pause(&mut self) {
        if self.request.take().is_some() {
            self.visible = Markers::default();
            self.jobs.cancel();
        }
        let _ = self.jobs.poll();
    }

    fn frame(&mut self, mesh: &Arc<WorldMesh>, camera: MoveCamera, kind: MeshElementKind,
        hover: Option<usize>, selected: &MeshSelection) -> &Markers {
        if self.request.as_ref().is_some_and(|r| std::ptr::eq(r.mesh.as_ptr(), mesh.as_ref())
            && r.camera == camera && r.kind == kind && r.hover == hover && r.selected.matches(selected)) {
            if let Some((_, Ok(Prepared::Markers(visible)))) = self.jobs.poll() {
                self.visible = visible;
            }
            return &self.visible;
        }
        self.pause();
        let request = MarkerRequest { mesh: Arc::downgrade(mesh), camera, kind, hover, selected: selected.downgrade() };
        self.request = Some(request.clone());
        // 顶点少的网格也可能含大量重叠三角和非流形邻面。边界、邻接和遮挡查询一起转入后台。
        if mesh.immediate_pick(kind) && mesh.immediate_pick(MeshElementKind::Edge) {
            self.visible = request.build(&AtomicBool::new(false)).expect("即时标记持有当前网格和选区");
        } else {
            self.jobs.submit(JobKind::Markers, move |cancel| request.build(cancel).map(Prepared::Markers));
        }
        &self.visible
    }
}

/// 密集网格的等距抽样可能漏掉一个面的所有边。优先补齐悬停面和小选区的真实多边形边界，
/// 沿用边模式的补画预算，按无向端点去重，不在每帧扫描整张网格或整个大选区。
fn overlay_edges(
    mesh: &WorldMesh, kind: MeshElementKind, hover: Option<usize>, selected: &MeshSelection,
    cancel: &AtomicBool, mut draw: impl FnMut([usize; 2], bool, bool),
) -> Result<(), String> {
    const BUDGET: usize = 1024;
    let mut extra = HashMap::<[usize; 2], bool>::new();
    let edges = mesh.edges();
    if kind == MeshElementKind::Face && edges.len() > BUDGET {
        for id in hover.into_iter().chain(selected.iter().take(BUDGET)) {
            check_cancel(cancel)?;
            let Some(face) = mesh.faces().get(id) else { continue; };
            let ring = face.indices();
            if extra.len() + ring.len() > BUDGET { break; }
            let chosen = selected.contains(id);
            for (&a, &b) in ring.iter().zip(ring.iter().cycle().skip(1)) {
                *extra.entry([a.min(b) as usize, a.max(b) as usize]).or_default() |= chosen;
            }
        }
    }
    let edge_hover = hover.filter(|_| kind == MeshElementKind::Edge);
    for index in overlay_indices(edges.len(), BUDGET, edge_hover, selected, kind == MeshElementKind::Edge) {
        check_cancel(cancel)?;
        let edge = edges[index];
        // 抽中的边按所有邻面决定颜色，补画时跳过，避免深度测试吞掉重叠高亮。
        if !extra.is_empty() { extra.remove(&edge); }
        let mut chosen = kind == MeshElementKind::Edge && selected.contains(index);
        let mut hovered = edge_hover == Some(index);
        if kind == MeshElementKind::Face && (!selected.is_empty() || hover.is_some()) {
            for face in mesh.edge_faces(index) {
                check_cancel(cancel)?;
                chosen |= selected.contains(face);
                hovered |= hover == Some(face);
                if chosen && (hovered || hover.is_none()) { break; }
            }
        }
        draw(edge, chosen, hovered);
    }
    for (edge, chosen) in extra {
        check_cancel(cancel)?;
        draw(edge, chosen, !chosen);
    }
    Ok(())
}

/// 抽样时手动选中的小选区与悬停元素仍绘制，确保密集拓扑可逐点、逐边继续编辑。
fn overlay_indices(
    count: usize,
    budget: usize,
    hover: Option<usize>,
    selected: &MeshSelection,
    add_selected: bool,
) -> impl Iterator<Item = usize> + '_ {
    let stride = count.div_ceil(budget).max(1);
    let add_selected = add_selected && stride > 1 && selected.len() <= budget;
    (0..count).step_by(stride)
        .chain(selected.iter().take(if add_selected { budget } else { 0 })
            .filter(move |&index| index < count && index % stride != 0))
        .chain(hover.filter(move |&index| index < count && index % stride != 0
            && !(add_selected && selected.contains(index))))
}

#[test]
fn dense_mesh_keeps_picked_face_boundaries_and_draws_shared_edges_once() {
    // 第四个三角的边号为 9、10、11，步长为 4 时无一落在抽样上。另加一个反向共边邻面。
    let mut points: Vec<_> = (0..1025).flat_map(|i| {
        let p = Vec3::new(2. * (i % 33) as f32, 2. * (i / 33) as f32, 0.);
        [p, p + Vec3::X, p + Vec3::Y]
    }).collect();
    let mut indices: Vec<_> = (0..points.len() as u32).collect();
    indices.extend([10, 9, points.len() as u32]);
    points.push(Vec3::new(6., -1., 0.));
    let mesh = super::mesh_geometry::native_world_mesh(&[(points, indices)], Mat4::IDENTITY).unwrap();
    let (face, _) = mesh.nearest_face(Ray3d::new(Vec3::new(6.25, 0.25, 2.), Dir3::NEG_Z)).unwrap();
    assert_eq!(face, 3);
    let draw = |selected, hover| {
        let mut output = HashMap::new();
        overlay_edges(&mesh, MeshElementKind::Face, hover, &selected, &AtomicBool::new(false), |edge, chosen, hovered| {
            assert!(output.insert(edge, (chosen, hovered)).is_none(), "重复绘制 {edge:?}");
        }).unwrap();
        output
    };
    let hovered = draw(MeshSelection::default(), Some(face));
    let adjacent = draw(MeshSelection::single(face), Some(1025));
    for edge in [[9, 10], [10, 11], [9, 11]] {
        assert_eq!(hovered[&edge], (false, true));
        assert!(adjacent[&edge].0);
    }
    assert_eq!(adjacent.values().filter(|&&(s, h)| s || h).count(), 5);
    assert!(draw(MeshSelection::all(mesh.faces().len()), Some(1025)).len() <= 2 * 1024);
}

#[test]
fn dense_markers_recheck_real_visibility_without_stealing_input_or_replaying_stale_edges() {
    use super::mesh_geometry::{TRIANGLE_TESTS, native_world_mesh, world_mesh};
    use crate::viewport::placement_move::interaction_tests as fixture;
    use std::time::{Duration, Instant};

    let (mut app, _, _) = fixture::app();
    app.world_mut().resource_mut::<SceneEditorState>().orthographic = true;
    let camera = fixture::camera(&app);
    let origin = Vec3::from_array(fixture::record().translation);
    let mut cache = MarkerCache::default();
    let kind = MeshElementKind::Face;
    let cube = Arc::new(world_mesh(&super::tests::record()).unwrap());
    let selected = MeshSelection::single(0);
    assert!(!cache.frame(&cube, camera, kind, None, &selected).edges.is_empty());

    // 相同三个点被大量倾斜三角共用，选中最后一个面必须核对所有邻面，不能按前三个面截断。
    let points = vec![origin, origin + Vec3::X + Vec3::Z, origin + Vec3::Y + Vec3::Z];
    let mesh = Arc::new(native_world_mesh(&[(points, [0, 1, 2].repeat(4096))], Mat4::IDENTITY).unwrap());
    let mut input = MeshEditJobs::default();
    TRIANGLE_TESTS.set(0);
    assert_eq!(input.hover(&mesh, kind, camera, Vec2::ZERO, false), None);
    let input_ticket = input.ticket();
    assert!(cache.frame(&mesh, camera, kind, Some(0), &selected).edges.is_empty());
    let last = MeshSelection::single(4095);
    assert!(cache.frame(&mesh, camera, kind, None, &last).edges.is_empty());
    let deadline = Instant::now() + Duration::from_secs(10);
    while cache.frame(&mesh, camera, kind, None, &last).edges.is_empty() {
        assert!(Instant::now() < deadline);
        std::thread::yield_now();
    }
    assert_eq!(cache.visible.edges.len(), 3);
    assert!(cache.visible.edges.iter().all(|&(_, chosen, hover)| chosen && !hover));
    assert_eq!(input.ticket(), input_ticket);
    let ticket = cache.jobs.ticket();
    assert_eq!(cache.frame(&mesh, camera, kind, None, &last).edges.len(), 3);
    assert_eq!(cache.jobs.ticket(), ticket);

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
    assert_eq!(cache.visible.points, [0, 1, 2]);
    assert_eq!(TRIANGLE_TESTS.get(), 0, "高密度标记的遮挡检测不得回到绘制线程");
    cache.pause();
    assert!(cache.visible.points.is_empty());
}
