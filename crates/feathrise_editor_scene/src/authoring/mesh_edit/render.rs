//! 元素线框和可见点标记，沿用编辑器的 Gizmo 层、屏幕前景与正式相机投影。

use super::{
    mesh_geometry::WorldMesh,
    resources::MeshEditState,
    selection::MeshSelection,
    types::MeshElementKind,
};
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
use std::collections::HashMap;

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
    file_projection: Option<Res<crate::ui::asset_preview::surface_projection::SurfaceProjection>>,
    morph: Option<Res<crate::ui::asset_preview::morph_author::Tool>>,
    scene_projection: Option<Res<crate::ui::scene_source_glb::SceneProjection>>,
    mut gizmos: Gizmos<AuthorToolGizmos>,
    mut tools: ResMut<AuthorToolFrame>,
    mut foreground: ResMut<Foreground>,
    mut face_edges: Local<HashMap<[usize; 2], bool>>,
) {
    if !editor.open || editor.close_requested || editor.scene_transition_in_progress {
        return;
    }
    let Some(host) = state.viewport_host() else { return; };
    if pointer.document_host() != Some(host) { return; }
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
        return;
    }
    let mesh = state
        .movement
        .as_ref()
        .and_then(|movement| movement.visual_mesh.as_deref())
        .or(state.world_mesh.as_deref());
    let Some(mesh) = mesh else {
        return;
    };
    let vertices = &mesh.vertices;
    // 点线面不能早于同一手势的表面，临时位置允许显示但不能提交。
    if state.gesture(file_projection.as_deref(), scene_projection.as_deref())
        .is_some_and(|gesture| !gesture.displayed()) { return; }
    // 点、边、面和手柄读取同一帧视图。宿主只决定渲染层，不改变线宽、颜色或深度偏移。
    let Some(frame) = pointer.current_frame(host) else { return; };
    let (camera, cursor, depth_bias) = (frame.camera, frame.cursor, gizmos.config.depth_bias);
    let dim = Color::srgb(0.20, 0.24, 0.29);
    let selected = Color::from(selection_color(settings.as_deref()));
    let hovered = Color::srgb(1.0, 0.81, 0.36);
    let (kind, selected_elements) = state.display_selection();
    let element_hover = if state.moving() { None } else { state.hover };
    // 大网格保留精确拾取，CPU 标记按固定预算绘制，完整网格边仍由线框着色负责。
    let morph_offset = morph.as_deref().and_then(|tool| tool.world_offset(&state));
    overlay_edges(mesh, kind, element_hover, selected_elements, &mut face_edges, |[a, b], chosen, hover| {
        if !mesh.visible(camera, (vertices[a] + vertices[b]) * 0.5) {
            return;
        }
        let color = if chosen { selected } else if hover { hovered } else { dim };
        if chosen && let Some(delta) = morph_offset {
            for point in [vertices[a], vertices[b]] {
                gizmos.line(point, point + delta, selected);
            }
            gizmos.line(vertices[a] + delta, vertices[b] + delta, Color::WHITE);
        }
        gizmos.line(vertices[a], vertices[b], color);
    });
    if kind == MeshElementKind::Vertex {
        let mut canvas = foreground.canvas(camera.size * camera.inverse_scale);
        for index in overlay_indices(vertices.len(), 512, element_hover, selected_elements, true) {
            let point = vertices[index];
            if !mesh.visible(camera, point) {
                continue;
            }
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
    if state.movement.as_ref().is_some_and(|movement| movement.topology.is_some())
        || !state.tool.transforms_placement()
    {
        return;
    }
    let origin = if let Some(movement) = &state.movement {
        // 移动手柄采用已准备候选的中心，避免渲染重新遍历密集选区。
        movement.visual_origin.or(Some(movement.origin))
    } else {
        state.cached_origin(mesh)
    };
    if let Some(origin) = origin {
        let active = state.movement.as_ref().and_then(|movement| movement.active_handle());
        draw_element_transform(camera, origin, Mat3::IDENTITY, state.transform_handles(),
            active.or(state.handle_hover), active, cursor, &mut tools, &mut foreground);
    }
}

/// 密集网格的等距抽样可能漏掉一个面的所有边。优先补齐悬停面和小选区的真实多边形边界，
/// 沿用边模式的补画预算，按无向端点去重，不在每帧扫描整张网格或整个大选区。
fn overlay_edges(
    mesh: &WorldMesh, kind: MeshElementKind, hover: Option<usize>, selected: &MeshSelection,
    extra: &mut HashMap<[usize; 2], bool>, mut draw: impl FnMut([usize; 2], bool, bool),
) {
    const BUDGET: usize = 1024;
    let edges = mesh.edges();
    if kind == MeshElementKind::Face && edges.len() > BUDGET {
        for id in hover.into_iter().chain(selected.iter().take(BUDGET)) {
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
        let edge = edges[index];
        // 抽中的边按所有邻面决定颜色，补画时跳过，避免深度测试吞掉重叠高亮。
        if !extra.is_empty() { extra.remove(&edge); }
        let chosen = kind == MeshElementKind::Edge && selected.contains(index)
            || kind == MeshElementKind::Face && mesh.edge_faces(index).any(|face| selected.contains(face));
        let hovered = edge_hover == Some(index)
            || kind == MeshElementKind::Face && hover.is_some_and(|face| mesh.edge_faces(index).any(|id| id == face));
        draw(edge, chosen, hovered);
    }
    for (edge, chosen) in extra.drain() { draw(edge, chosen, !chosen); }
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
    let mut extra = HashMap::new();
    let mut draw = |selected, hover| {
        let mut output = HashMap::new();
        overlay_edges(&mesh, MeshElementKind::Face, hover, &selected, &mut extra, |edge, chosen, hovered| {
            assert!(output.insert(edge, (chosen, hovered)).is_none(), "重复绘制 {edge:?}");
        });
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
