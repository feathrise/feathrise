//! 属性表单固定挂在检查器，交互页负责新建和放置。
use crate::resources::SceneCursorHit;
use super::components::*;
use crate::ui::{scene::FONT_PATH, theme as colors};
use bevy::{prelude::*, text::{FontSourceTemplate, LineHeight}};
use feathrise_editor_ui::{UiInteraction, metrics as ui_metrics};

fn action_node() -> Node {
    Node {
        width: percent(100),
        min_width: px(0),
        height: px(26),
        padding: UiRect::horizontal(px(3)),
        border: UiRect::all(px(1)),
        border_radius: BorderRadius::all(px(3)),
        align_items: AlignItems::Center,
        justify_content: JustifyContent::Center,
        flex_shrink: 0.0,
        ..default()
    }
}

fn action_button(label: &'static str, action: Action) -> impl Scene {
    bsn! {
        ~{action} ~{action_node()} ~{UiInteraction::None}
        BackgroundColor(colors::BUTTON_DEV_SMALL_NORMAL) BorderColor::all(colors::COPPER_BORDER_WEAK)
        Children [@label_text(label, ui_metrics::FONT_CONTROL, colors::TEXT_PRIMARY)]
    }
}

fn label_text(label: &'static str, size: f32, color: Color) -> impl Scene {
    bsn! { Text(label) @feathrise_editor_ui::localization::label_scene(label)
        TextFont { font: FontSourceTemplate::Handle(feathrise_editor_core::editor_font_template(FONT_PATH)), font_size: px(size) }
        TextColor(color) Pickable::IGNORE }
}

fn action_pair(first: (&'static str, Action), second: (&'static str, Action)) -> impl Scene {
    bsn! {
        Node { width: percent(100), min_width: px(0), column_gap: px(3), flex_shrink: 0.0 }
        Children [
            @action_button(first.0, first.1) Node { flex_basis: px(0), flex_grow: 1.0 }--
            @action_button(second.0, second.1) Node { flex_basis: px(0), flex_grow: 1.0 }
        ]
    }
}

pub(crate) fn creation_controls() -> impl Scene {
    bsn! {
        Node { width: percent(100), min_width: px(0), flex_direction: FlexDirection::Column, row_gap: px(4), flex_shrink: 0.0 }
        Children [
            @action_button("新建空气墙", Action::Create) ~{WallControls::Create}--
            @action_button("完成空气墙", Action::Finish) ~{WallControls::Finish}
            Node { display: Display::None }--
            @action_button("放置所选空气墙", Action::PlaceExisting) ~{WallControls::PlaceExisting}
            Node { display: Display::None }
        ]
    }
}

pub(crate) fn properties() -> impl Scene {
    bsn! {
        ~{crate::ui::scene_inspector::SelectedToolProperties::new(crate::ui::scene_inspector::SelectedToolPropertiesKind::Boundary)}
        Node { display: Display::None, width: percent(100), min_width: px(0), flex_direction: FlexDirection::Column, row_gap: px(4), flex_shrink: 0.0 }
        Children [
            @label_text("名称", ui_metrics::FONT_HINT, colors::TEXT_MUTED)--
            WallPanelSlot Node { width: percent(100), min_width: px(0), flex_direction: FlexDirection::Column, row_gap: px(3), flex_shrink: 0.0 }--
            @action_button("应用名称", Action::Rename)--
            @action_pair(("复制所选", Action::Copy), ("删除所选", Action::Delete))--
            @action_pair(("切换碰撞", Action::Enabled), ("切换辅助线", Action::Visible))--
            @action_button("切换闭合", Action::ToggleClosed) ~{WallControls::ToggleClosed}
                Node { display: Display::None }--
            crate::components::SceneEditorBoundaryText Text("")
                TextFont { font: FontSourceTemplate::Handle(feathrise_editor_core::editor_font_template(FONT_PATH)), font_size: px(ui_metrics::FONT_HINT) }
                TextColor(colors::TEXT_MUTED) TextLayout { linebreak: LineBreak::AnyCharacter }--
            crate::authoring::BoundaryThicknessInputSlot
                Node { width: percent(100), min_width: px(0), flex_direction: FlexDirection::Column, row_gap: px(3), flex_shrink: 0.0 }
        ]
    }
}

pub(super) fn setup(
    mut commands: Commands,
    assets: Res<AssetServer>,
    slots: Query<Entity, Added<WallPanelSlot>>,
) {
    let font = feathrise_editor_core::editor_font(&assets, FONT_PATH);
    for slot in &slots {
        commands.entity(slot).with_child((
            WallName,
            UiInteraction::None,
            crate::ui::text_input::single_line_input("", 64),
            crate::ui::text_input::EditorTextInput,
            TextFont { font: font.clone().into(), font_size: px(ui_metrics::FONT_CONTROL).into(), ..default() },
            TextColor(colors::TEXT_PRIMARY),
            TextLayout::no_wrap(),
            LineHeight::Px(14.0),
            Node {
                // EditableText 是输入根，左右裁切只影响文字，焦点仍归官方输入系统。
                padding: UiRect::all(px(5)),
                overflow: Overflow::clip_x(),
                ..action_node()
            },
            BackgroundColor(colors::INPUT_BG),
            BorderColor::all(colors::INPUT_BORDER),
        ));
    }
}

#[derive(Component)]
pub(super) struct PlacementHint;

pub(super) fn setup_hint(
    mut commands: Commands,
    assets: Res<AssetServer>,
    views: Query<Entity, Added<crate::components::SceneEditorViewport>>,
) {
    for view in &views {
        commands.entity(view).with_child((
            PlacementHint,
            Text::new(""),
            TextFont {
                font: feathrise_editor_core::editor_font(&assets, crate::ui::scene::FONT_PATH)
                    .into(),
                font_size: px(13).into(),
                ..default()
            },
            TextColor(colors::TEXT_PRIMARY),
            BackgroundColor(colors::PANEL_BG_STRONG),
            Pickable::IGNORE,
            ZIndex(3),
            Node {
                display: Display::None,
                position_type: PositionType::Absolute,
                padding: UiRect::axes(px(6), px(3)),
                ..default()
            },
        ));
    }
}

pub(super) fn sync_hint(
    edit: Option<Res<crate::authoring::BoundaryEditState>>,
    cursor_hit: Res<SceneCursorHit>,
    canvas: Query<
        (&bevy::ui::RelativeCursorPosition, &ComputedNode),
        With<crate::components::SceneEditorViewport>,
    >,
    mut hints: Query<(&mut Node, &mut Text), With<PlacementHint>>,
) {
    let Ok((mut node, mut text)) = hints.single_mut() else {
        return;
    };
    let cursor = canvas
        .single()
        .ok()
        .filter(|(c, _)| c.cursor_over())
        .and_then(|(c, n)| {
            Some((
                c.normalized? + Vec2::splat(0.5),
                n.size() * n.inverse_scale_factor(),
            ))
        });
    if let (Some((cursor, size)), Some(sketch)) =
        (cursor, edit.as_deref().and_then(|e| e.sketch.as_ref()))
    {
        let help = if cursor_hit.cursor_world.is_none() { "请指向地面 · Esc 取消" }
            else { sketch.hint() };
        if text.as_str() != help {
            **text = help.into();
        }
        let pos = cursor * size + Vec2::splat(14.);
        node.left = px(pos.x.min((size.x - 210.).max(0.)));
        node.top = px(pos.y.min((size.y - 30.).max(0.)));
        node.display = Display::Flex;
    } else if node.display != Display::None {
        node.display = Display::None;
    }
}
