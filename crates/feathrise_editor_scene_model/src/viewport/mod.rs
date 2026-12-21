//! 共用文档画布的相机身份、观察参数与指针。状态按宿主区分，编辑工具不再各自投射射线。
pub mod shading;
pub mod toolbar;
mod memory;
pub use memory::{SceneEditorViewMemory, SceneEditorViewSnapshot};
mod embedded_render;
pub use embedded_render::{EmbeddedRenderView, capture_render};
mod wind;
pub use wind::{author_wind_preview, author_wind_preview_playing};
mod components;
mod pointer;
pub mod plane_pointer;
mod resources;
pub use components::*;
pub use pointer::*;
pub use resources::{MountViewport, SceneEditorViewportState, ViewportHosts};
pub const SCENE_EDITOR_BRUSH_RENDER_LAYER: usize = 31;

use feathrise_editor_ui::{metrics as ui_metrics, NumericScrubFieldStyle};

/// 场景笔刷与模型调权共用26px控件高度，标签、值与单位由公共builder生成。
pub fn brush_field_style() -> NumericScrubFieldStyle {
    NumericScrubFieldStyle {
        width: 160.0,          // 仅作为builder初值，随后将根宽度绑定到弹性槽位。
        height: 26.0,          // 与同组视图切换一致。
        border_radius: 3.0,
        column_gap: 4.0,       // 标签、数值和单位清晰分开，仍共用一个可交互根。
        label_font_size: ui_metrics::FONT_HINT,
        value_font_size: ui_metrics::FONT_CONTROL,
        unit_font_size: 10.0,  // 单位保持辅助层级，不改变业务显示换算。
    }
}

const NUMERIC_CONTROL_WIDTH: f32 = 164.0; // 公共builder的初始像素基准；创建帧将根改为整栏百分比宽度。
pub const NUMERIC_FIELD_HEIGHT: f32 = 24.0; // 数值行沿用原命中高度，不随26px动作按钮改变输入树。
const NUMERIC_FIELD_FONT_SIZE: f32 = 9.5; // 紧凑作者栏仍保持数值清晰可读。

/// 摆放、骨骼和模型数值输入共用同一紧凑规格。
pub fn numeric_field_style(axis: bool) -> NumericScrubFieldStyle {
    NumericScrubFieldStyle {
        width: NUMERIC_CONTROL_WIDTH, // 建立公共控件壳，根宽度随后跟随检查器。
        height: NUMERIC_FIELD_HEIGHT,
        border_radius: 2.0,
        column_gap: if axis { 1.0 } else { 3.0 },
        label_font_size: NUMERIC_FIELD_FONT_SIZE,
        value_font_size: NUMERIC_FIELD_FONT_SIZE,
        unit_font_size: 9.0,
    }
}

use bevy::prelude::{BackgroundColor, BorderColor};
use feathrise_editor_ui::{UiInteraction, colors};

pub fn property_button_visual(interaction: UiInteraction, selected: bool) -> (BackgroundColor, BorderColor) {
    let background = match (interaction, selected) {
        (UiInteraction::Pressed, _) => colors::BUTTON_DEV_SMALL_PRESSED,
        (UiInteraction::Hovered, _) => colors::BUTTON_DEV_SMALL_HOVERED,
        (UiInteraction::None, true) => colors::SELECT_BG,
        (UiInteraction::None, false) => colors::BUTTON_DEV_SMALL_NORMAL,
    };
    let border = if selected || interaction != UiInteraction::None {
        colors::COPPER_BORDER
    } else {
        colors::COPPER_BORDER_WEAK
    };
    (BackgroundColor(background), BorderColor::all(border))
}
