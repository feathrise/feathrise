//! 三维工作台的公共高亮配色，菜单锚定到顶部工具栏并沿用编辑器全局偏好。

use super::scene::{control_surface, control_text};
use crate::{
    SceneEditorSystemSet,
    components::SceneEditorRoot,
    ui::{menu_style, scene::FONT_PATH, theme as colors},
    viewport::{
        components::ViewportHost, context::Views, navigation::NavigationGate,
        selection_outline::outline_color,
    },
    workbench::WorkbenchFloatingPanel,
};
use bevy::{prelude::*, ui::{CalculatedClip, FocusPolicy, RelativeCursorPosition}};
use feathrise_editor_core::{EditorSelectionColor, EditorSettings};
use feathrise_editor_ui::{
    ButtonColors, EditorButtonClick, EditorNoButtonBackground, InteractionButton, UiInteraction,
    clipped_ui_bounds, metrics,
};

const OPTIONS: [(EditorSelectionColor, &str); 6] = [
    (EditorSelectionColor::Orange, "亮橙"),
    (EditorSelectionColor::Yellow, "金黄"),
    (EditorSelectionColor::Green, "亮绿"),
    (EditorSelectionColor::Cyan, "青色"),
    (EditorSelectionColor::Violet, "亮紫"),
    (EditorSelectionColor::White, "白色"),
];

#[derive(Component, Clone, Copy, Default)]
enum PaletteAction {
    #[default]
    Toggle,
    Choose(EditorSelectionColor),
    Dismiss,
}

#[derive(Component, Clone, Copy, Default)]
struct CurrentSwatch;

#[derive(Component)]
struct Backdrop;

#[derive(Component)]
struct Options;

#[derive(Resource, Default)]
struct Palette {
    anchor: Option<(Entity, ViewportHost)>,
}

pub(super) fn install(app: &mut App) {
    app.init_resource::<Palette>()
        .add_systems(Update, handle.in_set(SceneEditorSystemSet::Input)
            .after(feathrise_editor_ui::update_editor_button_clicks)
            .after(crate::ui::asset_preview::AssetPreviewInputSet)
            .before(crate::authoring::mesh_edit::MeshEditInput))
        .add_systems(Update, (mount, present).in_set(SceneEditorSystemSet::Presentation));
}

pub(super) fn trigger(host: ViewportHost) -> impl Scene {
    let palette = ButtonColors::new(
        colors::BUTTON_DEV_SMALL_NORMAL,
        colors::BUTTON_DEV_SMALL_HOVERED,
        colors::BUTTON_DEV_SMALL_PRESSED,
    );
    let swatch = Node { margin: UiRect::right(px(5)), ..swatch_node() };
    let initial_color = BackgroundColor(swatch_color(EditorSelectionColor::default()));
    bsn! {
        @control_surface()
        PaletteAction::Toggle ~{host}
        ~{Name::new("选中颜色")}
        ~{palette}
        Children [
            CurrentSwatch ~{swatch} ~{initial_color} Pickable::IGNORE
            ~{BorderColor::all(colors::COPPER_BORDER_WEAK)}--
            @control_text("选中颜色", metrics::FONT_CONTROL) Pickable::IGNORE--
            @control_text("▼", metrics::FONT_HINT) Node { margin: UiRect::left(px(5)) } Pickable::IGNORE
        ]
    }
}

fn swatch_node() -> Node {
    Node {
        width: px(12), height: px(12), flex_shrink: 0.0,
        border: UiRect::all(px(1)), border_radius: BorderRadius::all(px(2)),
        ..default()
    }
}

fn swatch_color(color: EditorSelectionColor) -> Color {
    let color = outline_color(color);
    Color::linear_rgb(color.red.min(1.0), color.green.min(1.0), color.blue.min(1.0))
}

fn mount(mut commands: Commands, roots: Query<Entity, Added<SceneEditorRoot>>, assets: Option<Res<AssetServer>>) {
    if roots.is_empty() { return; }
    let Some(assets) = assets else { return; };
    let font = feathrise_editor_core::editor_font(&assets, FONT_PATH);
    for root in &roots {
        commands.entity(root).with_children(|parent| {
            // 挂在工作台根下，菜单可覆盖画布，工具栏滚动只裁切按钮本身。
            parent.spawn((
                Backdrop, PaletteAction::Dismiss, InteractionButton, WorkbenchFloatingPanel,
                EditorNoButtonBackground, // 空白处仍接收关闭点击，悬停时不让主题为整个工作台绘制按钮底色。
                GlobalZIndex(429), FocusPolicy::Block,
                Node { display: Display::None, position_type: PositionType::Absolute,
                    width: percent(100), height: percent(100), ..default() },
            )).with_children(|overlay| {
                overlay.spawn((
                    Options, menu_style::panel(), WorkbenchFloatingPanel,
                    FocusPolicy::Block, RelativeCursorPosition::default(), GlobalZIndex(430),
                    BackgroundColor(colors::PANEL_BG_STRONG), BorderColor::all(colors::COPPER_BORDER_WEAK),
                )).with_children(|menu| {
                    for (color, label) in OPTIONS {
                        menu.spawn((PaletteAction::Choose(color), Name::new(format!("选中颜色：{label}")), menu_style::item()))
                            .with_children(|row| {
                                row.spawn((swatch_node(), BackgroundColor(swatch_color(color)),
                                    BorderColor::all(colors::COPPER_BORDER_WEAK), Pickable::IGNORE));
                                row.spawn(menu_style::label(Text::new(label), &font, colors::TEXT_PRIMARY));
                            });
                    }
                });
            });
        });
    }
}

fn handle(
    mut views: Views,
    gate: NavigationGate,
    mut palette: ResMut<Palette>,
    mut keys: Option<ResMut<ButtonInput<KeyCode>>>,
    buttons: Query<(Entity, &PaletteAction, Option<&ViewportHost>, &EditorButtonClick), Changed<EditorButtonClick>>,
) {
    // 展开的菜单含全屏浮层。公共门此时拦截的是背后的画布，菜单仍须接收悬停和松开。
    if gate.blocked_for(palette.anchor.is_some())
        || palette.anchor.is_some_and(|(_, host)| !views.available(host))
    {
        if palette.anchor.is_some() { palette.anchor = None; }
        return;
    }
    if let Some((_, host)) = palette.anchor {
        // 展开、选择及点空白关闭的各帧都由弹层接收，避免落到画布后方。
        views.capture_click(host);
        if let Some(keys) = keys.as_mut() && keys.just_pressed(KeyCode::Escape) {
            keys.clear_just_pressed(KeyCode::Escape);
            palette.anchor = None;
            return;
        }
    }
    for (entity, action, host, click) in &buttons {
        if !click.is_clicked() { continue; }
        match *action {
            PaletteAction::Toggle => {
                let Some(&host) = host.filter(|host| views.available(**host)) else { continue; };
                palette.anchor = (palette.anchor != Some((entity, host))).then_some((entity, host));
                views.capture_click(host);
            }
            PaletteAction::Choose(color) if palette.anchor.is_some() => {
                views.set_selection_color(color);
                palette.anchor = None;
            }
            PaletteAction::Dismiss => palette.anchor = None,
            PaletteAction::Choose(_) => continue,
        }
        break;
    }
}

fn present(
    mut palette: ResMut<Palette>,
    settings: Option<Res<EditorSettings>>,
    roots: Query<(&ComputedNode, &UiGlobalTransform), With<SceneEditorRoot>>,
    anchors: Query<(&ComputedNode, &UiGlobalTransform, &InheritedVisibility, Option<&CalculatedClip>), With<PaletteAction>>,
    mut backdrop: Query<&mut Node, (With<Backdrop>, Without<Options>)>,
    mut panels: Query<&mut Node, With<Options>>,
    mut swatches: Query<&mut BackgroundColor, (With<CurrentSwatch>, Without<PaletteAction>)>,
    mut choices: Query<(&PaletteAction, &UiInteraction, &mut BackgroundColor, &mut BorderColor)>,
) {
    let current = settings.as_ref().map_or_else(EditorSelectionColor::default, |settings| settings.editor_selection_color);
    for mut swatch in &mut swatches {
        swatch.set_if_neq(BackgroundColor(swatch_color(current)));
    }
    let (Ok(mut backdrop), Ok(mut panel)) = (backdrop.single_mut(), panels.single_mut()) else { return; };
    let rect = palette.anchor.and_then(|(entity, _)| {
        let (root, root_transform) = roots.single().ok()?;
        let (button, transform, visibility, clip) = anchors.get(entity).ok()?;
        if root.is_empty() || button.is_empty() || !visibility.get() { return None; }
        let bounds = Rect::from_center_size(transform.affine().translation, button.size());
        let bounds = if let Some(clip) = clip { clipped_ui_bounds(clip, bounds)? } else { bounds };
        let scale = root.inverse_scale_factor();
        let origin = root_transform.affine().translation - root.size() * 0.5;
        let anchor = Rect::from_corners((bounds.min - origin) * scale, (bounds.max - origin) * scale);
        let size = Vec2::new(112.0, menu_style::panel_height(OPTIONS.len()));
        Some(menu_style::anchored_dropdown_rect(anchor, root.size() * scale, size))
    });
    let display = if rect.is_some() { Display::Flex } else { Display::None };
    if backdrop.display != display { backdrop.display = display; }
    let Some(rect) = rect else {
        if palette.anchor.is_some() { palette.anchor = None; }
        return;
    };
    let (left, top, width, height) = (px(rect.min.x), px(rect.min.y), px(rect.width()), px(rect.height()));
    if panel.left != left { panel.left = left; }
    if panel.top != top { panel.top = top; }
    if panel.width != width { panel.width = width; }
    if panel.height != height { panel.height = height; }
    for (action, interaction, mut background, mut border) in &mut choices {
        let PaletteAction::Choose(color) = *action else { continue; };
        let (mut color_background, outline) = menu_style::item_colors(true, *interaction);
        if color == current && *interaction == UiInteraction::None {
            color_background = colors::SELECT_BG;
        }
        background.set_if_neq(BackgroundColor(color_background));
        border.set_if_neq(outline);
    }
}
