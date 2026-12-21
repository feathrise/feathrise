//! F12场景编辑器左右侧栏的页签化静态布局、会话状态与增量交互系统。

use feathrise_editor_ui::InteractionButton;
use feathrise_editor_ui::metrics as ui_metrics;
use feathrise_editor_ui::localization::LocalizedText;
use crate::ui::theme as colors;
use bevy::prelude::*; // 页签与折叠说明复用统一BSN按钮外壳。
use bevy::text::FontSourceTemplate; // 侧栏静态中文标签使用项目正式字体。 // 页签沿用水墨、铜边和米白文字配色。

use super::scene::FONT_PATH; // 与其余编辑器控件共享同一字体资产路径。

mod asset_reveal; // 定位成功后一次性把高亮文件滚入当前资产页可见区域。
mod left; // 左侧双导航、顶部模块条与复用的工具表单。
mod right; // 全高工具、属性、资产与环境页，以及原唯一预设预览。
mod scene_config; // 场景配置树行与场景级属性共用程序路由。
pub(crate) mod scene_tree_search; // 图标和快捷键共用同一个查找浮窗及结果绑定。
mod systems; // 页签输入、工具跟随、显隐和水墨铜木交互样式。

pub(crate) use asset_reveal::sync_asset_reveal_scroll;
pub(crate) use left::left_sidebar; // 主三栏Scene只依赖稳定左栏构造入口。
pub(crate) use left::tool_module_bar; // 顶部模块栏与左右导航共用同一套会话页签。
#[cfg(test)]
pub(crate) use left::scene_tree_page; // 回归通过真实导航树验证选择和独立滚动。
pub(crate) use right::right_sidebar; // 主三栏Scene只依赖稳定右栏构造入口。
pub(crate) use scene_config::{SceneConfigEntries, SceneConfigRulesHost, ScenePreviewSource, current_scene_config_id, handle_scene_config_input, sync_scene_config_presentation};
#[cfg(any(test, feature = "validation"))]
pub(crate) use scene_config::SceneConfigAction;
#[cfg(feature = "validation")]
pub(crate) use scene_config::SceneConfigUnregistered;
#[cfg(test)]
pub(crate) use scene_config::{SceneConfigArrow, navigation as scene_config_navigation};
#[cfg(test)]
pub(crate) use right::{inspector_scroll, scene_page}; // 检查器回归使用真实树、属性和唯一预览宿主。
pub use feathrise_editor_domain_api::sidebars::*; // 内置与插件页签共用同一份状态、尺寸和构造入口。
pub(crate) use systems::*; // Input与Presentation阶段注册侧栏增量系统。 // 使用最终布局处理窗口与全屏不同滚动范围。

/// 布局夹具复用真实工作台；文档正文由根应用注入，这里只替换未参与测试的六个文档工厂。
#[cfg(test)]
pub(crate) fn test_document_scenes() -> feathrise_editor_documents_model::DocumentScenes {
    fn empty() -> Box<dyn Scene> { Box::new(bsn! { Node::default() }) }
    feathrise_editor_documents_model::DocumentScenes {
        panel: empty, center_host: empty, sidebar_launch: empty,
        open_selected_button: empty, search_panel: empty, replace_tab: empty,
    }
}

#[cfg(test)]
pub(crate) fn test_right_sidebar() -> impl Scene {
    right_sidebar(&test_document_scenes(), &feathrise_editor_weights::scenes(), &feathrise_editor_animation::scenes(), &feathrise_editor_audio::scenes())
}

/// 构造分组右上角问号；入口绝对定位，不再单独占一行说明开关。
pub(super) fn sidebar_help_button(help: EditorSidebarHelp) -> impl Scene {
    help_button(help, Node { position_type: PositionType::Absolute, right: px(0), top: px(0), ..default() })
}

/// 标题含可编辑行时，让帮助按钮在自己的标题行参与排版，避免越过边界盖住输入控件。
pub(super) fn sidebar_help_in_flow(help: EditorSidebarHelp) -> impl Scene {
    help_button(help, Node::default())
}

fn help_button(help: EditorSidebarHelp, position: Node) -> impl Scene {
    bsn! {
        InteractionButton
        SceneEditorSidebarHelpButton(help)
        ~{Node {
            width: px(18), height: px(18),
            flex_shrink: 0.0, // 低高度窗口由页内滚动访问。
            border: UiRect::ZERO,
            border_radius: BorderRadius::all(px(3)),
            align_items: AlignItems::Center,
            justify_content: JustifyContent::Center,
            ..position
        }}
        BackgroundColor(colors::PANEL_BG_SECTION)
        BorderColor::all(colors::COPPER_BORDER_WEAK)
        Children [
            SceneEditorSidebarHelpButtonText
            Text("?")
            TextFont {
                font: FontSourceTemplate::Handle(feathrise_editor_core::editor_font_template(FONT_PATH)),
                font_size: px(ui_metrics::FONT_HINT),
            }
            TextColor(colors::TEXT_HINT)
        ]
    }
}

/// 构造原位隐藏正文；打开只移挂此实体，浮层统一提供边框与背景。
pub(super) fn sidebar_help_body(help: EditorSidebarHelp, copy: &str) -> impl Scene {
    bsn! {
        SceneEditorSidebarHelpBody(help)
        Text(copy) @feathrise_editor_ui::localization::label_scene(copy)
        TextFont {
            font: FontSourceTemplate::Handle(feathrise_editor_core::editor_font_template(FONT_PATH)),
            font_size: px(ui_metrics::FONT_HINT),
        }
        TextColor(colors::TEXT_HINT)
        Node {
            display: Display::None, // 默认折叠且不保留任何高度。
            width: percent(100),
            flex_shrink: 0.0, min_width: px(0),
        }
    }
}
