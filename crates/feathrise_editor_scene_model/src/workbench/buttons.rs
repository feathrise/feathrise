//! 作者面板、目录和工作台标题栏共用的动作按钮和树图标。
use crate::{input::EditorAction, workbench::SceneEditorActionButton};
use bevy::{prelude::*, text::FontSourceTemplate};
use feathrise_editor_core::FONT_PATH;
use feathrise_editor_ui::{InteractionButton, colors, metrics as ui_metrics};

/// 固定树行共享线框图标，路径只在实体首次挂载时交给AssetServer加载。
#[derive(Component, Clone, Copy, Default)]
pub struct SceneEditorTreeGlyph(pub &'static str);

const EDITOR_BUTTON_WIDTH_SCALE: f32 = 0.9; // 兼容旧弹框与工具条的业务宽度基准。
pub const EDITOR_BUTTON_HEIGHT: f32 = 26.0; // 保持工具密度，但不再依赖过小文字腾空间。

/// 场景树、资产和作者层统一使用独立轮廓图标，图形不截获原行的点击或右键。
pub fn tree_icon(path: &'static str) -> impl Scene {
    bsn! { ~{SceneEditorTreeGlyph(path)} ImageNode::default()
        Node { width: px(16), height: px(16), flex_shrink: 0.0 } Pickable::IGNORE }
}

/// 构造保留显式业务宽度的统一铜边小按钮。
pub fn editor_button(label: &str, action: EditorAction, width: f32) -> impl Scene {
    bsn! {
        InteractionButton
        SceneEditorActionButton(action)
        Node {
            width: px(width * EDITOR_BUTTON_WIDTH_SCALE), // 旧工具条与模态继续使用既有视觉基准。
            height: px(EDITOR_BUTTON_HEIGHT),
            border: px(1),
            border_radius: BorderRadius::all(px(3)),
            align_items: AlignItems::Center,
            justify_content: JustifyContent::Center,
            padding: UiRect::horizontal(px(5)),
        }
        BackgroundColor(colors::BUTTON_DEV_SMALL_NORMAL)
        BorderColor::all(colors::COPPER_BORDER_WEAK)
        Children [
            Text(label) @feathrise_editor_ui::localization::label_scene(label)
            TextFont {
                font: FontSourceTemplate::Handle(feathrise_editor_core::editor_font_template(FONT_PATH)),
                font_size: px(ui_metrics::FONT_CONTROL),
            }
            TextColor(colors::TEXT_PRIMARY)
        ]
    }
}

/// 构造显式等宽行中的弹性按钮，中文长度不再决定相邻列宽。
pub fn flex_editor_button(label: &str, action: EditorAction) -> impl Scene {
    bsn! {
        InteractionButton
        SceneEditorActionButton(action)
        Node {
            height: px(EDITOR_BUTTON_HEIGHT),
            flex_grow: 1.0, // 同一行平均分配可用宽度。
            flex_basis: px(0), // 标签长度不参与等宽计算。
            min_width: px(0), // 三列和四列允许安全收缩。
            border: px(1),
            border_radius: BorderRadius::all(px(3)),
            align_items: AlignItems::Center,
            justify_content: JustifyContent::Center,
            padding: UiRect::horizontal(px(3)),
        }
        BackgroundColor(colors::BUTTON_DEV_SMALL_NORMAL)
        BorderColor::all(colors::COPPER_BORDER_WEAK)
        Children [
            Text(label) @feathrise_editor_ui::localization::label_scene(label)
            TextFont {
                font: FontSourceTemplate::Handle(feathrise_editor_core::editor_font_template(FONT_PATH)),
                font_size: px(ui_metrics::FONT_CONTROL),
            }
            TextColor(colors::TEXT_PRIMARY)
        ]
    }
}
