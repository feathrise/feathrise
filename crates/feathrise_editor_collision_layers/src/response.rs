//! 分栏和矩阵共用碰撞响应按钮及同一个浮层。浮层跟随真实按钮，避免撑开表格行。
use super::{
    Action, CollisionCatalog, CollisionLayerId, CollisionResponse, Layout, Panel, TAB,
    PresetWorkspaceState,
    selector::{DismissMenu, Expanded, Menu, ToggleMenu},
    styled_button, view, visible,
};
use feathrise_editor_core::SceneEditorPresetWorkspaceScroll;
use bevy::{
    prelude::*,
    ui::{CalculatedClip, FocusPolicy},
};
use feathrise_editor_ui::{colors, dialog_compact_button_style};

const CHOICES: [CollisionResponse; 3] = [
    CollisionResponse::Block,
    CollisionResponse::Sense,
    CollisionResponse::Ignore,
];
const MENU_WIDTH: f32 = 96.;
const MENU_HEIGHT: f32 = 2. + 8. + 4. + 3. * 22.;

#[derive(Component)]
pub(super) struct Popup;
#[derive(Component)]
pub(super) struct Caption(CollisionLayerId, CollisionLayerId);

fn color(value: CollisionResponse) -> Color {
    match value {
        CollisionResponse::Block => colors::TEXT_ACCENT,
        CollisionResponse::Sense => colors::TEXT_GREEN,
        CollisionResponse::Ignore => colors::TEXT_MUTED,
    }
}

pub(super) fn button(
    parent: &mut ChildSpawnerCommands,
    font: &Handle<Font>,
    from: CollisionLayerId,
    to: CollisionLayerId,
    value: CollisionResponse,
) {
    let mut style = dialog_compact_button_style(false);
    style.node.width = percent(100);
    style.node.max_width = px(116);
    style.node.height = px(26);
    style.text_color = color(value);
    // 使用同一稳定标记定位每对层，重命名后保留规则目标。
    styled_button(
        parent,
        font,
        &format!("{} ▼", value.label()),
        ToggleMenu(Menu::Response(from, to)),
        style,
    )
    .insert((
        Name::new(format!("碰撞关系:{}:{}", from.0, to.0)),
        Caption(from, to),
    ));
}

pub(super) fn mount(parent: &mut ChildSpawnerCommands) {
    parent.spawn((
        Popup,
        Name::new("碰撞响应选项"),
        GlobalZIndex(422),
        FocusPolicy::Block,
        Node {
            display: Display::None,
            position_type: PositionType::Absolute,
            width: px(MENU_WIDTH),
            flex_direction: FlexDirection::Column,
            row_gap: px(2),
            padding: UiRect::all(px(4)),
            border: UiRect::all(px(1)),
            border_radius: BorderRadius::all(px(feathrise_editor_ui::metrics::RADIUS)),
            ..default()
        },
        BackgroundColor(colors::DIALOG_BG),
        BorderColor::all(colors::DIALOG_BORDER),
    ));
}

pub(super) fn captions(
    catalog: Res<CollisionCatalog>,
    buttons: Query<(&Caption, &Children)>,
    mut captions: Query<(&mut Text, &mut TextColor)>,
) {
    if catalog.is_changed() {
        for (pair, children) in &buttons {
            if let Some(child) = children.first()
                && let Ok((mut text, mut tint)) = captions.get_mut(*child)
            {
                let value = catalog.response(pair.0, pair.1);
                text.set_if_neq(Text::new(format!("{} ▼", value.label())));
                tint.set_if_neq(TextColor(color(value)));
            }
        }
    }
}

fn rect(node: &ComputedNode, transform: &UiGlobalTransform) -> Rect {
    Rect::from_center_size(transform.translation, node.size())
}

pub(super) fn present(
    mut commands: Commands,
    mut expanded: ResMut<Expanded>,
    panel: Res<Panel>,
    workspace: Res<PresetWorkspaceState>,
    catalog: Res<CollisionCatalog>,
    server: Res<AssetServer>,
    body: Query<(&ComputedNode, &UiGlobalTransform), With<view::Body>>,
    page: Query<(&ComputedNode, &UiGlobalTransform), With<SceneEditorPresetWorkspaceScroll>>,
    matrix: Query<(&ComputedNode, &UiGlobalTransform), With<feathrise_editor_preset_workspace::collision::MatrixHorizontalScroll>>,
    parents: Query<&ChildOf>,
    triggers: Query<(&ComputedNode, &UiGlobalTransform, Option<&CalculatedClip>), With<ToggleMenu>>,
    mut popup: Query<(Entity, &mut Node), With<Popup>>,
    mut previous: Local<
        Option<(
            Entity,
            CollisionLayerId,
            CollisionLayerId,
            CollisionResponse,
        )>,
    >,
) {
    let Ok((popup, mut node)) = popup.single_mut() else {
        return;
    };
    let placement = expanded.response().and_then(|(from, to, anchor)| {
        if workspace.active_tab != TAB {
            return None;
        }
        let (trigger, transform, clip) = triggers.get(anchor).ok()?;
        if trigger.size().min_element() <= 0. {
            return None;
        }
        let trigger = rect(trigger, transform);
        // 动画等工作页也有文本滚动区。只采用这个按钮实际所属的可见正文。
        let (viewport, transform) = parents
            .iter_ancestors(anchor)
            .find_map(|ancestor| page.get(ancestor).ok())?;
        let viewport = rect(viewport, transform);
        let mut shown = match clip {
            Some(clip) => feathrise_editor_ui::clipped_ui_bounds(clip, trigger)?,
            None => trigger,
        }
        .intersect(viewport);
        if panel.layout == Layout::Matrix {
            let (node, transform) = parents
                .iter_ancestors(anchor)
                .find_map(|ancestor| matrix.get(ancestor).ok())?;
            let mut available = rect(node, transform);
            // 固定行标题盖住横滚到它下方的单元格；菜单只锚定仍露出的区域。
            available.min.x += (super::matrix::LAYER_WIDTH + 1.) / node.inverse_scale_factor();
            shown = shown.intersect(available);
        }
        if shown.width() <= 0. || shown.height() <= 0. {
            return None;
        }
        let (body, transform) = parents
            .iter_ancestors(popup)
            .find_map(|ancestor| body.get(ancestor).ok())?;
        let origin = rect(body, transform).min;
        let inverse = body.inverse_scale_factor();
        let width = MENU_WIDTH / inverse;
        let height = MENU_HEIGHT / inverse;
        let x = shown
            .min
            .x
            .min((viewport.max.x - width).max(viewport.min.x));
        let below = trigger.max.y + 2. / inverse;
        let y = if below + height <= viewport.max.y {
            below
        } else {
            (trigger.min.y - height - 2. / inverse).max(viewport.min.y)
        };
        Some((from, to, (Vec2::new(x, y) - origin) * inverse))
    });
    let Some((from, to, position)) = placement else {
        if node.display != Display::None {
            visible(&mut node, false);
            expanded.close_response();
        } else if expanded
            .response()
            .is_some_and(|(_, _, anchor)| triggers.get(anchor).is_err())
        {
            expanded.close_response();
        }
        return;
    };
    // 表格的横向裁剪只约束单元格，菜单使用共同正文的坐标和可见范围。
    if node.display != Display::Flex || node.left != px(position.x) || node.top != px(position.y) {
        visible(&mut node, true);
        node.left = px(position.x);
        node.top = px(position.y);
    }
    let response = catalog.response(from, to);
    let key = (popup, from, to, response);
    if *previous == Some(key) {
        return;
    }
    *previous = Some(key);
    let font = feathrise_editor_core::editor_font(&server, feathrise_editor_core::FONT_PATH);
    commands
        .entity(popup)
        .despawn_related::<Children>()
        .with_children(|child| {
            for value in CHOICES {
                let mut style = dialog_compact_button_style(value == response);
                style.text_color = color(value);
                styled_button(
                    child,
                    &font,
                    value.label(),
                    Action::Rule(from, to, value),
                    style,
                )
                .insert(DismissMenu);
            }
        });
}
