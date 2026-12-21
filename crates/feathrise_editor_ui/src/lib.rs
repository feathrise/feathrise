//! 编辑器UI库：三套可选工具主题和可复用作者控件。
//! F12 通过本库取得控件；主题独立，底层输入与游戏共用同一运行时。
pub mod colors;
pub mod continuous_list;
pub mod menu_style;
pub mod color_picker; // 水体、建模及预设使用同一套 sRGB 色块与滑杆。
pub mod metrics; // 场景与角色、装备、技能等分库共用参考图的排版尺度。
mod line_icon;
mod check_indicator;
pub use line_icon::line_icon;
pub use check_indicator::{EditorChecked, check_indicator};
pub mod animation_timeline; // 角色与场景属性动画共用帧尺、轨道与关键帧外观。
pub mod localization;
pub mod context_help; // 所有分库共用隐藏帮助正文，由根工作台的唯一浮层显露。
pub mod button_input; // 普通按钮统一在原按钮内松开时执行，真实Interaction仅用于视觉与拖动。
pub mod data_table;
pub use button_input::{CanvasPointer, DocumentCanvas, EditorButtonClick, EditorButtonInput, EditorButtonInputPlugin, UiPointerHit, update_editor_button_clicks};
pub mod feedback; // 跨分库反馈统一交给外壳底栏，不在参数正文中重复占位。
pub use feedback::PanelStatusText;
mod dialog;
mod numeric_scrub_settings; // 所有作者数值框共用速度恢复与松键保存。
mod scrollbar;
pub use scrollbar::{EditorScrollArea, EditorScrollbarPlugin, EditorScrollbarPress, EditorTextScrollArea};
pub use dialog::EditorDialogBackdrop;
pub mod theme; // 三套可选主题只作用于显式所属的编辑器绘制项。
pub use theme::{EditorCodeSurface, EditorLiteralColor, EditorNoButtonBackground, EditorPalette, EditorThemePlugin, EditorThemeRoot};
pub mod helpers;
pub mod image_preview;
pub use feathrise_ui_widgets::types;
pub mod widgets;
pub mod workspace_tabs; // 预设分库共用原有中央标签布局与互斥命中区。
pub mod viewport_tools;
use bevy::prelude::*;
pub use feathrise_ui_widgets::UiWidgetsSystemSet as EditorUiSystemSet;
pub use feathrise_ui_widgets::InteractionButton;
pub use feathrise_ui_widgets::{UiInteraction, UiInteractionPlugin, UiInteractionSystems};
pub use feathrise_ui_widgets::components;
pub use feathrise_ui_widgets::messages;
pub use feathrise_ui_widgets::resources;
pub use components::*;
pub use helpers::*;
pub use messages::*;
pub use resources::*;
pub use types::*;
pub use widgets::*;
pub use feathrise_ui_widgets::button_color_system; // 业务呈现可显式排在共享三态着色后，避免同帧相互覆盖。
pub mod window_caption_icons;
pub struct EditorUiPlugin;
impl Plugin for EditorUiPlugin {
    fn build(&self, app: &mut App) {
        if !app.is_plugin_added::<EditorButtonInputPlugin>() { app.add_plugins(EditorButtonInputPlugin); }
        if !app.is_plugin_added::<EditorThemePlugin>() { app.add_plugins(EditorThemePlugin); }
        if !app.is_plugin_added::<feathrise_ui_widgets::UiWidgetsPlugin>() {
            app.add_plugins(feathrise_ui_widgets::UiWidgetsPlugin); // 同 App 共享唯一焦点和消息处理。
        }
        localization::install(app);
        app.add_systems(PostUpdate, check_indicator::sync.before(bevy::ui::UiSystems::Layout));
        numeric_scrub_settings::install(app);
        data_table::install(app);
        if !app.is_plugin_added::<EditorScrollbarPlugin>() { app.add_plugins(EditorScrollbarPlugin); }
        if !app.is_plugin_added::<animation_timeline::TimelineDockInputPlugin>() {
            app.add_plugins(animation_timeline::TimelineDockInputPlugin);
        }
    }
}

#[cfg(test)]
mod tests;

mod text_input;
pub use text_input::{replace_single_line_value, single_line_input};
