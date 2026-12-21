//! 公共视口挂载绑骨投影覆盖，关节位置和交互由绑骨插件驱动。
use bevy::{prelude::*, text::FontSourceTemplate, ui::{FocusPolicy, Val2}};
use feathrise_editor_ui::{colors, metrics as ui_metrics};
use feathrise_editor_core::FONT_PATH;
use super::types::{RigLandmarkDot, RigLandmarkCaption};

fn dot(index: usize) -> impl Scene {
    bsn! {
        ~{RigLandmarkDot(index)}
        Pickable::IGNORE
        ~{FocusPolicy::Pass}
        Node {
            display: Display::None, position_type: PositionType::Absolute,
            width: px(12), height: px(12), border: UiRect::all(px(1)),
            border_radius: BorderRadius::all(px(6)),
        }
        UiTransform { translation: Val2::px(-6.0, -6.0) }
        BackgroundColor(colors::TEXT_ACCENT)
        BorderColor::all(colors::PANEL_BG_STRONG)
    }
}

/// 标记为同一画布内的投影覆盖，子标记不抢拾取，保持右键环绕与中键平移。
pub(crate) fn dots() -> impl Scene {
    bsn! {
        Pickable::IGNORE
        ~{FocusPolicy::Pass}
        Node { position_type: PositionType::Absolute, left: px(0), top: px(0), width: percent(100), height: percent(100) }
        Children [
            @dot(0)-- @dot(1)-- @dot(2)-- @dot(3)-- @dot(4)-- @dot(5)--
            @dot(6)-- @dot(7)-- @dot(8)-- @dot(9)-- @dot(10)-- @dot(11)--
            @dot(12)-- @dot(13)-- @dot(14)-- @dot(15)-- @dot(16)--
            RigLandmarkCaption Pickable::IGNORE ~{FocusPolicy::Pass}
            Node {
                display: Display::None, position_type: PositionType::Absolute,
                padding: UiRect::axes(px(6), px(3)), border: px(1), border_radius: BorderRadius::all(px(3)),
            }
            BackgroundColor(colors::PANEL_BG_STRONG) BorderColor::all(colors::TEXT_MUTED)
            Text("") TextLayout::no_wrap() TextColor(colors::TEXT_PRIMARY)
            TextFont {
                font: FontSourceTemplate::Handle(feathrise_editor_core::editor_font_template(FONT_PATH)),
                font_size: px(ui_metrics::FONT_CONTROL),
            }
        ]
    }
}
