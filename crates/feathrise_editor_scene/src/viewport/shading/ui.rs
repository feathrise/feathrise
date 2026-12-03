//! 四球着色按钮与按当前模式显示的紧凑选项；沿用正式松开点击及统一鼠标门。
use feathrise_editor_ui::UiInteraction;
use feathrise_editor_ui::InteractionButton;
use super::{
    components::*,
    resources::{AssetPreviewShadingState, ShadingState},
    types::*,
};
use crate::{
    components::SceneEditorViewport,
    resources::SceneEditorNumericScrubMouseGuard,
    ui::theme as colors,
    viewport::{components::{ViewportCanvas, ViewportHost}, context::Views, navigation::NavigationGate},
};
use bevy::{
    ecs::system::SystemParam,
    prelude::*,
    ui::{FocusPolicy, RelativeCursorPosition},
};
use feathrise_editor_ui::EditorButtonClick;

pub(super) fn setup(
    mut commands: Commands,
    assets: Res<AssetServer>,
    viewports: Query<(Entity, &ViewportCanvas), Added<ViewportCanvas>>,
) {
    let font: Handle<Font> = feathrise_editor_core::editor_font(&assets, crate::ui::scene::FONT_PATH);
    for (viewport, canvas) in &viewports {
        let host = if canvas.0 == ViewportHost::Scene { ShadingHost::Map } else { ShadingHost::Asset };
        commands.entity(viewport).with_children(|parent| {
            spawn_toolbar(parent, &font, host);
        });
    }
}

/// 资产画布和场景视口共用固定数量的原四球按钮与下拉项。
pub(crate) fn spawn_toolbar(
    parent: &mut ChildSpawnerCommands<'_>,
    font: &Handle<Font>,
    host: ShadingHost,
) {
    let owner = if host == ShadingHost::Map { ViewportHost::Scene } else { ViewportHost::Asset };
    parent
        .spawn((
            ViewShadingRoot,
            ShadingToolbarRoot,
            host,
            owner,
            Name::new("视口着色"),
            UiInteraction::default(),
            RelativeCursorPosition::default(),
            FocusPolicy::Block,
            ZIndex(28),
            Node {
                display: if host == ShadingHost::Asset {
                    Display::None
                } else {
                    Display::Flex
                },
                position_type: PositionType::Absolute,
                right: px(8),
                top: px(8),
                height: px(28),
                column_gap: px(2),
                padding: UiRect::all(px(2)),
                border: UiRect::all(px(1)),
                border_radius: BorderRadius::all(px(2)),
                ..default()
            },
            BackgroundColor(colors::PANEL_BG_STRONG),
            BorderColor::all(colors::COPPER_BORDER_WEAK),
        ))
        .with_children(|row| {
            for mode in ShadingMode::ALL {
                row.spawn((
                    InteractionButton,
                    Name::new(mode.label()),
                    ShadingButton(ShadingAction::Mode(mode)),
                    host,
                    crate::ui::tooltips::EditorTooltipTarget(
                        crate::ui::tooltips::TooltipAction::ViewShading(mode),
                    ),
                    FocusPolicy::Block,
                    Node {
                        width: px(24),
                        height: px(22),
                        align_items: AlignItems::Center,
                        justify_content: JustifyContent::Center,
                        border_radius: BorderRadius::all(px(2)),
                        ..default()
                    },
                    BackgroundColor(colors::SLOT_BG),
                ))
                .with_children(|button| {
                    // 小球直接由UI圆、半球和高光构成，沿用同一图标尺寸而不依赖字体特殊字符。
                    button
                        .spawn((
                            Pickable::IGNORE,
                            Node {
                                width: px(16),
                                height: px(16),
                                overflow: Overflow::clip(),
                                border: UiRect::all(px(1)),
                                border_radius: BorderRadius::all(percent(50)),
                                ..default()
                            },
                            BorderColor::all(colors::TEXT_PRIMARY),
                            BackgroundColor(match mode {
                                ShadingMode::Wireframe => colors::SLOT_BG,
                                ShadingMode::Solid => Color::srgb(0.62, 0.64, 0.66),
                                ShadingMode::MaterialPreview => {
                                    Color::srgb(0.35, 0.38, 0.43)
                                }
                                ShadingMode::Rendered => Color::srgb(0.16, 0.18, 0.21),
                            }),
                        ))
                        .with_children(|sphere| {
                            sphere.spawn((
                                Pickable::IGNORE,
                                Node {
                                    position_type: PositionType::Absolute,
                                    left: px(2),
                                    top: px(2),
                                    width: px(if mode == ShadingMode::Wireframe {
                                        5.0
                                    } else {
                                        8.0
                                    }),
                                    height: px(10),
                                    border: UiRect::all(px(1)),
                                    border_radius: BorderRadius::all(percent(50)),
                                    ..default()
                                },
                                BorderColor::all(colors::TEXT_PRIMARY),
                                BackgroundColor(if mode == ShadingMode::Wireframe {
                                    Color::NONE
                                } else {
                                    Color::srgb(0.86, 0.88, 0.9)
                                }),
                            ));
                            if mode == ShadingMode::Wireframe {
                                sphere.spawn((
                                    Pickable::IGNORE,
                                    Node {
                                        position_type: PositionType::Absolute,
                                        left: px(1),
                                        top: px(6),
                                        width: px(12),
                                        height: px(1),
                                        ..default()
                                    },
                                    BackgroundColor(colors::TEXT_PRIMARY),
                                ));
                            }
                        });
                });
            }
            row.spawn((
                InteractionButton,
                ShadingButton(ShadingAction::Menu),
                host,
                Name::new("视口着色选项"),
                FocusPolicy::Block,
                Node {
                    width: px(20),
                    height: px(22),
                    align_items: AlignItems::Center,
                    justify_content: JustifyContent::Center,
                    ..default()
                },
                BackgroundColor(colors::SLOT_BG),
            ))
            .with_child((
                Text::new("▼"),
                TextFont {
                    font: font.clone().into(),
                    font_size: 12.0.into(),
                    ..default()
                },
                TextColor(colors::TEXT_PRIMARY),
                Pickable::IGNORE,
            ));
            row.spawn((
                ShadingMenu,
                host,
                ViewShadingRoot,
                owner,
                UiInteraction::default(),
                RelativeCursorPosition::default(),
                FocusPolicy::Block,
                Node {
                    display: Display::None,
                    position_type: PositionType::Absolute,
                    top: px(30),
                    right: px(0),
                    width: px(142),
                    flex_direction: FlexDirection::Column,
                    row_gap: px(2),
                    padding: UiRect::all(px(4)),
                    border: UiRect::all(px(1)),
                    ..default()
                },
                BackgroundColor(colors::PANEL_BG_STRONG),
                BorderColor::all(colors::COPPER_BORDER_WEAK),
                ZIndex(40),
            ))
            .with_children(|menu| {
                for action in [
                    ShadingAction::Xray,
                    ShadingAction::Cavity,
                    ShadingAction::Normals,
                    ShadingAction::Studio,
                    ShadingAction::Background,
                ] {
                    menu.spawn((
                        InteractionButton,
                        ShadingButton(action),
                        host,
                        FocusPolicy::Block,
                        Node {
                            height: px(25),
                            width: percent(100),
                            padding: UiRect::horizontal(px(5)),
                            align_items: AlignItems::Center,
                            ..default()
                        },
                        BackgroundColor(colors::SLOT_BG),
                    ))
                    .with_child((
                        ShadingOptionText(action),
                        host,
                        Text::new(""),
                        TextFont {
                            font: font.clone().into(),
                            font_size: 12.0.into(),
                            ..default()
                        },
                        TextColor(colors::TEXT_PRIMARY),
                        TextLayout::no_wrap(),
                        Pickable::IGNORE,
                    ));
                }
            });
        });
}

#[derive(SystemParam)]
pub(crate) struct ShadingClicks<'w, 's> {
    buttons: Query<
        'w, 's,
        (Entity, &'static ShadingButton, &'static EditorButtonClick, Option<&'static ShadingHost>),
        Changed<EditorButtonClick>,
    >,
    nodes: Query<'w, 's, (&'static Node, Option<&'static ChildOf>)>,
}

impl ShadingClicks<'_, '_> {
    pub(crate) fn action(&self, host: ShadingHost) -> Option<ShadingAction> {
        self.buttons.iter().find_map(|(entity, button, click, button_host)| {
            (button_host.copied().unwrap_or_default() == host
                && click.is_clicked()
                && super::super::modes::controls_visible(entity, &self.nodes))
                .then_some(button.0)
        })
    }
}

/// 三维视口、蒙皮和动画工具共用着色浮层命中判断。
#[derive(SystemParam)]
pub(crate) struct Pointer<'w, 's> {
    roots: Query<'w, 's, (&'static ViewportHost, &'static Node, &'static RelativeCursorPosition), With<ViewShadingRoot>>,
}
impl Pointer<'_, '_> {
    pub(crate) fn cursor_over(&self) -> bool { self.cursor_over_host(ViewportHost::Asset) }
    pub(crate) fn cursor_over_host(&self, host: ViewportHost) -> bool {
        self.roots.iter().any(|(owner, node, cursor)| *owner == host && node.display != Display::None && cursor.cursor_over())
    }
}

/// 预览来源就绪后四球在中央和侧栏均可使用，节点结构不随宿主变化。
pub(super) fn sync_toolbar_visibility(
    views: Views,
    mut roots: Query<(&ViewportHost, &mut Node), With<ShadingToolbarRoot>>,
) {
    for (host, mut node) in &mut roots {
        let visible = *host == ViewportHost::Scene || views.preview.as_ref().is_some_and(|preview| {
            preview.embedded_model.is_none() && preview.render_visible && matches!(preview.content, crate::ui::asset_preview::types::AssetPreviewContent::Model {
                phase: crate::ui::asset_preview::types::AssetPreviewPhase::Ready, ..
            })
        });
        let display = if visible { Display::Flex } else { Display::None };
        if node.display != display { node.display = display; }
    }
}

pub(super) fn close_menu_escape(
    mut state: ResMut<ShadingState>,
    mut asset: Option<ResMut<AssetPreviewShadingState>>,
    mut keyboard: Option<ResMut<ButtonInput<KeyCode>>>,
    views: Views,
) {
    if !views.available(ViewportHost::Scene) { state.close_menu(); }
    if let Some(asset) = asset.as_mut() {
        if !views.available(ViewportHost::Asset) { asset.0.close_menu(); }
        if asset.0.menu_open() && let Some(keys) = keyboard.as_deref_mut() && asset.0.dismiss(keys) { return; }
    }
    if state.menu_open() && let Some(keys) = keyboard.as_deref_mut() { state.dismiss(keys); }
}

pub(super) fn input(
    mut state: ResMut<ShadingState>,
    mut asset: Option<ResMut<AssetPreviewShadingState>>,
    mut views: Views,
    gate: NavigationGate,
    guard: Option<Res<SceneEditorNumericScrubMouseGuard>>,
    mesh: Option<Res<crate::authoring::mesh_edit::MeshEditState>>,
    clicks: ShadingClicks,
) {
    if gate.blocked() || guard.as_ref().is_some_and(|guard| guard.blocked()) || views.rigging_owns_mouse()
        || mesh.as_ref().is_some_and(|mesh| mesh.moving())
    {
        return;
    }
    for (host, shading_host) in [(ViewportHost::Scene, ShadingHost::Map), (ViewportHost::Asset, ShadingHost::Asset)] {
        if !views.available(host) { continue; }
        let Some(action) = clicks.action(shading_host) else { continue; };
        match host {
            ViewportHost::Scene => state.apply(action),
            ViewportHost::Asset => if let Some(asset) = asset.as_mut() { asset.0.apply(action); } else { continue; },
        }
        views.editor.suppress_world_pick_this_frame = true;
        if host == ViewportHost::Asset && let Some(navigation) = views.navigation.as_mut() { navigation.mouse_captured = true; }
        return;
    }
}

fn option(action: ShadingAction, state: &ShadingState) -> (&'static str, bool, bool) {
    match action {
        ShadingAction::Xray => ("穿透线框", state.xray, state.mode == ShadingMode::Wireframe),
        ShadingAction::Cavity => (
            "增强凹凸轮廓",
            state.cavity,
            state.mode == ShadingMode::Solid,
        ),
        ShadingAction::Normals => ("法线颜色", state.normals, state.mode == ShadingMode::Solid),
        ShadingAction::Studio => (
            "工作室补光",
            state.studio,
            state.mode == ShadingMode::MaterialPreview,
        ),
        ShadingAction::Background => ("显示场景背景", state.background, state.mode != ShadingMode::Wireframe),
        _ => ("", false, true),
    }
}
pub(super) fn style(
    map: Res<ShadingState>,
    preview: Option<Res<AssetPreviewShadingState>>,
    mut menus: Query<(&mut Node, Option<&ShadingHost>), (With<ShadingMenu>, Without<ShadingButton>)>,
    mut buttons: Query<
        (
            &ShadingButton,
            &UiInteraction,
            &mut Node,
            &mut BackgroundColor,
            Option<&ShadingHost>,
        ),
        Without<ShadingMenu>,
    >,
    mut texts: Query<(&ShadingOptionText, &mut Text, Option<&ShadingHost>)>,
) {
    let map = map.into_inner();
    let preview = preview.as_ref().map(|preview| &preview.0);
    let state_for = |host: Option<&ShadingHost>| match host {
        Some(ShadingHost::Asset) => preview,
        _ => Some(map),
    };
    for (mut node, host) in &mut menus {
        let Some(state) = state_for(host) else { continue };
        let display = if state.menu_open {
            Display::Flex
        } else {
            Display::None
        };
        if node.display != display {
            node.display = display;
        }
    }
    for (button, interaction, mut node, mut bg, host) in &mut buttons {
        let Some(state) = state_for(host) else { continue };
        let selected = match button.0 {
            ShadingAction::Mode(mode) => state.mode == mode,
            ShadingAction::Menu => state.menu_open,
            action => option(action, state).1,
        };
        let display = if option(button.0, state).2 {
            Display::Flex
        } else {
            Display::None
        };
        if node.display != display {
            node.display = display;
        }
        let color = match (*interaction, selected) {
            (UiInteraction::Pressed, _) => colors::SELECT_BG_PRESSED,
            (UiInteraction::Hovered, _) => colors::SELECT_BG_HOVER,
            (_, true) => colors::SELECT_BG,
            _ => colors::SLOT_BG,
        };
        if bg.0 != color {
            bg.0 = color;
        }
    }
    for (option_text, mut text, host) in &mut texts {
        let Some(state) = state_for(host) else { continue };
        let (label, enabled, _) = option(option_text.0, state);
        let prefix = if enabled { "✓ " } else { "   " };
        if text.as_str().strip_prefix(prefix) != Some(label) {
            **text = format!("{prefix}{label}");
        }
    }
}

/// 工具条已固定单排横滚；缩窄或缩放不再把观察控件从右上角移到底部。
pub(super) fn place_overlays(
    viewports: Query<&ComputedNode, With<SceneEditorViewport>>,
    mut shading: Query<
        &mut Node,
        (
            With<ViewShadingRoot>,
            Without<ShadingMenu>,
            Without<crate::components::SceneEditorOrientationAxisRoot>,
        ),
    >,
    mut axes: Query<
        &mut Node,
        (
            With<crate::components::SceneEditorOrientationAxisRoot>,
            Without<ViewShadingRoot>,
        ),
    >,
    mut menus: Query<
        &mut Node,
        (
            With<ShadingMenu>,
            Without<crate::components::SceneEditorOrientationAxisRoot>,
        ),
    >,
) {
    let Ok(_) = viewports.single() else {
        return;
    };
    // XYZ 与着色栏使用视口自身的绝对锚点，不参与工具条布局，也不侵占底部游戏 HUD。
    for mut node in &mut shading {
        if node.position_type != PositionType::Absolute {
            node.position_type = PositionType::Absolute;
        }
        if node.right != px(8) {
            node.right = px(8);
        }
        if node.top != px(8) {
            node.top = px(8);
        }
        if node.bottom != Val::Auto {
            node.bottom = Val::Auto;
        }
    }
    for mut node in &mut axes {
        if node.position_type != PositionType::Absolute {
            node.position_type = PositionType::Absolute;
        }
        if node.right != px(8) {
            node.right = px(8);
        }
        if node.top != px(42) {
            node.top = px(42);
        }
        if node.bottom != Val::Auto {
            node.bottom = Val::Auto;
        }
    }
    for mut node in &mut menus {
        if node.position_type != PositionType::Absolute {
            node.position_type = PositionType::Absolute;
        }
        if node.right != px(0) {
            node.right = px(0);
        }
        if node.top != px(30) {
            node.top = px(30);
        }
        if node.bottom != Val::Auto {
            node.bottom = Val::Auto;
        }
    }
}
