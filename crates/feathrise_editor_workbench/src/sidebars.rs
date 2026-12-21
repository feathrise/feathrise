//! 公共页签、模块切换和内容显隐。场景只给出当前文档、领域名称和工具选中结果。
use bevy::{ecs::system::SystemParam, prelude::*};
use feathrise_editor_core::{PresetWorkspaceState, SceneEditorNumericScrubMouseGuard};
use feathrise_editor_domain_api::sidebars::*;
use feathrise_editor_scene_model::EditorTool;
use feathrise_editor_ui::{EditorButtonClick, UiInteraction, colors, localization::{EditorLocale, LocalizedText}};

/// 返回编辑工具应定位的顶部模块；Inspect仅保留枚举回退，选择模式不触发自动切页。
pub const fn left_tab_for_tool(tool: EditorTool) -> EditorLeftSidebarTab {
    match tool {
        EditorTool::Inspect
        | EditorTool::Raise
        | EditorTool::VolumeDig
        | EditorTool::VolumeFill
        | EditorTool::VolumeSmooth
        | EditorTool::VolumeFlatten
        | EditorTool::Lower
        | EditorTool::Smooth
        | EditorTool::Flatten
        | EditorTool::Puddles // 积水与地表共用地形页公共笔刷参数。
        | EditorTool::Surface => EditorLeftSidebarTab::Terrain,
        EditorTool::Vegetation => EditorLeftSidebarTab::Vegetation,
        EditorTool::Water | EditorTool::RiverSpline | EditorTool::Waterfall => {
            EditorLeftSidebarTab::Water
        }
        EditorTool::Domain(id) => EditorLeftSidebarTab::Domain(id),
        EditorTool::Building | EditorTool::WallLine => EditorLeftSidebarTab::Building,
        EditorTool::PlaceAsset => EditorLeftSidebarTab::Scene,
        EditorTool::Portal | EditorTool::Boundary | EditorTool::MotionTrigger | EditorTool::LocationRegion => {
            EditorLeftSidebarTab::Gameplay
        }
    }
}

#[derive(SystemParam)]
pub struct SidebarInput<'w, 's> {
    controls: Query<'w, 's, (&'static EditorButtonClick, &'static SceneEditorSidebarTabButton), Changed<EditorButtonClick>>,
    numeric_scrub_mouse: Res<'w, SceneEditorNumericScrubMouseGuard>,
    workspace: Option<ResMut<'w, PresetWorkspaceState>>,
    state: ResMut<'w, SceneEditorSidebarState>,
}

/// 只有领域页签主动切换场景工具；普通导航保持当前作者工具和文档。
pub fn select(dialog_open: bool, input: SidebarInput) -> Option<EditorTool> {
    let SidebarInput { controls, numeric_scrub_mouse, mut workspace, mut state } = input;
    if numeric_scrub_mouse.blocked() {
        return None; // Changed tick仍由查询推进，本次物理点击不会在解锁后重放。
    }
    if dialog_open {
        return None; // 新建/资料弹框独占本帧点击，底层页签不得在关闭后补触发切模块。
    }
    let mut selected_tool = None;
    for (interaction, tab_button) in &controls {
        if !interaction.is_clicked() {
            continue;
        }
        match tab_button.0 {
            EditorSidebarTab::Navigator(tab) => state.navigator = tab,
            EditorSidebarTab::Left(tab) => {
                state.left = tab;
                state.right = state.dynamic_tool_page(); // 当前作者上下文使用独立工具栏目。
                if let EditorLeftSidebarTab::Domain(id) = tab {
                    selected_tool = Some(EditorTool::Domain(id));
                    if let Some(workspace) = workspace.as_mut() {
                        workspace.active_tab =
                            feathrise_editor_core::PresetWorkspaceTab::Scene;
                        workspace.touch_ui();
                    }
                }
            }
            EditorSidebarTab::Right(EditorRightSidebarTab::Tools) => state.right = state.dynamic_tool_page(),
            EditorSidebarTab::Right(EditorRightSidebarTab::Scene) => state.reveal_properties(),
            EditorSidebarTab::Right(tab) => state.right = tab,
        }
    }
    selected_tool
}

pub fn follow(tool: EditorTool, dialog_open: bool, cuboid: bool, mut state: ResMut<SceneEditorSidebarState>) {
    if cuboid {
        state.observed_tool = tool;
        state.left = EditorLeftSidebarTab::Meshes;
        state.right = EditorRightSidebarTab::Tools;
        return; // 内置来源归统一网格面板，不能被普通GLB摆放自动抢到玩法/资产页。
    }
    state.observed_tool = tool; // 先登记本次真实变化，后续稳定帧直接退出。
    if dialog_open {
        return; // 模态期间工具变化不得把左栏从场景模块抢到地形等工具页。
    }
    if tool != EditorTool::Inspect {
        state.left = left_tab_for_tool(tool); // 模块记忆独立于左侧目录/场景导航。
        state.right = EditorRightSidebarTab::Tools;
    }
    if tool == EditorTool::PlaceAsset {
        state.navigator = EditorNavigatorTab::Assets;
        state.reveal_asset_properties(); // 来源列表位于左栏，右侧仅保留所选文件属性和预览。
    }
}

#[derive(SystemParam)]
pub struct SidebarPresentation<'w, 's> {
    locale: Option<Res<'w, EditorLocale>>,
    controls: Query<'w, 's,
        (
            &'static UiInteraction,
            Option<&'static SceneEditorSidebarTabButton>,
            Option<&'static SceneEditorSidebarHelpButton>,
            &'static Children,
            &'static mut BackgroundColor,
            &'static mut BorderColor,
        ),
        Or<(
            With<SceneEditorSidebarTabButton>,
            With<SceneEditorSidebarHelpButton>,
        )>,
    >,
    texts: Query<'w, 's,
        (
            &'static mut Text,
            &'static mut TextColor,
            Option<&'static mut LocalizedText>,
            Option<&'static SceneEditorSidebarTabText>,
            Option<&'static SceneEditorSidebarHelpButtonText>,
        ),
        Or<(
            With<SceneEditorSidebarTabText>,
            With<SceneEditorSidebarHelpButtonText>,
        )>,
    >,
    layouts: ParamSet<'w, 's, (
        Query<'w, 's, (&'static SceneEditorSidebarPage, &'static mut Node)>,
        Query<'w, 's, (&'static SceneEditorSidebarHelpBody, &'static mut Node), Without<crate::context_help::components::ContextHelpMounted>>,
        Query<'w, 's, &'static mut Node, With<feathrise_editor_domain_api::DomainToolsHost>>,
    )>, // 页面与帮助正文都写Node，ParamSet避免静态marker误组合时产生别名。
}

/// 标签、正文和根帮助窗口共用同一份活动页状态。
pub fn present(
    state: &SceneEditorSidebarState,
    tree_key: &'static str,
    controller_properties: bool,
    domain_label: Option<&str>,
    presentation: SidebarPresentation,
) {
    let SidebarPresentation { locale, mut controls, mut texts, mut layouts } = presentation;
    let locale = locale.as_deref().copied().unwrap_or_default();
    for mut node in &mut layouts.p2() {
        let active = matches!(state.left, EditorLeftSidebarTab::Domain(_));
        let display = if active { Display::Flex } else { Display::None };
        if node.display != display { node.display = display; }
        if node.flex_grow != 1.0 { node.flex_grow = 1.0; }
    }
    for (page, mut node) in &mut layouts.p0() {
        // 状态机的实际预览独占同一个属性正文，不把原文件信息或场景表单挤到预览上方。
        let replaced = controller_properties && matches!(page.0, EditorSidebarTab::Right(
            EditorRightSidebarTab::Scene | EditorRightSidebarTab::Assets | EditorRightSidebarTab::SceneEntry));
        // 文件详情是检查器正文的一组内容，沿用同一个滚动宿主。
        let inspector = page.0 == EditorSidebarTab::Right(EditorRightSidebarTab::Scene)
            && state.right == EditorRightSidebarTab::Assets;
        let display = if !replaced && (inspector || state.page_visible(page.0)) {
            Display::Flex // 活动页恢复原有ScrollPosition并参与布局。
        } else {
            Display::None // 非活动页完全退出布局但实体与滚动值保留。
        };
        if node.display != display {
            node.display = display; // 稳定活动页不重复触发布局Changed。
        }
    }

    for (_, mut node) in &mut layouts.p1() {
        if node.display != Display::None {
            node.display = Display::None; // 未挂入浮层的原正文永远不参与面板布局。
        }
    }

    for (interaction, tab_button, help_button, children, mut background, mut border) in
        &mut controls
    {
        let tab_active = tab_button.is_some_and(|button| state.tab_active(button.0));
        let help_active = help_button.is_some_and(|button| state.help_expanded(button.0));
        let selected = tab_active || help_active;
        let background_color = if tab_button.is_some() {
            sidebar_tab_background(*interaction, selected)
        } else {
            // 页内帮助按钮继续沿用普通按钮底色。
            match (*interaction, selected) {
                (UiInteraction::Pressed, _) => colors::SELECT_BG_PRESSED,
                (UiInteraction::Hovered, _) => colors::SELECT_BG_HOVER,
                (UiInteraction::None, true) => colors::SELECT_BG,
                (UiInteraction::None, false) => colors::BUTTON_DEV_SMALL_NORMAL,
            }
        };
        if background.0 != background_color {
            background.0 = background_color; // 只在交互或活动态真正变化时写颜色。
        }
        let border_color = BorderColor::all(if selected {
            colors::COPPER_BORDER // 活动页或已展开说明使用更清晰铜边。
        } else {
            colors::COPPER_BORDER_WEAK
        });
        if *border != border_color {
            *border = border_color; // 稳定页签不重复标记边框Changed。
        }
        for child in children.iter() {
            let Ok((mut text, mut text_color, localized, tab_text, help_text)) = texts.get_mut(child) else {
                continue;
            };
            if tab_text.is_some() {
                if tab_button.is_some_and(|button| button.0 == EditorSidebarTab::Navigator(EditorNavigatorTab::SceneTree)) {
                    if let Some(mut localized) = localized {
                        localized.set_if_neq(LocalizedText::new(tree_key));
                    }
                    let label = locale.text(tree_key);
                    if text.as_str() != label { **text = label.to_owned(); }
                } else if tab_button.is_some_and(|button| button.0 == EditorSidebarTab::Right(EditorRightSidebarTab::Tools)) {
                    let label = if state.dynamic_tool_page() == EditorRightSidebarTab::Surface {
                        locale.text("mesh.surface.toggle")
                    } else if state.weight_available {
                        if locale == feathrise_editor_ui::localization::EditorLocale::English { "Weights" } else { "权重" }
                    } else if state.rigging_available {
                        locale.text("rig.tab")
                    } else if let EditorLeftSidebarTab::Domain(_) = state.left {
                        domain_label.unwrap_or("扩展")
                    } else if state.left == EditorLeftSidebarTab::Meshes {
                        locale.text("sidebar.mesh")
                    } else {
                        locale.editor_label(state.left.label())
                    };
                    if text.as_str() != label {
                        **text = label.to_owned(); // 动态栏目名称只跟随创建与工具模块，不跟随场景选中对象。
                    }
                }
                let color = sidebar_tab_text_color(tab_active);
                if text_color.0 != color {
                    text_color.0 = color; // 活动文字色稳定时保持只读。
                }
            }
            if help_text.is_some()
                && let Some(help_button) = help_button
            {
                let expanded = state.help_expanded(help_button.0);
                let label = "?";
                let color = if expanded { colors::TEXT_ACCENT } else { colors::TEXT_HINT };
                if text.as_str() != label {
                    **text = label.to_owned(); // 只在展开箭头改变时更新字符串。
                }
                if text_color.0 != color {
                    text_color.0 = color; // 折叠说明保持提示色，展开后使用强调色。
                }
            }
        }
    }
}
