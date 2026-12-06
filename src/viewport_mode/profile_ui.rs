//! 启动配置下拉复用原配置请求；菜单只拥有展示和输入，不接管构建或游戏生命周期。

use feathrise_editor_ui::UiInteraction;
use feathrise_editor_ui::InteractionButton;
use super::{AutoCompileOnSave, components::*, feature_ui, resources::BuildProfileMenuState};
use crate::environment_diagnostics::{BuildEnvironmentState, RequestBuildEnvironment};
use crate::native_play::ProjectBuildBackend;
use bevy::{input_focus::InputFocus, prelude::*, ui::{FocusPolicy, RelativeCursorPosition}, window::PrimaryWindow};
use feathrise_editor_core::{ProjectBuildProfile, ProjectLaunchSettings};
use feathrise_editor_ui::{EditorButtonClick, colors as c};

pub(super) fn mount(header: &mut ChildSpawnerCommands, font: &Handle<Font>, diagnostics: bool, features: bool) {
    // 作为同一顶栏组重排，特性始终紧跟 Debug/Release，两个下拉仍各自对齐对应按钮。
    header.spawn((crate::window_chrome::ChromeSlot::Profile, Node {
        height: px(26), flex_shrink: 0., column_gap: px(4), ..default()
    })).with_children(|group| {
        group.spawn(Node { height: px(26), flex_shrink: 0., ..default() })
            .with_children(|selector| mount_selector(selector, font, diagnostics));
        if features { feature_ui::mount(group, font); }
    });
    // 两个菜单共用遮罩与释放帧输入门，工程原生子窗也按同一门临时让出。
    header.spawn((
        ProfileBackdrop, GlobalZIndex(4200), FocusPolicy::Block, UiInteraction::None,
        Node {
            display: Display::None, position_type: PositionType::Absolute,
            left: px(0), top: px(0), width: Val::Vw(100.), height: Val::Vh(100.), ..default()
        },
    ));
}

fn selector_caption(profile: ProjectBuildProfile, backend: &str) -> String {
    format!("{} · {backend} ▼", profile.label())
}

fn menu_row() -> impl Bundle {
    (
        InteractionButton,
        feathrise_editor_ui::ButtonColors::new(c::BUTTON_DEV_SMALL_NORMAL, c::BUTTON_DEV_SMALL_HOVERED, c::BUTTON_DEV_SMALL_PRESSED),
        Node {
            width: percent(100), height: px(26), padding: UiRect::horizontal(px(5)),
            align_items: AlignItems::Center, border: UiRect::all(px(1)),
            border_radius: BorderRadius::all(px(2)), ..default()
        },
        BackgroundColor(c::BUTTON_DEV_SMALL_NORMAL), BorderColor::all(c::COPPER_BORDER_WEAK),
    )
}

fn mount_selector(selector: &mut ChildSpawnerCommands, font: &Handle<Font>, diagnostics: bool) {
    selector.spawn((
        InteractionButton, ProfileToggle, Name::new("启动配置"),
        feathrise_editor_ui::ButtonColors::new(c::BUTTON_DEV_SMALL_NORMAL, c::BUTTON_DEV_SMALL_HOVERED, c::BUTTON_DEV_SMALL_PRESSED),
        Node {
            height: px(26), padding: UiRect::horizontal(px(7)), flex_shrink: 0.,
            align_items: AlignItems::Center, justify_content: JustifyContent::Center,
            border: UiRect::all(px(1)), border_radius: BorderRadius::all(px(3)), ..default()
        },
        BackgroundColor(c::BUTTON_DEV_SMALL_NORMAL), BorderColor::all(c::COPPER_BORDER_WEAK),
    )).with_child((
        ProfileLabel(None), Text::new(selector_caption(ProjectBuildProfile::default(), ProjectBuildBackend::default().label())),
        TextFont { font: font.clone().into(), font_size: 12.0.into(), ..default() },
        TextColor(c::TEXT_PRIMARY), TextLayout::no_wrap(), Pickable::IGNORE,
    ));
    selector.spawn((
        ProfileMenu, GlobalZIndex(4201), FocusPolicy::Block,
        UiInteraction::None, RelativeCursorPosition::default(),
        Node {
            display: Display::None, position_type: PositionType::Absolute,
            right: px(0), top: px(28), width: px(if diagnostics { 192 } else { 148 }),
            flex_direction: FlexDirection::Column, padding: UiRect::all(px(4)),
            row_gap: px(2), border: UiRect::all(px(1)), border_radius: BorderRadius::all(px(3)), ..default()
        },
        BackgroundColor(c::PANEL_BG_STRONG), BorderColor::all(c::COPPER_BORDER_WEAK),
    )).with_children(|menu| {
        for profile in [ProjectBuildProfile::Debug, ProjectBuildProfile::Release] {
            menu.spawn((menu_row(), ProfileOption(profile))).with_child((
                ProfileLabel(Some(profile)), Text::new(profile.label()),
                TextFont { font: font.clone().into(), font_size: 12.0.into(), ..default() },
                TextColor(c::TEXT_PRIMARY), TextLayout::no_wrap(), Pickable::IGNORE,
            ));
        }
        // 两种3D方式都可选择启动工具，共用配置菜单的遮罩和释放帧输入门。
        menu.spawn((BackendOptions, Node { display: Display::Flex, width: percent(100),
            flex_direction: FlexDirection::Column, row_gap: px(2), ..default() }))
            .with_children(|options| {
                options.spawn((Node { height: px(1), margin: UiRect::vertical(px(3)), ..default() },
                    BackgroundColor(c::COPPER_BORDER_WEAK), Pickable::IGNORE));
                for backend in [ProjectBuildBackend::Dx, ProjectBuildBackend::Native] {
                    options.spawn((menu_row(), BackendOption(backend), Name::new(backend.label())))
                        .with_child((BackendLabel(backend), Text::new(backend.label()),
                        TextFont { font: font.clone().into(), font_size: 12.0.into(), ..default() },
                        TextColor(c::TEXT_PRIMARY), TextLayout::no_wrap(), Pickable::IGNORE));
                }
            });
        menu.spawn((Node { height: px(1), margin: UiRect::vertical(px(3)), ..default() },
            BackgroundColor(c::COPPER_BORDER_WEAK), Pickable::IGNORE));
        menu.spawn((menu_row(), AutoCompileOption, Name::new("自动编译")))
            .with_child((AutoCompileLabel, Text::new("□ 自动编译"),
                TextFont { font: font.clone().into(), font_size: 12.0.into(), ..default() },
                TextColor(c::TEXT_PRIMARY), TextLayout::no_wrap(), Pickable::IGNORE));
        if diagnostics {
            // 主动预检沿用原启动菜单的输入门，结果写入工程日志浮层。
            menu.spawn((menu_row(), BuildEnvironmentButton, Name::new("检查构建环境")))
                .with_child((BuildEnvironmentLabel, Text::new("检查构建环境"),
                TextFont { font: font.clone().into(), font_size: 12.0.into(), ..default() },
                TextColor(c::TEXT_PRIMARY), TextLayout::no_wrap(), Pickable::IGNORE));
        }
    });
}

pub(super) fn input(
    toggles: Query<(&EditorButtonClick, Has<FeatureToggle>), Or<(With<ProfileToggle>, With<FeatureToggle>)>>,
    options: Query<(&ProfileOption, &EditorButtonClick), Changed<EditorButtonClick>>,
    backends: Query<(&BackendOption, &EditorButtonClick), Changed<EditorButtonClick>>,
    actions: Query<(&EditorButtonClick, Has<AutoCompileOption>),
        (Changed<EditorButtonClick>, Or<(With<AutoCompileOption>, With<BuildEnvironmentButton>)>)>,
    panels: Query<&RelativeCursorPosition,
        Or<(With<ProfileMenu>, With<ProfileToggle>, With<FeaturePanel>, With<FeatureToggle>)>>,
    mouse: Res<ButtonInput<MouseButton>>,
    keys: Res<ButtonInput<KeyCode>>,
    windows: Query<&Window, With<PrimaryWindow>>,
    blockers: (
        Option<Res<crate::native_project_close::NativeProjectCloseState>>,
        Option<Res<crate::native_project_menu::NativeProjectMenuState>>,
        Option<Res<crate::project_export::ui::ExportOverlayState>>,
        Option<Res<crate::native_plugins::management::PluginManagerState>>,
    ),
    mut focus: ResMut<InputFocus>,
    mut state: ResMut<BuildProfileMenuState>,
    mut requests: MessageWriter<super::messages::RequestBuildProfile>,
    mut backend_requests: MessageWriter<super::messages::RequestBuildBackend>,
    mut diagnostic_requests: MessageWriter<RequestBuildEnvironment>,
    export_job: Option<Res<crate::project_export::resources::ExportState>>,
    mut auto_compile: Option<ResMut<AutoCompileOnSave>>,
) {
    let was_open = state.open;
    let exporting = blockers.2.as_ref().is_some_and(|export| export.captures_input());
    let blocked = windows.iter().any(|window| !window.focused)
        || (exporting && export_job.is_none_or(|export| !export.open || export.busy()))
        || blockers.2.as_ref().is_some_and(|export| export.picking)
        || blockers.0.is_some_and(|close| close.captures_input())
        || blockers.1.is_some_and(|menu| menu.is_open())
        || blockers.3.is_some_and(|plugins| plugins.captures_input());
    if blocked {
        state.open = false;
    } else {
        if let Some(features) = toggles.iter().find_map(|(click, features)| click.is_clicked().then_some(features)) {
            state.open = !state.open || state.features != features;
            state.features = features;
            if exporting && !features { state.open = false; }
            if state.open { focus.clear(); }
        }
        if was_open {
            if keys.just_pressed(KeyCode::Escape)
                || mouse.get_just_pressed().next().is_some()
                    && !panels.iter().any(RelativeCursorPosition::cursor_over)
            {
                state.open = false;
            } else if !state.features && let Some(profile) = options.iter().find_map(|(option, click)| click.is_clicked().then_some(option.0)) {
                // 只发布原请求；业务门拒绝时仍回显实际采用的配置，不假装已经切换成功。
                requests.write(super::messages::RequestBuildProfile(profile));
                state.open = false;
            } else if !state.features && let Some(backend) = backends.iter().find_map(|(option, click)| click.is_clicked().then_some(option.0)) {
                backend_requests.write(super::messages::RequestBuildBackend(backend));
                state.open = false;
            } else if !state.features
                && let Some(is_auto_compile) = actions.iter().find_map(|(click, auto)| click.is_clicked().then_some(auto))
            {
                if is_auto_compile {
                    // 勾选立即生效，菜单保持展开供作者确认；构建配置和预览实例不换代。
                    if let Some(setting) = &mut auto_compile { setting.0 = !setting.0; }
                } else {
                    diagnostic_requests.write(RequestBuildEnvironment);
                    state.open = false;
                }
            }
        }
    }
    state.captured = was_open || state.open;
}

pub(super) fn present(
    mut commands: Commands,
    state: Res<BuildProfileMenuState>,
    launch: Res<ProjectLaunchSettings>,
    backend: Res<ProjectBuildBackend>,
    locale: Option<Res<feathrise_editor_ui::localization::EditorLocale>>,
    mut panels: Query<(&mut Node, Has<ProfileBackdrop>, Has<FeaturePanel>),
        Or<(With<ProfileMenu>, With<ProfileBackdrop>, With<FeaturePanel>)>>,
    toggles: Query<(Entity, Has<GlobalZIndex>), Or<(With<ProfileToggle>, With<FeatureToggle>)>>,
    mut labels: Query<(&ProfileLabel, &mut Text)>,
    mut options: Query<(&ProfileOption, &mut BorderColor)>,
    mut backend_labels: Query<(&BackendLabel, &mut Text), Without<ProfileLabel>>,
    mut backend_options: Query<(&BackendOption, &mut BorderColor), Without<ProfileOption>>,
    diagnostics: Option<Res<BuildEnvironmentState>>,
    mut action_labels: Query<(&mut Text, Has<AutoCompileLabel>), (
        Or<(With<BuildEnvironmentLabel>, With<AutoCompileLabel>)>, Without<ProfileLabel>, Without<BackendLabel>
    )>,
    export: Option<Res<crate::project_export::resources::ExportState>>,
    auto_compile: Option<Res<AutoCompileOnSave>>,
) {
    if !state.is_changed() && !launch.is_changed() && !backend.is_changed()
        && !locale.as_ref().is_some_and(|locale| locale.is_changed())
        && !auto_compile.as_ref().is_some_and(|setting| setting.is_changed())
        && !diagnostics.as_ref().is_some_and(|diagnostics| diagnostics.is_changed()) { return; }
    let locale = locale.as_deref().copied().unwrap_or_default();
    for (mut node, backdrop, features) in &mut panels {
        let visible = state.open && (backdrop || state.features == features);
        let display = if visible { Display::Flex } else { Display::None };
        if node.display != display { node.display = display; }
    }
    // 收起时恢复普通子节点堆叠；显式全局0会把按钮压到作者工作台背景之后。
    for (entity, elevated) in &toggles {
        if state.open && !elevated { commands.entity(entity).insert(GlobalZIndex(if export.as_ref().is_some_and(|export| export.open) { 4402 } else { 4202 })); }
        else if !state.open && elevated { commands.entity(entity).remove::<GlobalZIndex>(); }
    }
    for (label, mut text) in &mut labels {
        let caption = match label.0 {
            None => selector_caption(launch.profile, locale.editor_label(backend.label())),
            Some(profile) => format!("{} {}", if profile == launch.profile { "✓" } else { "  " }, profile.label()),
        };
        if text.as_str() != caption { **text = caption; }
    }
    for (option, mut border) in &mut options {
        *border = BorderColor::all(if option.0 == launch.profile { c::COPPER_BORDER } else { c::COPPER_BORDER_WEAK });
    }
    for (label, mut text) in &mut backend_labels {
        let caption = format!("{} {}", if label.0 == *backend { "✓" } else { "  " }, locale.editor_label(label.0.label()));
        if text.as_str() != caption { **text = caption; }
    }
    for (option, mut border) in &mut backend_options {
        *border = BorderColor::all(if option.0 == *backend { c::COPPER_BORDER } else { c::COPPER_BORDER_WEAK });
    }
    let key = if diagnostics.as_ref().is_some_and(|diagnostics| diagnostics.checking()) {
        "build_environment.checking"
    } else {
        "build_environment.action"
    };
    let checkbox = check_caption(locale, auto_compile.is_some_and(|setting| setting.0));
    for (mut label, auto) in &mut action_labels {
        let caption = if auto { &checkbox } else { locale.text(key) };
        if label.as_str() != caption { **label = caption.into(); }
    }
}

fn check_caption(locale: feathrise_editor_ui::localization::EditorLocale, enabled: bool) -> String {
    // 跟特性列表使用相同的勾选标记，关着时仍能看见可点击的方框。
    format!("{} {}", if enabled { "✓" } else { "□" }, locale.text("toolbar.launch.auto_compile"))
}

#[cfg(all(feature = "validation", windows))]
pub(crate) fn auto_compile_menu_toggle(world: &mut World) -> Option<Entity> {
    visible_button::<ProfileToggle>(world)
}

#[cfg(all(feature = "validation", windows))]
pub(crate) fn auto_compile_menu_option(world: &mut World, enabled: bool) -> Option<Entity> {
    let menu = world.resource::<BuildProfileMenuState>();
    if !menu.open || menu.features { return None; }
    let locale = world.get_resource::<feathrise_editor_ui::localization::EditorLocale>().copied().unwrap_or_default();
    let label = world.query_filtered::<&Text, With<AutoCompileLabel>>().single(world).ok()?;
    if label.as_str() != check_caption(locale, enabled) { return None; }
    visible_button::<AutoCompileOption>(world)
}

#[cfg(all(feature = "validation", windows))]
fn visible_button<T: Component>(world: &mut World) -> Option<Entity> {
    world.query_filtered::<(Entity, &ComputedNode, &InheritedVisibility), (With<T>, Without<bevy::ui::InteractionDisabled>)>()
        .iter(world).find_map(|(entity, node, visibility)| (!node.is_empty() && visibility.get()).then_some(entity))
}
