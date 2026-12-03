//! 场景与 GLB 共用的配置入口；预览按当前内容适配，工程规则只读取已进入的场景。

use crate::{authoring::EditorAuthoringSession, resources::SceneEditorState, ui::theme as colors};
use bevy::{prelude::*, text::FontSourceTemplate};
use feathrise_editor_ui::{EditorButtonClick, InteractionButton, UiInteraction, metrics::FONT_CONTROL};

use super::{EditorRightSidebarTab, EditorSidebarTab, SceneConfigPage, SceneEditorSidebarPage, SceneEditorSidebarState, FONT_PATH};
use crate::ui::scene_sidebar::{TREE_BRANCH_GAP, TREE_ICON_SIZE, load_tree_branch_images, sync_tree_branch_icon, tree_branch_button, tree_branch_fill, tree_row_icon_left};
use crate::ui::tooltips::{EditorTooltipTarget, TooltipAction};

#[derive(Clone, Copy, Component)]
pub(crate) enum SceneConfigAction {
    Toggle,
    ToggleFollow,
    ToggleCompact,
    Select(SceneConfigPage),
}

#[derive(Clone, Component, Default)]
pub(crate) struct SceneTreeActionBar;

#[derive(Clone, Component, Default)]
pub(crate) struct SceneConfigArrow;

#[derive(Clone, Copy, Component)]
pub(crate) enum SceneConfigRegion {
    Entries,
    Preview,
    Rules,
    Waiting,
}

#[derive(Clone, Component, Default)]
pub(crate) struct SceneConfigRulesHost;

#[derive(Clone, Component, Default)]
pub(crate) struct SceneConfigEntries;

#[derive(Clone, Component, Default)]
pub(crate) struct ScenePreviewSource;

/// 未登记 GLB 的配置属性来源提示，绝不借用其他场景的草稿。
#[derive(Clone, Component, Default)]
pub(crate) struct SceneConfigUnregistered;
#[derive(Clone, Component, Default)]
pub(crate) struct SceneConfigWaiting;

pub(super) fn current_glb<'a>(
    media: Option<&'a crate::ui::asset_preview::AssetPreviewWorkspace>,
    workspace: Option<&crate::ui::vegetation_preset_editor::VegetationPresetEditorState>,
) -> Option<&'a str> {
    crate::ui::asset_preview::gltf_tree::central_glb(media?, workspace?.active_tab)
}

pub(crate) fn current_scene_config_id<'a>(editor: &SceneEditorState, authoring: &'a EditorAuthoringSession) -> Option<&'a feathrise_scene_content::SceneId> {
    let draft = authoring.draft.as_ref()?;
    (editor.open && !editor.scene_transition_in_progress && editor.pending_scene_transition.is_none()
        && editor.selected_scene_id.as_ref() == Some(&draft.scene_id)).then_some(&draft.scene_id)
}

pub(super) fn scene_tree_tools_available(
    editor: &SceneEditorState, authoring: &EditorAuthoringSession,
    media: Option<&crate::ui::asset_preview::AssetPreviewWorkspace>,
    workspace: Option<&crate::ui::vegetation_preset_editor::VegetationPresetEditorState>,
    launch: Option<&feathrise_editor_core::ProjectLaunchSettings>,
) -> bool {
    // 单个 GLB 也使用同一棵树；工程 3D 的只读快照不属于作者选择。
    current_glb(media, workspace).is_some() || (launch.is_none_or(|launch| !launch.preview)
        && workspace.is_none_or(|workspace| workspace.active_tab == feathrise_editor_core::PresetWorkspaceTab::Scene)
        && current_scene_config_id(editor, authoring).is_some())
}

pub(crate) fn handle_scene_config_input(
    editor: Res<SceneEditorState>,
    authoring: Res<EditorAuthoringSession>,
    gate: crate::ui::terrain_objects::PanelWorkspaceGate,
    media: Option<Res<crate::ui::asset_preview::AssetPreviewWorkspace>>,
    workspace: Option<Res<crate::ui::vegetation_preset_editor::VegetationPresetEditorState>>,
    launch: Option<Res<feathrise_editor_core::ProjectLaunchSettings>>,
    mut sidebar: ResMut<SceneEditorSidebarState>,
    clicks: Query<(&SceneConfigAction, &EditorButtonClick), Changed<EditorButtonClick>>,
) {
    if !editor.open || editor.close_requested || editor.new_scene_dialog_open
        || editor.scene_switch_confirmation.is_some()
        || !gate.creation_buttons_allowed() || !sidebar.scene_tree_visible()
    {
        return;
    }
    if let Some((action, _)) = clicks.iter().find(|(_, click)| click.is_clicked()) {
        match action {
            SceneConfigAction::Toggle => sidebar.scene_config_expanded = !sidebar.scene_config_expanded,
            SceneConfigAction::ToggleFollow => {
                if scene_tree_tools_available(&editor, &authoring, media.as_deref(), workspace.as_deref(), launch.as_deref()) {
                    sidebar.scene_tree_follow_selection = !sidebar.scene_tree_follow_selection;
                }
            }
            SceneConfigAction::ToggleCompact => {
                if scene_tree_tools_available(&editor, &authoring, media.as_deref(), workspace.as_deref(), launch.as_deref()) {
                    sidebar.scene_tree_compact = !sidebar.scene_tree_compact;
                }
            }
            SceneConfigAction::Select(page) if sidebar.scene_config_expanded &&
                (current_glb(media.as_deref(), workspace.as_deref()).is_some() || current_scene_config_id(&editor, &authoring).is_some()) => {
                // 选择只改属性来源。保留选中的对象、顶部工具和中央页面。
                sidebar.reveal_scene_config(*page);
            }
            SceneConfigAction::Select(_) => {}
        }
    }
}

pub(crate) fn sync_scene_config_presentation(
    editor: Res<SceneEditorState>,
    authoring: Res<EditorAuthoringSession>,
    sidebar: Res<SceneEditorSidebarState>,
    media: Option<Res<crate::ui::asset_preview::AssetPreviewWorkspace>>,
    workspace: Option<Res<crate::ui::vegetation_preset_editor::VegetationPresetEditorState>>,
    launch: Option<Res<feathrise_editor_core::ProjectLaunchSettings>>,
    server: Option<Res<AssetServer>>,
    mut images: Local<Option<[Handle<Image>; 2]>>,
    mut regions: Query<(&SceneConfigRegion, &mut Node)>,
    mut toolbars: Query<&mut Node, (With<SceneTreeActionBar>, Without<SceneConfigRegion>, Without<ScenePreviewSource>, Without<SceneConfigUnregistered>, Without<SceneConfigWaiting>)>,
    mut buttons: Query<(&SceneConfigAction, &UiInteraction, &mut BackgroundColor, Has<SceneConfigArrow>)>,
    arrows: Query<&Children, With<SceneConfigArrow>>,
    mut icons: Query<&mut ImageNode>,
    mut sources: Query<(&mut Text, &mut Node), (With<ScenePreviewSource>, Without<SceneConfigRegion>, Without<SceneConfigUnregistered>, Without<SceneConfigWaiting>)>,
    mut messages: Query<(&mut Text, &mut Node, Has<SceneConfigUnregistered>),
        (Or<(With<SceneConfigUnregistered>, With<SceneConfigWaiting>)>, Without<ScenePreviewSource>, Without<SceneConfigRegion>)>,
    mut shown_glb: Local<Option<(String, SceneConfigPage)>>,
) {
    let glb = current_glb(media.as_deref(), workspace.as_deref());
    let ready = glb.is_none() && current_scene_config_id(&editor, &authoring).is_some();
    let page = sidebar.scene_config_page();
    let expanded = sidebar.scene_config_expanded;
    let tools = scene_tree_tools_available(&editor, &authoring, media.as_deref(), workspace.as_deref(), launch.as_deref());
    for mut node in &mut toolbars {
        let display = if tools { Display::Flex } else { Display::None };
        if node.display != display { node.display = display; }
    }
    for (region, mut node) in &mut regions {
        let shown = match region {
            SceneConfigRegion::Entries => expanded,
            SceneConfigRegion::Preview => (ready || glb.is_some()) && page == Some(SceneConfigPage::Preview),
            SceneConfigRegion::Rules => ready && matches!(page, Some(SceneConfigPage::Variables | SceneConfigPage::Triggers)),
            // 交替进入场景时不投影上一次的场景表单。
            SceneConfigRegion::Waiting => !ready && page.is_some()
                && !(glb.is_some() && page == Some(SceneConfigPage::Preview)),
        };
        let display = if shown { Display::Flex } else { Display::None };
        if node.display != display { node.display = display; }
    }
    if images.is_none() && let Some(server) = server.as_deref() {
        *images = Some(load_tree_branch_images(server));
    }
    for children in &arrows {
        if let Some(images) = &*images && let Some(child) = children.first()
            && let Ok(mut icon) = icons.get_mut(*child)
        {
            sync_tree_branch_icon(!expanded, true, images, &mut icon);
        }
    }
    for (action, interaction, mut fill, arrow) in &mut buttons {
        let color = match action {
            SceneConfigAction::Toggle if arrow => tree_branch_fill(true, *interaction),
            SceneConfigAction::Select(_) if !ready && glb.is_none() => BackgroundColor(colors::SLOT_BG),
            SceneConfigAction::Select(item) => BackgroundColor(super::sidebar_tab_background(*interaction, page == Some(*item))),
            SceneConfigAction::Toggle => BackgroundColor(super::sidebar_tab_background(*interaction, false)),
            SceneConfigAction::ToggleFollow => BackgroundColor(super::sidebar_tab_background(*interaction, sidebar.scene_tree_follow_selection)),
            SceneConfigAction::ToggleCompact => BackgroundColor(super::sidebar_tab_background(*interaction, sidebar.scene_tree_compact)),
        };
        fill.set_if_neq(color);
    }
    // 旧地图的基础网格来源沿用当前草稿，只在预览页实有来源时占一行。
    let source = authoring.draft.as_ref().filter(|_| ready).and_then(|draft| {
        let terrain = &draft.manifest.terrain;
        if draft.manifest.terrains.is_some() || terrain.is_empty() { return None; }
        if terrain.kind == feathrise_scene_content::SceneTerrainKind::SparseClipmap {
            Some(terrain.height_path.as_deref().unwrap_or("尚未指定稀疏高度块"))
        } else {
            Some(terrain.glb_path.as_str())
        }
    });
    for (mut text, mut node) in &mut sources {
        let display = if source.is_some() { Display::Flex } else { Display::None };
        if node.display != display { node.display = display; }
        if let Some(source) = source && text.strip_prefix("基础网格来源  ") != Some(source) {
            **text = format!("基础网格来源  {source}");
        }
    }
    for (mut text, mut node, unregistered) in &mut messages {
        let display = if unregistered == glb.is_some() { Display::Flex } else { Display::None };
        if node.display != display { node.display = display; }
        if unregistered && let (Some(path), Some(page)) = (glb, page) {
            if shown_glb.as_ref().is_none_or(|(old, selected)| old != path || *selected != page) {
                let section = match page {
                    SceneConfigPage::Preview => "场景预览",
                    SceneConfigPage::Variables => "场景变量",
                    SceneConfigPage::Triggers => "场景触发",
                };
                **text = format!("当前 GLB：{path}\n{section}：此文件尚未登记为工程场景。");
                *shown_glb = Some((path.to_owned(), page));
            }
        }
    }
}

pub(crate) fn navigation() -> impl Scene {
    bsn! {
        Node { width: percent(100), min_width: px(0), min_height: px(24), flex_direction: FlexDirection::Column, row_gap: px(2) }
        Children [
            ~{crate::ui::scene_sidebar::tree_section_header()}
            BackgroundColor(colors::PANEL_BG_STRONG)
            Children [
                // 配置标题和工具是并列命中区，点击定位或查找不会展开设置。
                InteractionButton ~{Name::new("场景配置")} ~{SceneConfigAction::Toggle}
                Node { min_width: px(0), height: percent(100), flex_grow: 1., align_items: AlignItems::Center,
                    column_gap: px(TREE_BRANCH_GAP), border_radius: BorderRadius::all(px(2)) }
                BackgroundColor(colors::PANEL_BG_STRONG)
                Children [@tree_branch_button() SceneConfigArrow ~{SceneConfigAction::Toggle}-- @caption("场景配置")]--
                SceneTreeActionBar
                Node { display: Display::None, flex_shrink: 0., column_gap: px(2), align_items: AlignItems::Center }
                Children [
                    @tree_tool_button("跟随视口选择", TooltipAction::SceneTreeFollow, follow_icon())
                        ~{SceneConfigAction::ToggleFollow}--
                    @tree_tool_button("查找场景对象", TooltipAction::SceneTreeSearch, crate::ui::scene::tree_icon("icons/editor/tool_search.png"))
                        ~{feathrise_editor_ui::ButtonColors::new(colors::PANEL_BG_STRONG, colors::SELECT_BG_HOVER, colors::SELECT_BG_PRESSED)}
                        super::scene_tree_search::OpenSceneTreeSearch--
                    @tree_tool_button("精简显示", TooltipAction::SceneTreeCompact, compact_icon())
                        ~{SceneConfigAction::ToggleCompact}
                ]
            ]--

            ~{SceneConfigRegion::Entries} SceneConfigEntries bevy::ui::RelativeCursorPosition::default() ScrollPosition::default() feathrise_editor_ui::EditorScrollArea
            // 矮窗口只压缩这三项的滚动区，主场景根和对象列表仍可浏览。
            Node { display: Display::None, width: percent(100), min_width: px(0), min_height: px(0),
                flex_direction: FlexDirection::Column, row_gap: px(1), overflow: Overflow::scroll_y() }
            Children [
                @entry("场景预览", SceneConfigPage::Preview)--
                @entry("场景变量", SceneConfigPage::Variables)--
                @entry("场景触发", SceneConfigPage::Triggers)
            ]
        ]
    }
}

fn tree_tool_button(label: &'static str, tooltip: TooltipAction, icon: impl Scene) -> impl Scene {
    bsn! {
        InteractionButton ~{Name::new(label)} EditorTooltipTarget(tooltip)
        Node { width: px(20), height: px(21), align_items: AlignItems::Center, justify_content: JustifyContent::Center,
            flex_shrink: 0., border_radius: BorderRadius::all(px(3)) }
        BackgroundColor(colors::PANEL_BG_STRONG)
        Children [@icon]
    }
}

fn compact_icon() -> impl Scene {
    // 递减的细线对应逐级过滤，沿用头部工具的逻辑尺寸和主题色。
    bsn! {
        Node { width: px(14), height: px(14), flex_direction: FlexDirection::Column,
            align_items: AlignItems::Center, justify_content: JustifyContent::Center, row_gap: px(3) }
        Pickable::IGNORE
        Children [@compact_line(14.)-- @compact_line(10.)-- @compact_line(6.)]
    }
}

fn compact_line(width: f32) -> impl Scene {
    bsn! { Node { width: px(width), height: px(1) } BackgroundColor(colors::TEXT_PRIMARY) Pickable::IGNORE }
}

fn follow_icon() -> impl Scene {
    // 矢量准星沿用主题前景色，在不同界面倍率下保持清晰的命中和选中反馈。
    bsn! {
        Node { width: px(14), height: px(14), align_items: AlignItems::Center, justify_content: JustifyContent::Center }
        Pickable::IGNORE
        Children [
            Node { position_type: PositionType::Absolute, width: px(10), height: px(10), border: px(1), border_radius: BorderRadius::all(px(5)) }
            BorderColor::all(colors::TEXT_PRIMARY) Pickable::IGNORE--
            Node { position_type: PositionType::Absolute, width: px(14), height: px(1) }
            BackgroundColor(colors::TEXT_PRIMARY) Pickable::IGNORE--
            Node { position_type: PositionType::Absolute, width: px(1), height: px(14) }
            BackgroundColor(colors::TEXT_PRIMARY) Pickable::IGNORE
        ]
    }
}

fn caption(label: &'static str) -> impl Scene {
    bsn! {
        Text(label) @feathrise_editor_ui::localization::label_scene(label) Pickable::IGNORE TextLayout::no_wrap()
        TextFont { font: FontSourceTemplate::Handle(feathrise_editor_core::editor_font_template(FONT_PATH)), font_size: px(FONT_CONTROL) }
        TextColor(colors::TEXT_PRIMARY)
    }
}

fn entry(label: &'static str, page: SceneConfigPage) -> impl Scene {
    bsn! {
        InteractionButton ~{Name::new(label)} ~{SceneConfigAction::Select(page)}
        Node { width: percent(100), min_width: px(0), height: px(24), flex_shrink: 0.0, align_items: AlignItems::Center,
            padding: UiRect { left: tree_row_icon_left(1, TREE_ICON_SIZE), right: px(4), ..UiRect::ZERO },
            column_gap: px(TREE_BRANCH_GAP), border_radius: BorderRadius::all(px(3)), overflow: Overflow::clip_x() }
        BackgroundColor(colors::PANEL_BG_STRONG)
        Children [@caption(label)]
    }
}

pub(super) fn properties() -> impl Scene {
    bsn! {
        SceneEditorSidebarPage(EditorSidebarTab::Right(EditorRightSidebarTab::SceneConfig))
        Node { display: Display::None, width: percent(100), min_width: px(0), min_height: px(0), flex_grow: 1.0, flex_direction: FlexDirection::Column, overflow: Overflow::clip() }
        Children [
            ~{SceneConfigRegion::Preview} ~{Name::new("场景预览属性")}
            crate::components::SceneEditorRightPanelScroll bevy::ui::RelativeCursorPosition::default() ScrollPosition::default() feathrise_editor_ui::EditorScrollArea
            Node { display: Display::None, width: percent(100), min_width: px(0), min_height: px(0),
                flex_grow: 1.0, flex_basis: px(0), flex_direction: FlexDirection::Column, overflow: Overflow::scroll_y() }
            Children [@crate::ui::terrain_shading::terrain_shading_controls()]--

            ~{SceneConfigRegion::Rules} SceneConfigRulesHost ~{Name::new("场景规则属性")}
            crate::components::SceneEditorRightPanelScroll bevy::ui::RelativeCursorPosition::default() ScrollPosition::default() feathrise_editor_ui::EditorScrollArea
            Node { display: Display::None, width: percent(100), min_width: px(0), min_height: px(0),
                flex_grow: 1.0, flex_basis: px(0), flex_direction: FlexDirection::Column, overflow: Overflow::scroll_y() }--

            ~{SceneConfigRegion::Waiting}
            Node { display: Display::None, padding: UiRect::all(px(6)), flex_direction: FlexDirection::Column }
            Children [
                SceneConfigWaiting Text("等待当前场景就绪") @feathrise_editor_ui::localization::label_scene("等待当前场景就绪")
                TextFont { font: FontSourceTemplate::Handle(feathrise_editor_core::editor_font_template(FONT_PATH)), font_size: px(FONT_CONTROL) }
                TextColor(colors::TEXT_PRIMARY)--
                SceneConfigUnregistered Text("") TextLayout { linebreak: bevy::text::LineBreak::AnyCharacter }
                TextFont { font: FontSourceTemplate::Handle(feathrise_editor_core::editor_font_template(FONT_PATH)), font_size: px(FONT_CONTROL) }
                TextColor(colors::TEXT_PRIMARY) Node { display: Display::None, min_width: px(0) }
            ]
        ]
    }
}
