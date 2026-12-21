//! 工程碰撞关系的矩阵呈现。行列对应同一组层，每对关系只在上三角编辑一次。

use super::{Action, button, response, view, visible};
use feathrise_editor_domain_api::scene_interaction::DomainHorizontalScroll;
use bevy::{
    prelude::*,
    ui::{
        MaxTrackSizingFunction, MinTrackSizingFunction, RelativeCursorPosition, UiSystems,
        UiTransform,
    },
};
use feathrise_editor_ui::{colors, dialog_button_style};
use feathrise_scene_content::{CollisionCatalog, CollisionLayerId};

pub(super) const LAYER_WIDTH: f32 = 134.0;
const RESPONSE_WIDTH: f32 = 84.0;

use feathrise_editor_preset_workspace::collision::MatrixHorizontalScroll;

#[derive(Component)]
struct PinnedAxis;

#[derive(Component)]
struct ScrollCue;

pub(super) fn install(app: &mut App) {
    app.add_systems(PostUpdate, pin_axis.before(UiSystems::Layout));
}

fn pin_axis(
    viewports: Query<(Ref<ScrollPosition>, Ref<ComputedNode>), With<MatrixHorizontalScroll>>,
    added: Query<(), Added<PinnedAxis>>,
    mut axis: Query<&mut UiTransform, With<PinnedAxis>>,
    mut cues: Query<&mut Node, With<ScrollCue>>,
) {
    let Ok((scroll, node)) = viewports.single() else {
        return;
    };
    if !scroll.is_changed() && !node.is_changed() && added.is_empty() {
        return;
    }
    // 横滚时只抵消左轴的变换，表格仍使用同一套列宽和行高。
    let maximum = ((node.content_size().x - node.size().x) * node.inverse_scale_factor()).max(0.0);
    for mut cue in &mut cues {
        visible(&mut cue, maximum > 0.5);
    }
    let offset = px(scroll.x.clamp(0.0, maximum));
    for mut transform in &mut axis {
        if transform.translation.x != offset {
            transform.translation.x = offset;
        }
    }
}

pub(super) fn scroll_cue(font: &Handle<Font>) -> impl Bundle {
    (
        ScrollCue,
        Node {
            display: Display::None,
            ..default()
        },
        view::label(font, "Shift + 滚轮横向查看", 12., colors::TEXT_MUTED),
    )
}

/// 保留外层滚动位置。配置或选层变化只重建内部网格。
pub(super) fn viewport() -> impl Bundle {
    (
        Name::new("碰撞关系矩阵滚动区"),
        MatrixHorizontalScroll,
        DomainHorizontalScroll,
        RelativeCursorPosition::default(),
        ScrollPosition::default(), feathrise_editor_ui::EditorScrollArea,
        Node {
            width: percent(100),
            min_width: px(0),
            flex_shrink: 0.0,
            overflow: Overflow::scroll_x(),
            ..default()
        },
    )
}

fn cell(fill: Color) -> (Node, BackgroundColor, BorderColor, Pickable) {
    (
        Node {
            min_width: px(0),
            min_height: px(34),
            padding: UiRect::axes(px(4), px(2)),
            align_items: AlignItems::Center,
            justify_content: JustifyContent::Center,
            border: UiRect {
                right: px(1),
                bottom: px(1),
                ..UiRect::ZERO
            },
            ..default()
        },
        BackgroundColor(fill),
        BorderColor::all(colors::COPPER_BORDER_WEAK),
        Pickable::IGNORE,
    )
}

fn axis_cell() -> impl Bundle {
    let (node, fill, border, _) = cell(colors::PANEL_BG_SECTION);
    (
        node,
        fill,
        border,
        // 固定轴覆盖滚到下方的响应按钮，点击边缘也要保留同样的遮挡。
        Pickable {
            should_block_lower: true,
            is_hoverable: false,
        },
        PinnedAxis,
        UiTransform::IDENTITY,
        ZIndex(1),
    )
}

pub(super) fn spawn(
    parent: &mut ChildSpawnerCommands,
    font: &Handle<Font>,
    catalog: &CollisionCatalog,
    selected: CollisionLayerId,
) {
    let layers = &catalog.layers;
    if layers.is_empty() {
        return;
    }
    // 同层关系在对角线上。层数由物理位约束，最多绘制 528 个关系控件。
    let width = LAYER_WIDTH + RESPONSE_WIDTH * layers.len() as f32 + 1.0;
    parent
        .spawn((
            Name::new("碰撞关系矩阵"),
            Node {
                display: Display::Grid,
                width: percent(100),
                min_width: px(width),
                flex_shrink: 0.0,
                grid_template_columns: vec![
                    RepeatedGridTrack::px(1, LAYER_WIDTH),
                    RepeatedGridTrack::minmax(
                        layers.len() as u16,
                        MinTrackSizingFunction::Px(RESPONSE_WIDTH),
                        MaxTrackSizingFunction::Fraction(1.0),
                    ),
                ],
                border: UiRect {
                    top: px(1),
                    left: px(1),
                    ..UiRect::ZERO
                },
                ..default()
            },
            BorderColor::all(colors::COPPER_BORDER_WEAK),
        ))
        .with_children(|grid| {
            grid.spawn(axis_cell())
                .with_child(view::text(font, "碰撞层"));
            for target in layers {
                let selected_axis = target.id == selected;
                let fill = if selected_axis {
                    colors::SELECT_BG
                } else {
                    colors::PANEL_BG_SECTION
                };
                grid.spawn(cell(fill))
                    .with_child(view::text(font, &target.name));
            }

            for (row, source) in layers.iter().enumerate() {
                let selected_row = source.id == selected;
                grid.spawn(axis_cell()).with_children(|axis| {
                    let label = if selected_row {
                        format!("✓ {}", source.name)
                    } else {
                        source.name.clone()
                    };
                    let style = dialog_button_style(selected_row);
                    button(axis, font, &label, Action::Select(source.id)).insert((
                        Node {
                            width: percent(100),
                            min_width: px(0),
                            height: Val::Auto,
                            min_height: px(26),
                            padding: UiRect::axes(px(5), px(2)),
                            justify_content: JustifyContent::Start,
                            ..style.node
                        },
                        style.colors,
                        BackgroundColor(style.colors.normal),
                    ));
                });
                if row > 0 {
                    // 下三角只占位。同一行用一个跨列节点，避免为重复关系创建控件。
                    let (mut node, fill, border, pickable) = cell(colors::PANEL_BG_STRONG);
                    node.grid_column = GridPlacement::span(row as u16);
                    grid.spawn((node, fill, border, pickable));
                }
                for target in &layers[row..] {
                    let fill = if selected_row || target.id == selected {
                        colors::TAB_ACTIVE_BG
                    } else {
                        colors::PANEL_BG
                    };
                    grid.spawn(cell(fill)).with_children(|cell| {
                        response::button(
                            cell,
                            font,
                            source.id,
                            target.id,
                            catalog.response(source.id, target.id),
                        );
                    });
                }
            }
        });
}
