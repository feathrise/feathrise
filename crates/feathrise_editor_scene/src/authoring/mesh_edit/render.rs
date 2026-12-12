//! 元素线框和可见点标记，沿用编辑器的 Gizmo 层、屏幕前景与正式相机投影。

use super::{
    geometry::{WorldMesh, selection_center},
    resources::MeshEditState,
    selection::MeshSelection,
    types::{EditTarget, MeshElementKind},
};
use crate::{
    components::SceneEditorViewport,
    resources::{SceneEditorState, SceneEditorViewportState},
    viewport::{
        SceneEditorBrushGizmos,
        components::ViewportHost,
        context::ViewportPointer,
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
            let kind = if matches!(movement.topology, Some(super::types::TopologyOperation::Knife)) {
                MeshElementKind::Face
            } else { state.kind };
            return (kind, selected.clone(), None);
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
    pointer: ViewportPointer,
    preview: Option<Res<crate::ui::asset_preview::AssetPreviewState>>,
    morph: Option<Res<crate::ui::asset_preview::morph_author::Tool>>,
    scene_projection: Option<Res<crate::ui::scene_source_glb::SceneProjection>>,
    mut gizmos: Gizmos<SceneEditorBrushGizmos>,
    mut asset_gizmos: Gizmos<crate::ui::asset_preview::gltf_tree::MeshSelectionGizmos>,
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
        let record = state.movement.as_ref().and_then(|movement| movement.preview.scene().ok())
            .or_else(|| state.target.as_ref().and_then(|target| target.scene()).map(|target| &target.record))?;
        super::geometry::world_mesh(record)
    }).flatten(); // 旧 GPU 夹具直接挂记录，生产走冻结快照。
    #[cfg(test)]
    let mesh = mesh.or(fixture_mesh.as_ref());
    let Some(mesh) = mesh else {
        return;
    };
    let vertices = &mesh.vertices;
    let asset = matches!(state.target.as_ref(), Some(EditTarget::Native(target))
        if matches!(&target.origin, super::native_source::NativeOrigin::Asset { .. }));
    if asset && let Some(candidate) = state.native_surface_candidate() {
        // 已算出的点线面不能先于对应表面显示，避免快速拖动期间标记落在旧几何上。
        let shown = preview.as_deref().is_some_and(|preview|
            preview.displayed_gesture_matches(&candidate.document, candidate.node,
                candidate.entity, candidate.world, candidate.ticket));
        let unchanged = preview.as_deref().and_then(|preview| preview.gesture_status(&candidate.document,
            candidate.node, candidate.entity, candidate.world, candidate.ticket)).is_some_and(|status|
                matches!(status, feathrise_editor_animation_model::media::ModelGestureStatus::Unchanged));
        if !shown && !unchanged { return; }
    }
    if let Some(candidate) = state.native_scene_surface_candidate() {
        // 场景内使用同一手势回执，避免点线面领先于仍在准备的实际表面。
        let displayed = scene_projection.as_deref().and_then(|projection|
            projection.gesture_status(&candidate.entry(), candidate.ticket)).is_some_and(|status|
                matches!(status, feathrise_editor_animation_model::media::ModelGestureStatus::Visible
                    | feathrise_editor_animation_model::media::ModelGestureStatus::Unchanged));
        if !displayed { return; }
    }
    let (camera, cursor, depth_bias) = if asset {
        let Some(frame) = pointer.current_frame(ViewportHost::Asset) else { return; };
        foreground.set_host(ViewportHost::Asset);
        tools.set_host(ViewportHost::Asset);
        (frame.camera, frame.cursor, asset_gizmos.config.depth_bias)
    } else {
        let Ok((node, relative)) = nodes.single() else { return; };
        let Some(camera) = viewport.as_deref().and_then(|viewport| MoveCamera::new(&editor, viewport, node.inverse_scale_factor())) else { return; };
        (camera, relative.and_then(|cursor| cursor.normalized), gizmos.config.depth_bias)
    };
    let dim = Color::srgb(0.20, 0.24, 0.29);
    let selected = Color::from(selection_color(settings.as_deref()));
    let hovered = Color::srgb(1.0, 0.81, 0.36);
    let (kind, selected_elements, element_hover) = display_selection(&state, mesh);
    // 大网格保留精确拾取，CPU 标记按固定预算绘制，完整网格边仍由线框着色负责。
    let morph_offset = morph.as_deref().and_then(|tool| tool.world_offset(&state));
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
        let color = if chosen {
                selected
            } else if hover {
                hovered
            } else {
                dim
            };
        if chosen && let Some(delta) = morph_offset {
            for point in [vertices[a], vertices[b]] {
                asset_gizmos.line(point, point + delta, selected);
            }
            asset_gizmos.line(vertices[a] + delta, vertices[b] + delta, Color::WHITE);
        }
        if asset { asset_gizmos.line(vertices[a], vertices[b], color); }
        else { gizmos.line(vertices[a], vertices[b], color); }
    }
    if kind == MeshElementKind::Vertex {
        let mut canvas = foreground.canvas(camera.size * camera.inverse_scale);
        for index in overlay_indices(vertices.len(), 512, element_hover, &selected_elements, true) {
            let point = vertices[index];
            if !mesh.visible(camera, point) {
                continue;
            }
            let chosen = selected_elements.contains(index);
            if chosen && let Some(delta) = morph_offset {
                asset_gizmos.line(point, point + delta, Color::WHITE);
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
                    if asset { asset_gizmos.line(a, b, hovered); }
                    else { gizmos.line(a, b, hovered); }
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
        draw_element_transform(camera, origin, state.transform_handles(), false,
            active.or(state.handle_hover), active, cursor, &mut tools, &mut foreground);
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
