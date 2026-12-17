//! 四个历史环境专业数值框的首次公共子树挂载。

use bevy::prelude::*; // Commands、Added槽位与字体句柄。
use feathrise_editor_ui::NumericValue;

use super::{EnvironmentNumericInput, EnvironmentNumericInputSlot, GlobalEnvironmentNumericInput, GlobalEnvironmentNumericInputSlot};
use crate::ui::scene::FONT_PATH; // 动态控件沿用F12统一中文字体。

/// 在四个 BSN 槽位内各挂载一次公共专业数值框。
pub(crate) fn setup_environment_numeric_inputs(
    mut commands: Commands, // 为Added槽位创建一次固定子树。
    slots: Query<(Entity, Option<&EnvironmentNumericInputSlot>, Option<&GlobalEnvironmentNumericInputSlot>),
        Or<(Added<EnvironmentNumericInputSlot>, Added<GlobalEnvironmentNumericInputSlot>)>>,
    asset_server: Res<AssetServer>, // 公共控件需要明确字体句柄。
    settings: Res<feathrise_editor_core::EditorSettings>, // 初始倍率来自持久设置。
) {
    for (slot, scene, global) in &slots {
        let kind = scene.map(|marker| marker.0).or(global.map(|marker| marker.0)).expect("环境槽位必须具有明确作用域");
        let font: Handle<Font> = feathrise_editor_core::editor_font(&asset_server, FONT_PATH); // 与右栏静态文字共享字体。
        let initial = match kind {
            super::EnvironmentNumericKind::SkyboxBrightness => 1_000.0, // 与场景环境默认天空盒日间亮度保持一致。
            super::EnvironmentNumericKind::EnvironmentDiffuseIntensity => 300.0, // 默认克制人物与地形的天空染色。
            super::EnvironmentNumericKind::EnvironmentSpecularIntensity => 1_000.0, // 默认保留水面斜视天空反射。
            super::EnvironmentNumericKind::SkyboxYaw => 0.0, // 默认 IBL 方向零度。
        };
        commands.entity(slot).with_children(|parent| {
            let property = kind.numeric_property(&settings);
            let value = NumericValue::F32(initial);
            if global.is_some() {
                property.spawn(parent, GlobalEnvironmentNumericInput(kind), font, value, super::field_style());
            } else {
                property.spawn(parent, EnvironmentNumericInput(kind), font, value, super::field_style());
            }
        }); // 仅创建时适配栏宽，不替换原规格、数值或精确输入缓冲。
    }
}
