//! 元素线框和可见点标记，沿用编辑器的 Gizmo 层、屏幕前景与正式相机投影。

use super::{
    geometry::{WorldMesh, selection_center},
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

pub(super) fn install(app: &mut App) {
    // 场景和源模型都在可见性传播前采用网格候选，点线面与手柄须读取同帧的显示回执。
    app.add_systems(PostUpdate, draw_elements
        .after(VisibilitySystems::VisibilityPropagate)
        .before(tool_preview::configure_host));
}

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

fn draw_elements(
    state: Res<MeshEditState>,
    editor: Res<SceneEditorState>,
    settings: Option<Res<EditorSettings>>,
    pointer: ViewportPointer,
    preview: Option<Res<crate::ui::asset_preview::AssetPreviewState>>,
    morph: Option<Res<crate::ui::asset_preview::morph_author::Tool>>,
    scene_projection: Option<Res<crate::ui::scene_source_glb::SceneProjection>>,
    mut gizmos: Gizmos<AuthorToolGizmos>,
    mut tools: ResMut<AuthorToolFrame>,
    mut foreground: ResMut<Foreground>,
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
    if let Some(candidate) = state.native_surface_candidate() {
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
    // 点、边、面和手柄读取同一帧视图。宿主只决定渲染层，不改变线宽、颜色或深度偏移。
    let Some(frame) = pointer.current_frame(host) else { return; };
    let (camera, cursor, depth_bias) = (frame.camera, frame.cursor, gizmos.config.depth_bias);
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
                gizmos.line(point, point + delta, selected);
            }
            gizmos.line(vertices[a] + delta, vertices[b] + delta, Color::WHITE);
        }
        gizmos.line(vertices[a], vertices[b], color);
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
        draw_element_transform(camera, origin, Mat3::IDENTITY, state.transform_handles(),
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
