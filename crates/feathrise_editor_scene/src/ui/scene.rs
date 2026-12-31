//! 使用Bevy Scene Notation声明场景编辑器静态外壳、顶栏、视口和底栏。

use feathrise_editor_ui::InteractionButton;
use feathrise_editor_weights_model::WeightPanelScenes;
use feathrise_editor_animation_model::assembly::AnimationScenes;
use feathrise_editor_scene_model::audio::AudioScenes;
use feathrise_editor_ui::metrics as ui_metrics;
use crate::ui::theme as colors;
use bevy::prelude::*; // BSN Scene、UI组件和布局值。
use bevy::text::FontSourceTemplate; // BSN通过AssetServer路径取得项目中文字体。

use crate::components::*; // BSN节点使用稳定业务marker而非名称匹配。
use crate::constants::EDITOR_SPLITTER_WIDTH;
use feathrise_editor_scene_model::browser::BrowserScenes;
use crate::types::{EditorAction, EditorLayoutAction, EditorPane}; // 业务动作与纯布局操作分别分派。

use super::courtyard::selection_region; // 院落框选在同一离屏画面上绘制 UI 轮廓。
use super::sidebars::{left_sidebar, right_sidebar}; // 八个侧栏页面由独立模块一次创建。
use super::terrain_conflict_dialog::terrain_conflict_dialog; // 外部GLB与脏草稿冲突时阻止继续作者输入。
use feathrise_editor_preset_workspace::{PresetWorkspaceScenePage, editor_page, tab_bar}; // 中央永久场景页与多个植被预设编辑标签共享一块大工作区。

pub(crate) use feathrise_editor_core::FONT_PATH; // 原生作者控件复用同一中文字体。

pub(crate) use feathrise_editor_scene_model::workbench::buttons::{editor_button, flex_editor_button, tree_icon, EDITOR_BUTTON_HEIGHT};

/// 构造弹框或页面内部仍有信息价值的分组标题。
pub(crate) fn section_title(label: &str) -> impl Scene {
    bsn! {
        Text(label) @feathrise_editor_ui::localization::label_scene(label)
        TextFont {
            font: FontSourceTemplate::Handle(feathrise_editor_core::editor_font_template(FONT_PATH)),
            font_size: px(ui_metrics::FONT_CONTROL),
        }
        TextColor(colors::TEXT_ACCENT)
        Node {
            margin: UiRect::bottom(px(3)),
        }
    }
}

/// 启动入口沿用原关闭F12事务，图标与文字分开着色，不改当前场景或草稿责任。
fn launch_button() -> impl Scene {
    bsn! {
        InteractionButton SceneEditorActionButton(EditorAction::Close) feathrise_editor_core::ProjectLaunchButton
        Node {
            width: px(64), height: px(EDITOR_BUTTON_HEIGHT), flex_shrink: 0.0,
            align_items: AlignItems::Center, justify_content: JustifyContent::Center,
            column_gap: px(4), padding: UiRect::horizontal(px(5)),
            border: px(1), border_radius: BorderRadius::all(px(3)),
        }
        BackgroundColor(colors::BUTTON_DEV_SMALL_NORMAL)
        BorderColor::all(colors::COPPER_BORDER_WEAK)
        Children [
            Text("▶") Pickable::IGNORE feathrise_editor_core::ProjectLaunchIcon
            Node { width: px(ui_metrics::FONT_CONTROL) }
            TextFont { font: FontSourceTemplate::Handle(feathrise_editor_core::editor_font_template(FONT_PATH)), font_size: px(ui_metrics::FONT_CONTROL) }
            TextColor(colors::TEXT_GREEN)
        --
            Text("启动") @feathrise_editor_ui::localization::label_scene("启动") Pickable::IGNORE feathrise_editor_core::ProjectLaunchLabel
            TextFont { font: FontSourceTemplate::Handle(feathrise_editor_core::editor_font_template(FONT_PATH)), font_size: px(ui_metrics::FONT_CONTROL) }
            TextColor(colors::TEXT_PRIMARY)
        ]
    }
}

/// 标题、保存/历史、筛选菜单与布局控制同用28px顶行；五种模式沿用视口左侧的唯一图标栏。
fn header_slot(item: crate::workbench::WorkbenchHeaderItem, content: impl Scene) -> impl Scene {
    bsn! { ~{item} Node { flex_shrink: 0.0 } Children [@content] }
}

pub(super) fn header() -> impl Scene {
    use crate::workbench::WorkbenchHeaderItem as Item;
    bsn! {
        super::tooltips::TooltipHeader
        crate::workbench::WorkbenchHeader
        Node {
            width: percent(100),
            height: px(28), // 场景上下文移到底栏后，26px命令按钮在一行内保持完整命中区。
            flex_shrink: 0.0,
            align_items: AlignItems::Center,
            column_gap: px(2),
            padding: UiRect::horizontal(px(6)),
            border: UiRect::bottom(px(1)),
        }
        BackgroundColor(colors::PANEL_BG_STRONG)
        BorderColor::all(colors::COPPER_BORDER_WEAK)
        Children [
            Text("编辑器") @feathrise_editor_ui::localization::label_scene("编辑器") TextFont { font: FontSourceTemplate::Handle(feathrise_editor_core::editor_font_template(FONT_PATH)), font_size: px(ui_metrics::FONT_CONTROL) }
                TextColor(colors::TEXT_PRIMARY) Node { flex_shrink: 0.0, margin: UiRect::right(px(4)) }--
            // 快捷键仍由原悬停提示说明；短标签为1280px/150%保留模式和右端操作的完整命中区。
            @header_slot(Item::Save, editor_button("保存", EditorAction::Save, 46.0))--
            @header_slot(Item::Undo, editor_button("撤销", EditorAction::Undo, 46.0))--
            @header_slot(Item::Redo, editor_button("重做", EditorAction::Redo, 46.0))--
            @header_slot(Item::History, super::history_view::toggle())--
            @header_slot(Item::Selection, crate::viewport::modes::global_mode_toolbar())--
            ~{Item::Spacer} Node { flex_grow: 1.0, min_width: px(0) }-- // 窄窗优先收缩空隙，保留右端设置和启动。
            @header_slot(Item::Navigation, layout_button("导航", EditorLayoutAction::Content, 42.0))--
            @header_slot(Item::Inspector, layout_button("工作区", EditorLayoutAction::Inspector, 52.0))--
            @header_slot(Item::Focus, layout_button("专注编辑", EditorLayoutAction::Focus, 60.0))--
            @header_slot(Item::Settings, super::editor_settings::settings_entry())--
            @launch_button()
        ]
    }
}

fn layout_button(label: &str, action: EditorLayoutAction, width: f32) -> impl Scene {
    bsn! {
        InteractionButton
        SceneEditorLayoutButton(action)
        Node {
            width: px(width), height: px(26), flex_shrink: 0.0,
            border: UiRect::bottom(px(1)), border_radius: BorderRadius::all(px(3)),
            align_items: AlignItems::Center, justify_content: JustifyContent::Center,
        }
        BackgroundColor(colors::BUTTON_DEV_SMALL_NORMAL)
        BorderColor::all(colors::COPPER_BORDER_WEAK)
        Children [
            SceneEditorLayoutButtonText(action)
            Text(label) @feathrise_editor_ui::localization::label_scene(label)
            TextFont { font: FontSourceTemplate::Handle(feathrise_editor_core::editor_font_template(FONT_PATH)), font_size: px(ui_metrics::FONT_CONTROL) }
            TextColor(colors::TEXT_PRIMARY)
        ]
    }
}

fn pane_splitter(pane: EditorPane) -> impl Scene {
    bsn! {
        InteractionButton
        SceneEditorPaneSplitter(pane)
        Node { width: px(EDITOR_SPLITTER_WIDTH), height: percent(100), flex_shrink: 0.0 }
        BackgroundColor(colors::PANEL_BG_STRONG)
    }
}

/// 中央浏览器式工作区；场景视口为永久标签，预设编辑页按需出现。
pub(super) fn viewport_panel(
    scenes: &feathrise_editor_documents_model::DocumentScenes,
    animation_scenes: &AnimationScenes,
) -> impl Scene + use<> {
    let scene_surface = bsn! {
        SceneEditorViewport EditorViewportPointerCapture::default()
        ~{crate::viewport::components::ViewportSurface(crate::viewport::components::ViewportHost::Scene)}
        bevy::ui::RelativeCursorPosition::default()
        ~{crate::viewport::scene::surface_node(true)}
        Children [@selection_region()]
    };
    let workspace = crate::viewport::scene::workspace(scene_surface, vec![
        (animation_scenes.timeline_dock)(),
        Box::new(super::asset_preview::documents::cinematic::dock()),
    ]);
    bsn! {
        Node {
            height: percent(100),
            flex_grow: 1.0,
            min_width: px(360), // 1280×720下仍保证中央视口最小可用宽度。
            min_height: px(0), // 正文可在工作台可用高度内收缩，不把公共标签挤出窗口。
            flex_direction: FlexDirection::Column,
        }
        BackgroundColor(colors::MODEL_PREVIEW_BG)
        Children [
            @tab_bar()-- // 场景、文件和预设共用顶部常驻28px行，位于视图工具栏上方。

                SceneEditorEmptyWorkspace
                Node {
                    display: Display::None,
                    width: percent(100),
                    flex_grow: 1.0,
                    min_height: px(0),
                    align_items: AlignItems::Center,
                    justify_content: JustifyContent::Center,
                }
                Children [
                    Text("尚未进入场景\n从场景目录进入场景，或从顶部工具打开预设库") @feathrise_editor_ui::localization::label_scene("尚未进入场景\n从场景目录进入场景，或从顶部工具打开预设库")
                    TextFont {
                        font: FontSourceTemplate::Handle(feathrise_editor_core::editor_font_template(FONT_PATH)),
                        font_size: px(14),
                    }
                    TextColor(colors::TEXT_MUTED)
                ]
            --

                PresetWorkspaceScenePage @workspace
            --
            @editor_page()--
            @super::asset_preview::document_center_host(scenes)-- // 放大文档与场景/预设正文互斥，共用已有原生输入子树。
            @super::asset_preview::asset_preview_center_host()-- // 图片和音频保留媒体页，三维文档只进入上面的工作台。

                crate::workbench::WorkbenchCentralPageHost
                // 工程开始与表单覆盖原中央正文，标签与两侧栏始终使用原工作台。
                Node { display: Display::None, position_type: PositionType::Absolute,
                    left: px(0), right: px(0), top: px(28), bottom: px(0),
                    min_width: px(0), min_height: px(0), flex_direction: FlexDirection::Column }
                BackgroundColor(colors::MODEL_PREVIEW_BG)

        ]
    }
}

/// 主体组合可调侧栏、固定分隔条与当前文档区，不引入任意停靠树。
fn body(
    scenes: &feathrise_editor_documents_model::DocumentScenes,
    weight_scenes: &WeightPanelScenes,
    rig_scenes: &feathrise_editor_scene_model::rigging::RigScenes,
    animation_scenes: &AnimationScenes,
    audio_scenes: &AudioScenes,
) -> impl Scene + use<> {
    // 三个大面板只在启动时分段装箱，避免完整工作台的BSN模板在Windows小栈上形成巨型临时值。
    let panes: Vec<Box<dyn Scene>> = vec![
        Box::new(left_sidebar(scenes)),
        Box::new(pane_splitter(EditorPane::Content)),
        Box::new(viewport_panel(scenes, animation_scenes)),
        Box::new(pane_splitter(EditorPane::Inspector)),
        Box::new(right_sidebar(scenes, weight_scenes, rig_scenes, animation_scenes, audio_scenes)),
    ];
    bsn! {
        Node {
            width: percent(100),
            flex_grow: 1.0,
            min_height: px(240),
            flex_direction: FlexDirection::Row,
        }
        Children [{panes}]
    }
}

/// 返回由BSN声明的完整编辑器Scene。
pub(crate) fn scene_editor_scene(
    scenes: &feathrise_editor_documents_model::DocumentScenes,
    weight_scenes: &WeightPanelScenes,
    rig_scenes: &feathrise_editor_scene_model::rigging::RigScenes,
    animation_scenes: &AnimationScenes,
    audio_scenes: &AudioScenes,
    browser: &BrowserScenes,
    build_optimization: bool,
) -> impl Scene + use<> {
    let create_scene = (browser.create)();
    let delete_scene = (browser.delete)();
    let folder = (browser.folder)();
    let drag = (browser.drag)();
    bsn! {
        SceneEditorRoot
        Node {
            display: Display::None,
            position_type: PositionType::Absolute,
            left: px(0),
            top: px(0),
            width: percent(100),
            height: percent(100),
            flex_direction: FlexDirection::Column,
        }
        GlobalZIndex(420)
        BackgroundColor(colors::OVERLAY_BG)
        Children [
            @header()--
            @super::sidebars::tool_module_bar()--
            @body(scenes, weight_scenes, rig_scenes, animation_scenes, audio_scenes)--
            @super::status_bar::footer()--
            @create_scene--
            @delete_scene--
            @terrain_conflict_dialog()--
            @folder--
            @drag--
            @super::editor_settings::settings_panel(build_optimization)--
            @super::scene_loading::scene_loading_input_blocker()--
            @super::scene_switch_dialog::scene_switch_dialog()--
            @super::sidebars::scene_tree_search::popup()--
            @super::tooltips::tooltip_popup()--
            @super::status_bar::popup()--
            @super::context_help::popup()
        ]
    }
}

/// Bevy 原 spawn() 也是 Startup 独占构造；只在这里读取稳定工厂，不改变生成时机和依赖加载。
pub(crate) fn spawn_scene_editor_scene(world: &mut World) -> bevy::ecs::error::Result {
    let scenes = *world.resource::<feathrise_editor_documents_model::DocumentScenes>();
    let weight_scenes = *world.resource::<WeightPanelScenes>();
    let rig_scenes = *world.resource::<feathrise_editor_scene_model::rigging::RigScenes>();
    let browser = *world.resource::<BrowserScenes>();
    let animation_scenes = *world.resource::<AnimationScenes>();
    let audio_scenes = *world.resource::<AudioScenes>();
    let build_optimization = cfg!(windows)
        && (world.contains_resource::<crate::standalone::StandaloneEditorMode>()
            || world.contains_resource::<crate::workbench::WorkbenchModel>());
    world.spawn_scene(scene_editor_scene(&scenes, &weight_scenes, &rig_scenes, &animation_scenes, &audio_scenes, &browser, build_optimization))?;
    Ok(())
}
