//! 场景、动画与蒙皮共用的视口对象工具栏。宿主仅绑定可用操作，命中区、按钮与图标由此装配。

use crate::{InteractionButton, UiInteraction, colors};
use bevy::{asset::HandleTemplate, prelude::*, ui::{FocusPolicy, RelativeCursorPosition}};
use feathrise_editor_core::viewport::ViewportMode;

pub const MODE_BUTTON_SIZE: f32 = 30.0;
pub const MODE_ICON_SIZE: f32 = 20.0;
pub const MODE_RAIL_WIDTH: f32 = MODE_BUTTON_SIZE + 6.0;

/// 文档共用同一组按钮。专用工具只提供当前选择，形状、排列、显隐和选中态由竖栏负责。
#[derive(Component, Clone, Copy, Default)]
pub struct ToolRail {
    pub pose: Option<ViewportMode>,
    pub weights: Option<ViewportMode>,
}

#[derive(Component, Clone, Copy)]
pub struct Tool(pub ViewportMode);

pub fn rail(bind: impl Fn(ViewportMode) -> Box<dyn Scene>) -> impl Scene {
    use ViewportMode::*;
    let buttons: Vec<Box<dyn Scene>> = [
        (Select, "选择", "icons/editor/tool_select.png"),
        (Move, "移动", "icons/editor/tool_move.png"),
        (Rotate, "旋转", "icons/editor/tool_rotate.png"),
        (Scale, "缩放", "icons/editor/tool_scale.png"),
        (Transform, "变换", "icons/editor/tool_transform.png"),
        (Edit, "编辑", "icons/editor/tool_edit.png"),
    ].into_iter().map(|(mode, label, path)| {
        let binding = bind(mode);
        let icon = HandleTemplate::Path(path.into());
        Box::new(bsn! {
            @binding ~{Tool(mode)} InteractionButton ~{Name::new(label)} ~{FocusPolicy::Block}
            Node { width: px(MODE_BUTTON_SIZE), height: px(MODE_BUTTON_SIZE), flex_shrink: 0.0,
                align_items: AlignItems::Center, justify_content: JustifyContent::Center,
                border: px(1), border_radius: BorderRadius::all(px(2)) }
            BackgroundColor(colors::SLOT_BG) BorderColor::all(colors::COPPER_BORDER_WEAK)
            Children [ImageNode { image: icon, color: colors::TEXT_PRIMARY }
                Node { width: px(MODE_ICON_SIZE), height: px(MODE_ICON_SIZE), flex_shrink: 0.0 }
                ~{FocusPolicy::Pass} Pickable::IGNORE]
        }) as Box<dyn Scene>
    }).collect();
    bsn! { ToolRail::default() RelativeCursorPosition::default() UiInteraction::default() ~{FocusPolicy::Block} ZIndex(25)
        Node { position_type: PositionType::Absolute, left: px(8), top: px(8),
            width: px(MODE_RAIL_WIDTH), flex_direction: FlexDirection::Column, row_gap: px(2),
            padding: UiRect::all(px(2)), border: px(1), border_radius: BorderRadius::all(px(2)) }
        BackgroundColor(colors::PANEL_BG_STRONG) BorderColor::all(colors::COPPER_BORDER_WEAK)
        Children [{buttons}]
    }
}
