//! 地图和 GLB 共用单行工具栏和右端的多行展开入口。

use feathrise_editor_ui::{ButtonColors, InteractionButton};
use feathrise_editor_ui::metrics as ui_metrics;
use bevy::prelude::*;
use bevy::text::FontSourceTemplate;
use bevy::ui::RelativeCursorPosition;

use super::components::{ViewportAssetZoomControls, ViewportToolbar, ViewportToolbarExpandButton, ViewportToolbarScroll, ViewportViewControls, ViewportToolbarShell};
use crate::components::{SceneEditorActionButton, SceneEditorCustomActionStyle};
use crate::types::EditorAction;
use crate::ui::{brush_controls::brush_controls_panel, scene::FONT_PATH, theme as colors};
use crate::viewport::components::ViewportHost;

/// 自然文字宽度的视图切换项；继续由原动作分派和选中样式读取EditorView。
fn view_button(label: &str, action: EditorAction, host: ViewportHost) -> impl Scene {
    let tooltip = crate::ui::tooltips::TooltipAction::Editor(action);
    bsn! {
        @control_surface()
        SceneEditorActionButton(action)
        SceneEditorCustomActionStyle
        ~{host}
        crate::ui::tooltips::EditorTooltipTarget(tooltip)
        Children [
            @control_text(label, ui_metrics::FONT_CONTROL) @feathrise_editor_ui::localization::label_scene(label)
        ]
    }
}

/// 场景和中央模型预览共用按钮尺寸和暖墨表面，各自绑定独立业务动作。
pub(in crate::ui) fn control_surface() -> impl Scene {
    bsn! {
        InteractionButton
        Node {
            min_width: px(0),
            max_width: percent(100),
            height: px(26),
            flex_shrink: 0.0,
            align_items: AlignItems::Center,
            justify_content: JustifyContent::Center,
            padding: UiRect::horizontal(px(8)),
            border: UiRect::bottom(px(2)),
        }
        BackgroundColor(colors::BUTTON_DEV_SMALL_NORMAL)
        BorderColor::all(colors::COPPER_BORDER_WEAK)
    }
}

pub(in crate::ui) fn control_text(label: &str, font_size: f32) -> impl Scene {
    bsn! {
        Text(label)
        TextFont {
            font: FontSourceTemplate::Handle(feathrise_editor_core::editor_font_template(FONT_PATH)),
            font_size: px(font_size),
        }
        TextColor(colors::TEXT_PRIMARY)
        TextLayout::no_wrap()
    }
}

pub(in crate::ui) fn toolbar_layout(display: Display, controls: impl Scene) -> impl Scene {
    let row = bsn! {
        ViewportToolbarScroll
        RelativeCursorPosition::default()
        ScrollPosition::default()
        Node {
            min_width: px(0),
            min_height: px(32),
            height: px(32), // 一排26px、底部留白5px和弱分隔线1px。
            align_items: AlignItems::Center,
            align_content: AlignContent::FlexStart,
            flex_grow: 1.0,
            flex_basis: px(0),
            column_gap: px(8),
            padding: UiRect::bottom(px(5)),
            border: UiRect::bottom(px(1)),
            overflow: Overflow::scroll_x(),
        }
        BorderColor::all(colors::COPPER_BORDER_WEAK)
        @controls
    };
    bsn! {
        Node {
            display: display, width: percent(100), min_width: px(0), min_height: px(32),
            flex_shrink: 0.0, align_items: AlignItems::FlexStart, column_gap: px(3),
        }
        Children [@row--@expand_button()]
    }
}

fn expand_button() -> impl Scene {
    let name = Name::new("工具栏换行");
    let palette = ButtonColors::new(
        colors::BUTTON_DEV_SMALL_NORMAL,
        colors::BUTTON_DEV_SMALL_HOVERED,
        colors::BUTTON_DEV_SMALL_PRESSED,
    );
    bsn! {
        ViewportToolbarExpandButton
        InteractionButton ~{palette} ~{name}
        Node {
            display: Display::None, width: px(26), height: px(26), flex_shrink: 0.0,
            align_items: AlignItems::Center, justify_content: JustifyContent::Center,
            border: UiRect::all(px(1)), border_radius: BorderRadius::all(px(2)),
        }
        BackgroundColor(colors::BUTTON_DEV_SMALL_NORMAL)
        BorderColor::all(colors::COPPER_BORDER_WEAK)
        Children [@control_text("▼", ui_metrics::FONT_HINT) Pickable::IGNORE]
    }
}

pub(in crate::ui) fn control_group() -> impl Scene {
    bsn! {
        Node { min_width: px(0), height: px(26), align_items: AlignItems::Center, column_gap: px(2), flex_shrink: 0.0 }
    } // 保留自然宽度，只由整条工具栏横滚。
}

#[cfg(test)]
pub(in crate::ui) fn viewport_toolbar() -> impl Scene {
    viewport_toolbar_for(ViewportHost::Scene)
}

/// 两个宿主使用相同按钮、动作和表现系统，只注入各自的编辑参数。
pub(crate) fn viewport_toolbar_for(host: ViewportHost) -> impl Scene {
    let view_controls = bsn! {
        ViewportViewControls
        @control_group()
        Children [
            @view_button("自由", EditorAction::ViewPerspective, host)--
            @view_button("顶视", EditorAction::ViewTop, host)--
            @view_button("前视", EditorAction::ViewFront, host)--
            @view_button("侧视", EditorAction::ViewSide, host)--
            @view_button("正交", EditorAction::ToggleOrthographic, host)--
            @view_button("聚焦所选", EditorAction::FocusSelected, host)--
            @view_button("查看全图", EditorAction::FrameScene, host)
        ]
    };
    let parameters: Box<dyn Scene> = match host {
        ViewportHost::Scene => Box::new(brush_controls_panel()),
        ViewportHost::Asset => Box::new(crate::ui::asset_preview::weights::parameter_toolbar()),
    };
    let mut children: Vec<Box<dyn Scene>> = vec![
        Box::new(view_controls), Box::new(crate::viewport::snapping::toolbar(host)), parameters,
    ];
    if host == ViewportHost::Asset {
        // 独立模型标签沿用公共工具栏的横滚和换行，重置继续恢复默认方向与完整取景。
        children.insert(1, Box::new(bsn! {
            ViewportAssetZoomControls
            @crate::ui::asset_preview::preview_navigation_controls(false)
        }));
    }
    let controls = bsn! {
        ViewportToolbar
        Children [{children}]
    };
    let shell = ViewportToolbarShell(host);
    let layout = toolbar_layout(if host == ViewportHost::Scene { Display::Flex } else { Display::None }, controls);
    bsn! { ~{shell} @layout }
}
