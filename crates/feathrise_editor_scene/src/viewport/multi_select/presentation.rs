//! 同一文档画布的框选轮廓、选中计数和对象原点标记。

use super::PlacementSelectionSet;
use crate::authoring::mesh_edit::MeshEditState;
use crate::resources::SceneEditorState;
use crate::ui::asset_preview::DisplayedModel;
use crate::viewport::{
    components::ViewportHost, context::{ActiveDocument, ViewportPointer},
    placement_move::PlacementMoveState, selection_outline::selection_color, tool_preview::AuthorToolGizmos,
};
use bevy::prelude::*;
use feathrise_editor_scene_model::selection::multi::SelectionPresentation;
use feathrise_editor_core::EditorSettings;

pub(crate) fn sync_multi_selection_ui(
    editor: Res<SceneEditorState>, selection: Res<PlacementSelectionSet>, mesh: Res<MeshEditState>,
    document: ActiveDocument, model: Option<DisplayedModel>, mut target: ResMut<SelectionPresentation>,
) {
    let host = document.host().filter(|_| editor.open);
    // 框选范围使用相同的画布归一化坐标，与相机近裁剪面和当前文档格式无关。
    let region = if !mesh.active() {
        selection.gesture.as_ref().filter(|gesture| gesture.dragging && Some(gesture.source.host()) == host)
            .map(|gesture| (gesture.start, gesture.current))
    } else if host.is_some() && mesh.viewport_host() == host { mesh.box_region() } else { None };
    // 文件全选包含折叠行和非对象资源，只有原始行选区能使用树的批量显隐。
    let (count, eligible) = match host.filter(|_| !mesh.active()) {
        Some(ViewportHost::Scene) => (selection.members.len(), selection.viewport_eligible()),
        Some(ViewportHost::Asset) => model.as_ref().map_or((0, false), |m| (m.selection_count(), m.selected_rows().len() > 1)),
        None => (0, false),
    };
    target.set_if_neq(SelectionPresentation { host, region, count, eligible });
}

pub(crate) fn draw_multi_selection(
    editor: Res<SceneEditorState>,
    selection: Res<PlacementSelectionSet>,
    movement: Res<PlacementMoveState>,
    pointer: ViewportPointer,
    settings: Option<Res<EditorSettings>>,
    model: Option<DisplayedModel>,
    mesh: Option<Res<MeshEditState>>,
    nodes: Query<(&GlobalTransform, &InheritedVisibility)>,
    mut gizmos: Gizmos<AuthorToolGizmos>,
) {
    if !editor.open || mesh.is_some_and(|state| state.active()) { return; }
    let Some(host) = pointer.document_host() else { return; };
    let count = match host {
        ViewportHost::Scene if selection.viewport_eligible() && editor.selected_scene_id == selection.scene_id =>
            selection.members.len(),
        ViewportHost::Asset => model.as_ref().map_or(0, DisplayedModel::selection_count),
        _ => 0,
    };
    if count < 2 { return; }
    let Some(view) = pointer.current_frame(host) else { return; };
    let color = Color::from(selection_color(settings.as_deref()));
    let mut rows = model.as_ref().into_iter().flat_map(DisplayedModel::marker_rows);
    // 共用实时原点标记的绘制预算。完整 GLB 选集仍由树持有，计数与批量显隐不截断。
    for i in (0..count).rev().take(super::MAX_SELECTED) {
        let position = match host {
            ViewportHost::Scene => movement.group_position(selection.members[i].position),
            ViewportHost::Asset => {
                let Some(point) = rows.next().flatten().and_then(|raw| model.as_ref()?.row_position(raw, &nodes))
                    else { continue; };
                point
            }
        };
        let Some(length) = view.camera.handle_length(position).map(|length| length * 0.06) else { continue; };
        for axis in [Vec3::X, Vec3::Z] {
            gizmos.line(position - axis * length, position + axis * length, color);
        }
    }
}
