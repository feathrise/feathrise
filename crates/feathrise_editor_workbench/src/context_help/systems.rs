//! 问号输入、静默释放与帮助正文移挂，复用原实体和已有滚动位置。
use super::{components::*, resources::EditorContextHelpState, types::*};
use bevy::{input::mouse::{MouseScrollUnit, MouseWheel}, prelude::*, ui::RelativeCursorPosition};
use feathrise_editor_core::{PresetWorkspaceState, SceneEditorNumericScrubMouseGuard};
use feathrise_editor_scene_model::{
    sidebars::{EditorSidebarTab, SceneEditorSidebarHelpBody, SceneEditorSidebarHelpButton,
        SceneEditorSidebarPage, SceneEditorSidebarState},
    workbench::{SceneEditorLayoutState, SceneEditorSettingsPanel, SceneEditorSettingsState},
};
use feathrise_editor_ui::{EditorButtonClick, UiInteraction, colors};
use feathrise_scene_content::SceneId;

fn page(
    scene_id: Option<&SceneId>,
    sidebar: &SceneEditorSidebarState,
    workspace: Option<&PresetWorkspaceState>,
    settings: Option<&SceneEditorSettingsState>,
) -> HelpPage {
    HelpPage {
        navigator: sidebar.navigator,
        module: sidebar.left,
        right: sidebar.right,
        workspace: workspace.map(|workspace| workspace.active_tab),
        scene_id: scene_id.cloned(),
        settings: settings
            .filter(|settings| settings.open)
            .map(|settings| settings.shortcuts),
    }
}

fn page_matches(
    saved: &HelpPage,
    scene_id: Option<&SceneId>,
    sidebar: &SceneEditorSidebarState,
    workspace: Option<&PresetWorkspaceState>,
    settings: Option<&SceneEditorSettingsState>,
) -> bool {
    saved.navigator == sidebar.navigator
        && saved.module == sidebar.left
        && saved.right == sidebar.right
        && saved.workspace == workspace.map(|workspace| workspace.active_tab)
        && saved.scene_id.as_ref() == scene_id
        && saved.settings
            == settings
                .filter(|settings| settings.open)
                .map(|settings| settings.shortcuts)
}

fn close(state: &mut EditorContextHelpState, sidebar: &mut SceneEditorSidebarState) {
    if state.active.take().is_some() {
        state.generation = state.generation.wrapping_add(1);
    }
    state.page = None;
    state.hovered = false;
    state.from_settings = false;
    state.pointer = None;
    sidebar.close_help();
}

fn capture(
    state: &mut EditorContextHelpState,
    guard: &mut SceneEditorNumericScrubMouseGuard,
    mouse: &ButtonInput<MouseButton>,
) {
    state.captured_this_frame = true;
    guard.advance(
        true,
        mouse.get_pressed().next().is_some(),
        mouse.get_just_released().next().is_some(),
    );
}

/// InheritedVisibility不表示Display；旧Pressed必须核对按钮原父链，不能借已移挂正文取得资格。
fn trigger_visible(
    entity: Entity,
    sidebar: &SceneEditorSidebarState,
    layout: Option<&SceneEditorLayoutState>,
    geometry: &Query<
        (
            &Node,
            Option<&ComputedNode>,
            Option<&ChildOf>,
            Option<&SceneEditorSidebarPage>,
            Option<&SceneEditorSettingsPanel>,
        ),
        (Without<ContextHelpBody>, Without<SceneEditorSidebarHelpBody>, Without<ContextHelpPopup>),
    >,
) -> Option<bool> {
    let mut current = Some(entity);
    let mut from_settings = false;
    for _ in 0..64 {
        let Some(entity) = current else {
            return Some(from_settings);
        };
        let Ok((node, computed, parent, page, settings)) = geometry.get(entity) else {
            return None;
        };
        from_settings |= settings.is_some();
        if node.display == Display::None
            || computed.is_some_and(|node| node.size().min_element() <= 0.0)
        {
            return None;
        }
        if let Some(page) = page {
            if !sidebar.page_visible(page.0) {
                return None;
            }
            if layout.is_some_and(|layout| match page.0 {
                EditorSidebarTab::Navigator(_) => !layout.content_shown(),
                EditorSidebarTab::Left(_) | EditorSidebarTab::Right(_) => !layout.inspector_shown(),
            }) {
                return None;
            }
        }
        current = parent.map(ChildOf::parent);
    }
    None // 损坏父链或异常深层UI失败关闭，不能在输入帧扫描无界层级。
}

/// UI焦点命中后、所有世界作者输入前取得鼠标；移入帮助首帧也不会把滚轮传给场景。
#[derive(bevy::ecs::system::SystemParam)]
pub struct HelpPointer<'w, 's> {
    state: ResMut<'w, EditorContextHelpState>,
    mouse: Res<'w, ButtonInput<MouseButton>>,
    guard: ResMut<'w, SceneEditorNumericScrubMouseGuard>,
    popups: Query<'w, 's,
        (
            &'static RelativeCursorPosition,
            &'static ComputedNode,
            Option<&'static InheritedVisibility>,
        ),
        With<ContextHelpPopup>,
    >,
}

pub fn track_pointer(open: bool, params: HelpPointer) {
    let HelpPointer { mut state, mouse, mut guard, popups } = params;
    if state.captured_this_frame {
        state.captured_this_frame = false;
    }
    let hovered = open
        && state.active.is_some()
        && popups.iter().any(|(cursor, node, visible)| {
            visible.is_none_or(|visible| visible.get())
                && node.size().min_element() > 0.0
                && cursor.cursor_over()
        });
    if state.hovered != hovered {
        state.hovered = hovered;
    }
    if hovered {
        guard.advance(
            true,
            mouse.get_pressed().next().is_some(),
            mouse.get_just_released().next().is_some(),
        );
    }
}

#[derive(bevy::ecs::system::SystemParam)]
pub struct HelpInput<'w, 's> {
    sidebar: ResMut<'w, SceneEditorSidebarState>,
    workspace: Option<Res<'w, PresetWorkspaceState>>,
    settings: Option<Res<'w, SceneEditorSettingsState>>,
    state: ResMut<'w, EditorContextHelpState>,
    guard: ResMut<'w, SceneEditorNumericScrubMouseGuard>,
    keys: ResMut<'w, ButtonInput<KeyCode>>,
    mouse: Res<'w, ButtonInput<MouseButton>>,
    buttons: Query<'w, 's,
        (
            Entity,
            &'static EditorButtonClick,
            Option<&'static SceneEditorSidebarHelpButton>,
            Option<&'static ContextHelpButton>,
            Option<&'static InheritedVisibility>,
        ),
        (
            Changed<EditorButtonClick>,
            Or<(With<SceneEditorSidebarHelpButton>, With<ContextHelpButton>)>,
        ),
    >,
    close_buttons: Query<'w, 's, &'static EditorButtonClick, (Changed<EditorButtonClick>, With<ContextHelpClose>)>,
    wheels: MessageReader<'w, 's, MouseWheel>,
    scrolls: Query<'w, 's,
        (&'static RelativeCursorPosition, &'static ComputedNode, &'static mut ScrollPosition),
        With<ContextHelpScroll>,
    >,
    observed_generation: Local<'s, u64>,
    layout: Option<Res<'w, SceneEditorLayoutState>>,
    geometry: Query<'w, 's,
        (
            &'static Node,
            Option<&'static ComputedNode>,
            Option<&'static ChildOf>,
            Option<&'static SceneEditorSidebarPage>,
            Option<&'static SceneEditorSettingsPanel>,
        ),
        (Without<ContextHelpBody>, Without<SceneEditorSidebarHelpBody>, Without<ContextHelpPopup>),
    >,
    owners: (
        Option<Res<'w, feathrise_editor_ui::ActiveNumericInput>>,
        Option<Res<'w, feathrise_editor_ui::ActiveNumericInputScrub>>,
        Query<'w, 's, &'static Window, With<bevy::window::PrimaryWindow>>,
    ),
}

pub fn handle_input(scene_id: Option<&SceneId>, suppressed: bool, params: HelpInput) {
    let HelpInput {
        mut sidebar, workspace, settings, mut state, mut guard, mut keys, mouse,
        buttons, close_buttons, mut wheels, mut scrolls, mut observed_generation, layout, geometry, owners,
    } = params;
    let delta: f32 = wheels
        .read()
        .map(|event| {
            -event.y
                * if event.unit == MouseScrollUnit::Line {
                    24.0
                } else {
                    1.0
                }
        })
        .sum();
    state.numeric_mouse.advance(
        owners
            .1
            .as_ref()
            .is_some_and(|active| active.entity.is_some()),
        mouse.get_pressed().next().is_some(),
        mouse.get_just_released().next().is_some(),
    );
    let numeric_owned = state.numeric_mouse.blocked()
        || owners
            .0
            .as_ref()
            .is_some_and(|active| active.entity.is_some());
    let settings_open = settings.as_ref().is_some_and(|settings| settings.open);
    if state.active.is_some() && settings_open != state.from_settings {
        close(&mut state, &mut sidebar);
        capture(&mut state, &mut guard, &mouse);
    }
    if suppressed {
        if state.active.is_some() {
            close(&mut state, &mut sidebar);
            capture(&mut state, &mut guard, &mouse);
        }
        return;
    }
    let available = !numeric_owned
        && (!guard.blocked() || state.owns_mouse() || (settings_open && state.from_settings));
    let pressed = buttons
        .iter()
        .find_map(|(entity, interaction, legacy, _, visible)| {
            if !interaction.is_clicked() || visible.is_some_and(|visible| !visible.get())
            {
                return None;
            }
            trigger_visible(entity, &sidebar, layout.as_deref(), &geometry)
                .filter(|from_settings| settings_open == *from_settings)
                .map(|from_settings| (entity, legacy, from_settings))
        });
    if let Some((entity, legacy, from_settings)) = pressed
        && settings_open == from_settings
        && !numeric_owned
        && (available || (settings_open && from_settings))
    {
        let target = legacy.map_or(HelpTarget::Section(entity), |legacy| {
            HelpTarget::Sidebar(legacy.0)
        });
        if state.active == Some(target) {
            close(&mut state, &mut sidebar);
        } else {
            sidebar.close_help();
            if let HelpTarget::Sidebar(help) = target {
                sidebar.toggle_help(help);
            }
            state.active = Some(target);
            state.from_settings = from_settings;
            state.pointer = owners.2.single().ok()
                .and_then(Window::physical_cursor_position)
                .filter(|point| point.is_finite());
            state.page = Some(page(
                scene_id,
                &sidebar,
                workspace.as_deref(),
                settings.as_deref(),
            ));
            state.generation = state.generation.wrapping_add(1);
        }
        capture(&mut state, &mut guard, &mouse);
    } else if state.active.is_some() && available {
        let escape = keys.just_pressed(KeyCode::Escape);
        let close_pressed = close_buttons
            .iter()
            .any(|interaction| interaction.is_clicked());
        let outside_pressed = !state.hovered && mouse.get_just_pressed().next().is_some();
        if escape || close_pressed || outside_pressed {
            close(&mut state, &mut sidebar);
            capture(&mut state, &mut guard, &mouse); // 关闭点击和最后release由公共门静默释放，不点透场景。
            if escape {
                keys.clear_just_pressed(KeyCode::Escape);
            }
        }
    }
    for (cursor, node, mut scroll) in &mut scrolls {
        let maximum =
            ((node.content_size().y - node.size().y) * node.inverse_scale_factor()).max(0.0);
        let next = if *observed_generation != state.generation || state.active.is_none() {
            0.0
        } else if available && state.hovered && cursor.cursor_over() {
            (scroll.y + delta).clamp(0.0, maximum)
        } else {
            scroll.y.min(maximum)
        };
        if scroll.y != next {
            scroll.y = next;
        }
    }
    *observed_generation = state.generation;
}

/// 原家节点只记一次；正文借出时隐藏原位占用，关闭后归位，不复制动态字段或中文内容。
#[derive(bevy::ecs::system::SystemParam)]
pub struct HelpPresentation<'w, 's> {
    commands: Commands<'w, 's>,
    locale: Option<Res<'w, feathrise_editor_ui::localization::EditorLocale>>,
    sidebar: ResMut<'w, SceneEditorSidebarState>,
    workspace: Option<Res<'w, PresetWorkspaceState>>,
    settings: Option<Res<'w, SceneEditorSettingsState>>,
    state: ResMut<'w, EditorContextHelpState>,
    bodies: Query<'w, 's,
        (
            Entity,
            Option<&'static SceneEditorSidebarHelpBody>,
            Option<&'static ContextHelpBody>,
            Option<&'static ChildOf>,
            Option<&'static ContextHelpHome>,
            Option<&'static ContextHelpMounted>,
            &'static mut Node,
        ),
        Or<(With<SceneEditorSidebarHelpBody>, With<ContextHelpBody>)>,
    >,
    popups: Query<'w, 's,
        &'static mut Node,
        (
            With<ContextHelpPopup>,
            Without<SceneEditorSidebarHelpBody>,
            Without<ContextHelpBody>,
        ),
    >,
    hosts: Query<'w, 's, Entity, With<ContextHelpScroll>>,
    titles: Query<'w, 's, &'static mut Text, With<ContextHelpTitle>>,
    buttons: Query<'w, 's, (&'static ContextHelpButton, &'static UiInteraction, &'static mut BackgroundColor)>,
    entities: Query<'w, 's, ()>,
    layout: Option<Res<'w, SceneEditorLayoutState>>,
    geometry: Query<'w, 's,
        (
            &'static Node,
            Option<&'static ComputedNode>,
            Option<&'static ChildOf>,
            Option<&'static SceneEditorSidebarPage>,
            Option<&'static SceneEditorSettingsPanel>,
        ),
        (Without<ContextHelpBody>, Without<SceneEditorSidebarHelpBody>, Without<ContextHelpPopup>),
    >,
}

pub fn sync_popup(scene_id: Option<&SceneId>, suppressed: bool, params: HelpPresentation) {
    let HelpPresentation {
        mut commands, locale, mut sidebar, workspace, settings, mut state, mut bodies,
        mut popups, hosts, mut titles, mut buttons, entities, layout, geometry,
    } = params;
    let suppressed = suppressed
        || (settings.as_ref().is_some_and(|settings| settings.open) && !state.from_settings);
    // 正文移到根之后不再继承来源显隐，必须仍核对原问号父链；设置帮助只受设置自身显隐限制。
    let source_hidden = match state.active {
        Some(HelpTarget::Section(source)) => trigger_visible(source, &sidebar, layout.as_deref(), &geometry)
            .is_none_or(|from_settings| from_settings != state.from_settings),
        _ => false,
    };
    if state.active.is_some()
        && (suppressed
            || source_hidden
            || state.page.as_ref().is_some_and(|saved| {
                !page_matches(
                    saved,
                    scene_id,
                    &sidebar,
                    workspace.as_deref(),
                    settings.as_deref(),
                )
            }))
    {
        close(&mut state, &mut sidebar);
    }
    // 旧帮助可由多个原动态字段组成；检查记住的家节点，而非已借到根的正文父级。
    // 至少一个原来源仍可见才接受请求，栏目收起后也不能由旧toggle状态重新打开浮层。
    let requested_legacy = sidebar.active_help().filter(|help| {
        bodies.iter().any(|(_, legacy, _, parent, home, _, _)| {
            legacy.is_some_and(|legacy| legacy.0 == *help)
                && home.map(|home| home.parent).or_else(|| parent.map(ChildOf::parent))
                    .is_some_and(|source| trigger_visible(source, &sidebar, layout.as_deref(), &geometry) == Some(false))
        })
    });
    if sidebar.active_help().is_some() && requested_legacy.is_none() {
        close(&mut state, &mut sidebar);
    }
    // 保留原toggle_help测试/只读动态正文入口；它现在请求根浮层，不恢复正文中的高度。
    if !suppressed && let Some(help) = requested_legacy {
        if state.active != Some(HelpTarget::Sidebar(help)) {
            state.active = Some(HelpTarget::Sidebar(help));
            state.pointer = None; // 非鼠标请求按原问号位置定位，不能复用上一次点击的锚点。
            state.page = Some(page(
                scene_id,
                &sidebar,
                workspace.as_deref(),
                settings.as_deref(),
            ));
            state.generation = state.generation.wrapping_add(1);
        }
    } else if matches!(state.active, Some(HelpTarget::Sidebar(_))) {
        close(&mut state, &mut sidebar);
    }
    let host = hosts.single().ok();
    let mut has_body = false;
    for (entity, legacy, generic, parent, home, mounted, mut node) in &mut bodies {
        let remembered = home.map(|home| (home.parent, home.target)).or_else(|| {
            parent.map(|parent| {
                (
                    parent.parent(),
                    legacy.map_or(HelpTarget::Section(parent.parent()), |legacy| {
                        HelpTarget::Sidebar(legacy.0)
                    }),
                )
            })
        });
        let Some((home_parent, target)) = remembered else {
            if node.display != Display::None {
                node.display = Display::None;
            }
            continue;
        };
        if !entities.contains(home_parent) {
            commands.entity(entity).try_despawn(); // 原面板已重建的旧正文不能成为孤立的第二份帮助。
            continue;
        }
        if home.is_none() {
            commands.entity(entity).insert(ContextHelpHome {
                parent: home_parent,
                target,
            });
        }
        let shown = host.is_some()
            && state.active == Some(target)
            && (legacy.is_some() || generic.is_some());
        let wanted_parent = if shown { host.unwrap() } else { home_parent };
        if parent.is_some_and(|parent| parent.parent() != wanted_parent) {
            commands.entity(entity).insert(ChildOf(wanted_parent));
        }
        if shown && mounted.is_none() {
            commands.entity(entity).insert(ContextHelpMounted);
        }
        if !shown && mounted.is_some() {
            commands.entity(entity).remove::<ContextHelpMounted>();
        }
        let display = if shown { Display::Flex } else { Display::None };
        if node.display != display {
            node.display = display;
        }
        has_body |= shown;
    }
    if !has_body && state.active.is_some() {
        close(&mut state, &mut sidebar);
    }
    let title = match state.active {
        Some(HelpTarget::Sidebar(help)) => help.title(),
        Some(HelpTarget::Section(entity)) => buttons
            .get(entity)
            .map_or("操作说明", |(button, _, _)| button.0.as_str()),
        None => "操作说明",
    };
    let locale = locale.as_deref().copied().unwrap_or_default();
    let title = locale.editor_label(title);
    for mut text in &mut titles {
        if text.as_str() != title {
            **text = title.to_owned();
        }
    }
    for mut popup in &mut popups {
        let display = if has_body {
            Display::Flex
        } else {
            Display::None
        };
        if popup.display != display {
            popup.display = display;
        }
    }
    for (_, interaction, mut background) in &mut buttons {
        let color = match interaction {
            UiInteraction::Pressed => colors::SELECT_BG_PRESSED,
            UiInteraction::Hovered => colors::SELECT_BG_HOVER,
            UiInteraction::None => colors::BUTTON_DEV_SMALL_NORMAL,
        };
        if background.0 != color {
            background.0 = color;
        }
    }
}
