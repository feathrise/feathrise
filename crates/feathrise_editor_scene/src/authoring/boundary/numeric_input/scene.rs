//! 墙面高度固定槽位首次挂载完整公共专业数值框。

use bevy::prelude::*; // Commands、Added槽位与字体句柄。
use feathrise_editor_core::{EditorSettings, SceneEditorScrubField}; // 初始右拖倍率来自持久设置。
use feathrise_editor_ui::{NumericScrubFieldStyle, NumericValue}; // 开箱生成标签、进度填充、数值和单位。

use super::{BoundaryField, BoundaryThicknessInput, BoundaryThicknessInputSlot}; // 子树严格复用父模块业务契约。
use crate::ui::scene::FONT_PATH; // 与左栏静态文字共享统一中文字体。

/// BSN槽位首次出现时挂载完整公共“标签+进度+数值+单位”控件。
pub(crate) fn setup_boundary_thickness_input(
    mut commands: Commands, // 在新增固定槽位下创建一次子树。
    slots: Query<Entity, Added<BoundaryThicknessInputSlot>>, // 正常唯一槽位，测试重复时各自安全创建。
    asset_server: Res<AssetServer>,                          // 公共控件接收统一字体句柄。
    settings: Res<EditorSettings>,                             // 初始右拖倍率来自持久设置。
) {
    for slot in &slots {
        let font: Handle<Font> = feathrise_editor_core::editor_font(&asset_server, FONT_PATH); // 与左栏静态文字使用同一字体。
        for field in [BoundaryField::Bottom, BoundaryField::Top] {
            let property = field.property().with_sensitivity(&settings, SceneEditorScrubField::BoundaryThickness);
            commands.entity(slot).with_children(|parent| {
                property.spawn(
                    parent, BoundaryThicknessInput(field), font.clone(), NumericValue::F32(2.0),
                    NumericScrubFieldStyle { width: 206.0, height: 24.0, ..default() },
                );
            });
        }
    }
}
