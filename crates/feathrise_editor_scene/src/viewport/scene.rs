//! 场景与资产实例共用的视口画布；宿主只追加自己的渲染表面和业务叠层。

use bevy::{
    prelude::*,
    ui::{FocusPolicy, RelativeCursorPosition},
};
use feathrise_editor_ui::UiInteraction;

use super::components::{ViewportCanvas, ViewportHost};
#[cfg(any(test, feature = "validation"))]
use super::components::ViewportWorkspace;
use crate::ui::theme as colors;

/// 场景和资产以同一完整工作区装配工具栏、画布与底部内容，宿主只注入内容实体。
pub(crate) fn workspace(
    host: ViewportHost,
    canvas_content: impl Scene,
    after_canvas: Vec<Box<dyn Scene>>,
) -> impl Scene {
    let canvas = bsn! { @canvas(host) @canvas_content };
    let mut children: Vec<Box<dyn Scene>> = vec![
        Box::new(crate::ui::viewport_toolbar::viewport_toolbar_for(host)),
        Box::new(canvas),
    ];
    children.extend(after_canvas);
    let scene = bsn! {
        ~{workspace_node()}
        BackgroundColor(colors::MODEL_PREVIEW_BG)
        Children [{children}]
    };
    #[cfg(any(test, feature = "validation"))]
    let scene = bsn! { @scene ~{ViewportWorkspace(host)} };
    scene
}

/// 公共布局同时用于首次创建和资产视口从侧栏返回中央后的恢复。
pub(crate) fn workspace_node() -> Node {
    Node {
        width: percent(100),
        flex_grow: 1.0,
        min_height: px(0),
        min_width: px(0),
        flex_direction: FlexDirection::Column,
        row_gap: px(0),
        ..default()
    }
}

/// 同一画布负责裁剪、伸缩与输入命中，宿主各自提供内容及相机。
pub(crate) fn canvas(host: ViewportHost) -> impl Scene {
    bsn! {
        ~{ViewportCanvas(host)}
        RelativeCursorPosition::default()
        UiInteraction::default()
        ~{FocusPolicy::Block}
        ~{canvas_node()}
        BackgroundColor(colors::MODEL_PREVIEW_BG)
        BorderColor::all(colors::COPPER_BORDER_WEAK)
    }
}

/// 场景动画和中央资产可随分隔条缩小；侧栏另外提供最小高度。
pub(crate) fn canvas_node() -> Node {
    Node {
        position_type: PositionType::Relative,
        width: percent(100),
        flex_grow: 1.0,
        min_height: px(0),
        align_items: AlignItems::Center,
        justify_content: JustifyContent::Center,
        overflow: Overflow::clip(),
        border: UiRect::all(px(1)),
        border_radius: BorderRadius::all(px(2)),
        ..default()
    }
}
