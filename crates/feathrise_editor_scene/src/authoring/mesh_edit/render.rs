//! 元素线框和可见点标记，沿用编辑器的 Gizmo 层、屏幕前景与正式相机投影。

use super::{
    geometry::{WorldMesh, selection_center},
    resources::MeshEditState,
    selection::MeshSelection,
    types::MeshElementKind,
};
use crate::{
    components::SceneEditorViewport,
    resources::{SceneEditorState, SceneEditorViewportState},
    viewport::{
        SceneEditorBrushGizmos,
        placement_move::{MoveCamera, draw_element_transform},
        selection_outline::selection_color,
        tool_preview::{AuthorToolFrame, foreground::Foreground},
    },
};
use bevy::{prelude::*, ui::RelativeCursorPosition};
use feathrise_editor_core::EditorSettings;

/// 拓扑预览使用候选编号，细分可直接显示按当前点／边／面模式映射后的新选择。
pub(super) fn display_selection(
    state: &MeshEditState,
    mesh: &WorldMesh,
) -> (MeshElementKind, MeshSelection, Option<usize>) {
    if let Some(movement) = &state.movement {
        if let Some(selected) = &movement.result_selection {
            return (state.kind, selected.clone(), None);
        }
        if movement.topology.is_some() && movement.visual_mesh.is_some() {
            return (MeshElementKind::Face, mesh.all(MeshElementKind::Face), None);
        }
    }
    (state.kind, state.selected.clone(), state.hover)
}

pub(super) fn draw_elements(
    state: Res<MeshEditState>,
    editor: Res<SceneEditorState>,
    settings: Option<Res<EditorSettings>>,
    viewport: Option<Res<SceneEditorViewportState>>,
    nodes: Query<(&ComputedNode, Option<&RelativeCursorPosition>), With<SceneEditorViewport>>,
    mut gizmos: Gizmos<SceneEditorBrushGizmos>,
    mut tools: ResMut<AuthorToolFrame>,
    mut foreground: ResMut<Foreground>,
) {
    if !editor.open || editor.close_requested || editor.scene_transition_in_progress {
        return;
    }
    if state.target.is_none() {
        return;
    }
    let mesh = state
        .movement
        .as_ref()
        .and_then(|movement| movement.visual_mesh.as_deref())
        .or(state.world_mesh.as_deref());
    #[cfg(test)]
    let fixture_mesh = mesh.is_none().then(|| {
        let record = state.movement.as_ref().map_or(&state.target.as_ref().unwrap().record, |movement| &movement.preview);
        super::geometry::world_mesh(record)
    }).flatten(); // 旧 GPU 夹具直接挂记录，生产走冻结快照。
    #[cfg(test)]
    let mesh = mesh.or(fixture_mesh.as_ref());
    let Some(mesh) = mesh else {
        return;
    };
    let vertices = &mesh.vertices;
    let Ok((node, relative)) = nodes.single() else { return; };
    let Some(camera) = viewport.as_deref().and_then(|viewport| {
        MoveCamera::new(&editor, viewport, node.inverse_scale_factor())
    })
    else {
        return;
    };
    let dim = Color::srgb(0.20, 0.24, 0.29);
    let selected = Color::from(selection_color(settings.as_deref()));
    let hovered = Color::srgb(1.0, 0.81, 0.36);
    let (kind, selected_elements, element_hover) = display_selection(&state, mesh);
    // 大网格保留精确拾取，CPU 标记按固定预算绘制，完整网格边仍由线框着色负责。
    let edge_hover = element_hover.filter(|_| kind == MeshElementKind::Edge);
    let edges = mesh.edges();
    for index in overlay_indices(edges.len(), 1024, edge_hover, &selected_elements, kind == MeshElementKind::Edge) {
        let [a, b] = edges[index];
        if !mesh.visible(camera, (vertices[a] + vertices[b]) * 0.5) {
            continue;
        }
        // 同一条真实边只提交一次；面选择直接决定边色，避免重叠高亮被深度测试丢弃。
        let chosen = kind == MeshElementKind::Edge && selected_elements.contains(index)
            || kind == MeshElementKind::Face
                && mesh.edge_faces(index).any(|face| selected_elements.contains(face));
        let hover = edge_hover == Some(index)
            || (kind == MeshElementKind::Face && element_hover.is_some_and(|face| mesh.edge_faces(index).any(|neighbor| neighbor == face)));
        gizmos.line(
            vertices[a],
            vertices[b],
            if chosen {
                selected
            } else if hover {
                hovered
            } else {
                dim
            },
        );
    }
    if kind == MeshElementKind::Vertex {
        let mut canvas = foreground.canvas(camera.size * camera.inverse_scale);
        for index in overlay_indices(vertices.len(), 512, element_hover, &selected_elements, true) {
            let point = vertices[index];
            if !mesh.visible(camera, point) {
                continue;
            }
            let chosen = selected_elements.contains(index);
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
            canvas.point_marker(camera, point, radius, color, rim, gizmos.config.depth_bias);
        }
    }
    if let Some(selection) = &state.box_selection {
        if let (Some(start), Some(end)) = (selection.start, selection.current) {
            let corners = [
                start,
                Vec2::new(end.x, start.y),
                end,
                Vec2::new(start.x, end.y),
            ];
            // 位于相机近面前方的小平面，不让框线被正在选择的实体遮住。
            let points = corners.map(|corner| camera.ray(corner).map(|ray| ray.get_point(0.01)));
            for side in 0..4 {
                if let (Some(a), Some(b)) = (points[side], points[(side + 1) % 4]) {
                    gizmos.line(a, b, hovered);
                }
            }
        }
        return;
    }
    if state.movement.as_ref().is_some_and(|movement| movement.topology.is_some())
        || !state.tool.transforms_placement()
    {
        return;
    }
    let origin = if let Some(movement) = &state.movement {
        // 移动手柄采用已准备候选的中心，避免渲染重新遍历密集选区。
        movement.visual_origin.or(Some(movement.origin))
    } else if let Some((kind, selected, origin)) = &state.pivot
        && *kind == state.kind && selected.same_storage(&state.selected)
    {
        *origin
    } else if vertices.len() <= super::jobs::IMMEDIATE_VERTICES {
        selection_center(vertices, &mesh.selected_vertices(state.kind, &state.selected))
    } else {
        None
    };
    if let Some(origin) = origin {
        let active = state.movement.as_ref().and_then(|movement| movement.active_handle());
        let pointer = relative.and_then(|cursor| cursor.normalized);
        draw_element_transform(camera, origin, state.transform_handles(), false,
            active.or(state.handle_hover), active, pointer, &mut tools, &mut foreground);
    }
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
