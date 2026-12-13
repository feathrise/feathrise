//! 固定框选轮廓与多选计数；每个普通实例用原点十字标记，不伪造模型包围盒。

use super::PlacementSelectionSet;
use crate::authoring::mesh_edit::MeshEditState;
use crate::resources::SceneEditorState;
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
    mut rectangles: Query<(&mut Node, &mut BorderColor, &mut BackgroundColor),
        (With<MultiSelectionRectangle>, Without<MultiSelectionBadge>)>,
    mut badges: Query<(&mut Node, &mut Text), With<MultiSelectionBadge>>,
) {
    let host = document.host().filter(|_| editor.open);
    let scene = host == Some(ViewportHost::Scene) && !mesh.active();
    // 框选范围使用相同的画布归一化坐标，与相机近裁剪面和当前文档格式无关。
    let region = if scene {
        selection.gesture.as_ref().filter(|gesture| gesture.dragging).map(|gesture| (gesture.start, gesture.current))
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
    for (mut node, mut text) in &mut badges {
        let shown = scene && selection.members.len() > 1;
        node.display = if shown { Display::Flex } else { Display::None };
        if shown && selection.is_changed() {
            let actions = if selection.viewport_eligible() {
                "W/E/R 整组变换 · Ctrl+C/V 跨场景复制粘贴 · Ctrl+D 复制 · Delete 删除"
            } else {
                "可在场景树中批量管理"
            };
            **text = format!("已选 {} 个普通资产 · {actions}", selection.members.len());
        }
    }
}

pub(crate) fn draw_multi_selection(
    editor: Res<SceneEditorState>,
    selection: Res<PlacementSelectionSet>,
    movement: Res<PlacementMoveState>,
    pointer: ViewportPointer,
    settings: Option<Res<EditorSettings>>,
    mut gizmos: Gizmos<AuthorToolGizmos>,
) {
    if !editor.open || selection.members.len() < 2 || !selection.viewport_eligible()
        || editor.selected_scene_id != selection.scene_id
        || pointer.document_host() != Some(ViewportHost::Scene)
    {
        return;
    }
    let Some(view) = pointer.current_frame(ViewportHost::Scene) else { return; };
    let camera = view.camera;
    let color = Color::from(selection_color(settings.as_deref()));
    // 固定最多256个原点，各两条线；不查实体树、Mesh或重新构造选择范围。
    for member in selection.members.iter() {
        let position = movement.group_position(member.position);
        let Some(length) = camera.handle_length(position).map(|length| length * 0.06) else {
            continue;
        };
        gizmos.line(
            position - Vec3::X * length,
            position + Vec3::X * length,
            color,
        );
        gizmos.line(
            position - Vec3::Z * length,
            position + Vec3::Z * length,
            color,
        );
    }
}
