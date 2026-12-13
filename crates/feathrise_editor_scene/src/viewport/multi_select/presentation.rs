//! 同一文档画布的框选轮廓、选中计数和对象原点标记。

use super::PlacementSelectionSet;
use crate::authoring::mesh_edit::MeshEditState;
use crate::resources::SceneEditorState;
use crate::ui::asset_preview::DisplayedModel;
use crate::viewport::{
    components::{DocumentCanvas, ViewportHost}, context::{ActiveDocument, ViewportPointer},
    placement_move::PlacementMoveState, selection_outline::selection_color, tool_preview::AuthorToolGizmos,
};
use bevy::{picking::Pickable, prelude::*};
use feathrise_editor_core::EditorSettings;

#[derive(Component)]
pub(crate) struct MultiSelectionRectangle;
#[derive(Component)]
pub(crate) struct MultiSelectionBadge;

pub(crate) fn setup_multi_selection_ui(
    mut commands: Commands,
    assets: Res<AssetServer>,
    viewports: Query<Entity, Added<DocumentCanvas>>,
) {
    for entity in &viewports {
        commands.entity(entity).with_children(|parent| {
            parent.spawn((
                MultiSelectionRectangle,
                Pickable::IGNORE,
                Node {
                    display: Display::None,
                    position_type: PositionType::Absolute,
                    border: UiRect::all(px(1)),
                    ..default()
                },
                BorderColor::default(),
                BackgroundColor::default(),
                ZIndex(30),
            ));
            parent.spawn((
                MultiSelectionBadge,
                Pickable::IGNORE,
                Text::new(""),
                TextFont {
                    font: feathrise_editor_core::editor_font(&assets, crate::ui::scene::FONT_PATH).into(),
                    font_size: 11.0.into(),
                    ..default()
                },
                TextColor(crate::ui::theme::TEXT_PRIMARY),
                Node {
                    display: Display::None,
                    position_type: PositionType::Absolute,
                    left: px(8),
                    bottom: px(8),
                    max_width: percent(90),
                    ..default()
                },
                ZIndex(31),
            ));
        });
    }
}

pub(crate) fn sync_multi_selection_ui(
    editor: Res<SceneEditorState>,
    selection: Res<PlacementSelectionSet>,
    mesh: Res<MeshEditState>,
    settings: Option<Res<EditorSettings>>,
    document: ActiveDocument,
    model: Option<DisplayedModel>,
    mut last_badge: Local<(Option<ViewportHost>, usize, bool)>,
    mut rectangles: Query<(&mut Node, &mut BorderColor, &mut BackgroundColor),
        (With<MultiSelectionRectangle>, Without<MultiSelectionBadge>)>,
    mut badges: Query<(&mut Node, &mut Text), With<MultiSelectionBadge>>,
) {
    let host = document.host().filter(|_| editor.open);
    // 框选范围使用相同的画布归一化坐标，与相机近裁剪面和当前文档格式无关。
    let region = if !mesh.active() {
        selection.gesture.as_ref().filter(|gesture| gesture.dragging && Some(gesture.source.host()) == host)
            .map(|gesture| (gesture.start, gesture.current))
    } else if host.is_some() && mesh.viewport_host() == host { mesh.box_region() } else { None };
    for (mut node, mut border, mut fill) in &mut rectangles {
        node.display = if region.is_some() { Display::Flex } else { Display::None };
        if let Some((start, end)) = region {
            let color = Color::from(selection_color(settings.as_deref()));
            *border = BorderColor::all(color);
            fill.0 = color.with_alpha(0.08);
            let min = start.min(end);
            let max = start.max(end);
            node.left = percent((min.x + 0.5) * 100.0);
            node.top = percent((min.y + 0.5) * 100.0);
            node.width = percent((max.x - min.x) * 100.0);
            node.height = percent((max.y - min.y) * 100.0);
        }
    }
    let count = match host.filter(|_| !mesh.active()) {
        Some(ViewportHost::Scene) => selection.members.len(),
        Some(ViewportHost::Asset) => model.as_ref().map_or(0, |model| model.selected_rows().len()),
        None => 0,
    };
    let badge = (host, count, selection.viewport_eligible());
    for (mut node, mut text) in &mut badges {
        if count > 1 && (node.display == Display::None || badge != *last_badge) {
            let actions = match host {
                Some(ViewportHost::Scene) if selection.viewport_eligible() =>
                    "W/E/R 整组变换 · Ctrl+C/V 跨场景复制粘贴 · Ctrl+D 复制 · Delete 删除",
                Some(ViewportHost::Asset) => "可在树中批量显示或隐藏",
                _ => "可在场景树中批量管理",
            };
            **text = format!("已选 {count} 个对象 · {actions}");
        }
        node.display = if count > 1 { Display::Flex } else { Display::None };
    }
    *last_badge = badge;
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
    let rows = model.as_ref().filter(|_| host == ViewportHost::Asset)
        .map_or(&[][..], DisplayedModel::selected_rows);
    let count = match host {
        ViewportHost::Scene if selection.viewport_eligible() && editor.selected_scene_id == selection.scene_id =>
            selection.members.len(),
        ViewportHost::Asset => rows.len(),
        _ => 0,
    };
    if count < 2 { return; }
    let Some(view) = pointer.current_frame(host) else { return; };
    let color = Color::from(selection_color(settings.as_deref()));
    // 共用实时原点标记的绘制预算。完整 GLB 选集仍由树持有，计数与批量显隐不截断。
    for i in (0..count).rev().take(super::MAX_SELECTED) {
        let position = match host {
            ViewportHost::Scene => movement.group_position(selection.members[i].position),
            ViewportHost::Asset => {
                let Some(point) = model.as_ref().and_then(|model| model.row_position(rows[i], &nodes))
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
