//! 资产预览固定UI结构。

use feathrise_editor_ui::InteractionButton;
use feathrise_editor_ui::metrics as ui_metrics;
use bevy::prelude::*; // BSN Scene、Node和ImageNode。
use bevy::text::FontSourceTemplate; // 使用项目中文字体。
use bevy::ui::FocusPolicy; // 图像子节点允许事件到达公共画布。
use crate::ui::theme as colors; // 沿用F12水墨铜木配色。

use super::types::*; // 预览与导航表现只按明确marker原位更新。
use crate::ui::scene::FONT_PATH; // 与资产列表共享同一字体。

/// 预览按钮复用紧凑铜边风格，不携带场景作者动作。
fn preview_button(label: &str, action: AssetPreviewAction, width: f32) -> impl Scene {
    bsn! {
        InteractionButton // 使用Bevy标准点击状态。
        AssetPreviewNavigationButton // 只让导航表现系统维护这三个按钮。
        ~{action} // BSN动态组件值显式走Template，不把动作误认成Scene。
        Node {
            width: px(width), // 固定短按钮不挤压画布宽度。
            height: px(26), // 与资产浏览器普通动作统一，画布导航仍独立绑定。
            flex_shrink: 0.0, // 宽度由工具条明确安排。
            align_items: AlignItems::Center, // 文字与按钮垂直居中。
            justify_content: JustifyContent::Center, // 短标签水平居中。
            border: UiRect::all(px(1)), // 沿用F12铜色细边。
            border_radius: BorderRadius::all(px(3)), // 与同栏其他按钮一致。
        }
        BackgroundColor(colors::BUTTON_DEV_SMALL_NORMAL) // 默认暗墨底。
        BorderColor::all(colors::COPPER_BORDER_WEAK) // 低对比边框。
        Children [
            Text(label) @feathrise_editor_ui::localization::label_scene(label) // 使用中文重置说明或普通ASCII缩放符号。
            ~{FocusPolicy::Pass} // 枚举组件显式取值，文字不能挡住父按钮。
            TextFont {
                font: FontSourceTemplate::Handle(feathrise_editor_core::editor_font_template(FONT_PATH)), // 项目统一中文字体。
                font_size: px(ui_metrics::FONT_CONTROL), // 小画布工具条保持可读且紧凑。
            }
            TextColor(colors::TEXT_PRIMARY) // 米白正文色。
        ]
    }
}

/// 侧栏和中央工具栏共用原缩放操作，宿主只决定这一组的布局与显隐。
pub(in crate::ui) fn preview_navigation_controls(sidebar: bool) -> impl Scene {
    let node = Node {
        display: if sidebar { Display::Flex } else { Display::None },
        min_width: px(0), height: px(26), align_items: AlignItems::Center, column_gap: px(3),
        flex_grow: if sidebar { 1.0 } else { 0.0 },
        flex_shrink: if sidebar { 1.0 } else { 0.0 },
        ..default()
    };
    bsn! {
        ~{node}
        Children [
            @preview_button("-", AssetPreviewAction::ZoomOut, 28.0)--
            @preview_button("重置视图", AssetPreviewAction::Reset, 70.0)--
            @preview_button("+", AssetPreviewAction::ZoomIn, 28.0)--
            AssetPreviewZoomText
            Text("100%") // 相对完整取景，不表示源图像素比例。
            TextFont {
                font: FontSourceTemplate::Handle(feathrise_editor_core::editor_font_template(FONT_PATH)),
                font_size: px(ui_metrics::FONT_CONTROL),
            }
            TextColor(colors::TEXT_VALUE)
            Node { flex_grow: 1.0, min_width: px(0), margin: UiRect::left(px(3)) }
        ]
    }
}

/// 当前引用文字和复制按钮共用紧凑横行；具体marker由调用位置声明。
pub(super) fn reference_copy_button(label: &str, action: AssetPreviewAction, in_menu: bool) -> impl Scene {
    let width = if in_menu { percent(100) } else { px(62) };
    bsn! {
        InteractionButton // 只有显式Pressed才访问系统剪贴板。
        ~{action} // 主引用与材质引用使用不同动作。
        Node {
            width: width, // 普通行保留完整引用，菜单项同宽排列。
            height: px(26),
            flex_shrink: 0.0, // 引用再长也保留复制入口。
            align_items: AlignItems::Center, // 文字垂直居中。
            justify_content: JustifyContent::Center, // 动作标签水平居中。
            border: UiRect::all(px(1)), // 弱铜边按钮。
            border_radius: BorderRadius::all(px(3)),
        }
        BackgroundColor(colors::BUTTON_DEV_SMALL_NORMAL) // 暗墨底。
        BorderColor::all(colors::COPPER_BORDER_WEAK) // 默认弱铜边。
        Children [
            Text(label) @feathrise_editor_ui::localization::label_scene(label) // 分别显示复制引用或复制材质。
            ~{FocusPolicy::Pass} // 字形不截获父按钮。
            TextFont {
                font: FontSourceTemplate::Handle(feathrise_editor_core::editor_font_template(FONT_PATH)), // 统一中文字体。
                font_size: px(8.6), // 紧凑动作字号。
            }
            TextColor(colors::TEXT_PRIMARY) // 米白动作文字。
        ]
    }
}

/// 资源身份和操作始终留在右侧属性，中央标签只迁移公共视口。
fn preview_chrome() -> impl Scene {
    bsn! {
        Node {
            width: percent(100),
            min_width: px(0),
            flex_shrink: 0.0,
            flex_direction: FlexDirection::Column,
            row_gap: px(3),
        }
        Children [

                Node { width: percent(100), flex_shrink: 0.0, column_gap: px(4), align_items: AlignItems::Center,
                    padding: UiRect::right(px(22)) } // 给绝对定位?保留横向命中区，不增加正文行。
                Children [

                        AssetPreviewTitleText ~{FocusPolicy::Pass}
                        Text("资产预览") @feathrise_editor_ui::localization::label_scene("资产预览")
                        TextFont { font: FontSourceTemplate::Handle(feathrise_editor_core::editor_font_template(FONT_PATH)), font_size: px(ui_metrics::FONT_CONTROL) }
                        TextColor(colors::TEXT_ACCENT)
                        TextLayout { linebreak: bevy::text::LineBreak::AnyCharacter }
                        Node { flex_grow: 1.0, min_width: px(0) }
                    --
                    @super::workspace::expand_button()--
                    @crate::ui::context_help::help_button("资源预览", "图片：滚轮缩放，左、中、右键拖动平移。模型：滚轮缩放，右键旋转，中键平移。单击文件在右侧查看，双击在中央标签打开；复制引用只复制当前完整身份。")
                ]
            --

                AssetPreviewMetadataText Text("")
                TextFont { font: FontSourceTemplate::Handle(feathrise_editor_core::editor_font_template(FONT_PATH)), font_size: px(ui_metrics::FONT_CONTROL) }
                TextColor(colors::TEXT_VALUE)
                Node { display: Display::None, width: percent(100), min_width: px(0), flex_shrink: 0.0 }
            --

                AssetPreviewControls // 加载成功后才显示可操作工具条。
                Node {
                    display: Display::None, // 不给不支持的文件伪造可用按钮。
                    width: percent(100), // 在右栏内部完整排列。
                    height: px(26), // 固定普通工具行高，不随全屏高度被拉伸。
                    flex_shrink: 0.0, // 把剩余高度留给画布。
                    align_items: AlignItems::Center, // 倍率和三个按钮保持同一基线。
                    column_gap: px(3), // 延续现有工具间距。
                }
                Children [
                    @preview_navigation_controls(true)
                ]

        ]
    }
}

/// 预览和复制始终作用于左树当前场景或图元；属性里没有可切换到其他对象的行。
pub(super) fn subasset_properties() -> impl Scene {
    bsn! {
        AssetPreviewSubAssetPanel
        Node { display: Display::None, width: percent(100), min_width: px(0), flex_shrink: 0.0,
            flex_direction: FlexDirection::Column, row_gap: px(3) }
        Children [
            @reference_copy_button("预览所选", AssetPreviewAction::PreviewSelected, false)--
                        AssetPreviewSubAssetStatusText crate::ui::status_bar::PanelStatusText("模型目录") feathrise_editor_ui::feedback::GlobalPanelStatus
                        Text("") TextFont { font: FontSourceTemplate::Handle(feathrise_editor_core::editor_font_template(FONT_PATH)), font_size: px(ui_metrics::FONT_HINT) }
                        TextColor(colors::TEXT_MUTED) Node { display: Display::None }
                    --
                        Node {
                            width: percent(100), // 主引用与复制按钮同行。
                            min_height: px(26), // 长路径允许自然增高但不低于复制按钮。
                            flex_shrink: 0.0, // 引用始终可核对。
                            align_items: AlignItems::Center, // 文字与按钮垂直居中。
                            column_gap: px(3), // 保持紧凑。
                        }
                        super::components::AssetPreviewPrimaryReferenceRow
                        Children [

                                AssetPreviewPrimaryReferenceText // Scene0或当前primitive完整引用。
                                Text("") // 表现系统按当前文件和目标更新。
                                TextLayout { linebreak: bevy::text::LineBreak::AnyCharacter }
                                TextFont {
                                    font: FontSourceTemplate::Handle(feathrise_editor_core::editor_font_template(FONT_PATH)), // 路径可能含中文。
                                    font_size: px(8.2), // 长引用在300px内尽量完整显示。
                                }
                                TextColor(colors::TEXT_VALUE) // 可复制值使用浅绿色。
                                Node {
                                    flex_grow: 1.0, // 占用按钮外全部宽度。
                                    min_width: px(0), // 允许路径换行。
                                }
                            --
                            @reference_copy_button("复制引用", AssetPreviewAction::CopyPrimaryReference, false) // 复制完整带#标签引用。
                        ]
                    --

                        AssetPreviewMaterialReferenceRow // Scene0时整行退出布局。
                        Node {
                            display: Display::None, // 只有单primitive拥有唯一原材质。
                            width: percent(100), // 与主引用同宽。
                            min_height: px(26), // 至少与复制按钮同高。
                            flex_shrink: 0.0, // 不隐藏材质核对信息。
                            align_items: AlignItems::Center, // 同行垂直居中。
                            column_gap: px(3), // 紧凑间距。
                        }
                        Children [

                                AssetPreviewMaterialReferenceText // MaterialN/std或DefaultMaterial/std。
                                Text("") // 由当前选择原位更新。
                                TextLayout { linebreak: bevy::text::LineBreak::AnyCharacter }
                                TextFont {
                                    font: FontSourceTemplate::Handle(feathrise_editor_core::editor_font_template(FONT_PATH)), // 路径支持中文。
                                    font_size: px(8.2), // 与主引用一致。
                                }
                                TextColor(colors::TEXT_VALUE) // 可复制值色。
                                Node {
                                    flex_grow: 1.0, // 把剩余宽度用于完整引用。
                                    min_width: px(0), // 长路径自然换行。
                                }
                            --
                            @reference_copy_button("复制材质", AssetPreviewAction::CopyMaterialReference, false) // 精确复制/std引用。
                        ]

        ]
    }
}

/// 构造资产列表下方可填满剩余高度的实际内容预览区。
pub(crate) fn asset_preview_panel(
    scenes: &feathrise_editor_documents_model::DocumentScenes,
    animation_scenes: &feathrise_editor_animation_model::assembly::AnimationScenes,
) -> impl Scene + use<> {
    let pose_toolbar = (animation_scenes.pose_toolbar)();
    let animation_panel = (animation_scenes.inline_panel)();
    let timeline_dock = (animation_scenes.timeline_dock)();
    let canvas_content = bsn! {
        AssetPreviewCanvas
        Children [
            AssetPreviewImage
            ~{FocusPolicy::Pass} // 图片本身不阻挡父画布捕获。
            UiTransform::default() // 缩放与平移只改变视觉矩阵，不撑大布局或滚动范围。
            ImageNode::default()
            Node {
                display: Display::None,
                max_width: percent(100), // Auto图像模式在双轴约束内保持源宽高比。
                max_height: percent(100),
                flex_shrink: 1.0,
            }
        --
            @super::documents::panel(scenes)-- // 同一画布按内容互斥，文本文档不创建额外三维View。
            @super::audio::scene::panel()-- // 同一音频播放器原位迁移到中央，图片/模型/正文互斥。
            @super::documents::sidebar_launch(scenes)-- // 放大后侧栏仍可打开另一个文档。

            AssetPreviewModelViewport
            ~{crate::viewport::components::ViewportSurface(crate::viewport::components::ViewportHost::Asset)}
            Visibility::Hidden // 加载期参与布局并预分配正确RTT尺寸，但绝不显示旧画面。
            Node {
                display: Display::None,
                position_type: PositionType::Absolute,
                left: px(0),
                top: px(0),
                width: percent(100),
                height: percent(100),
            }
        --
            AssetPreviewPlaceholder
            crate::ui::status_bar::PanelStatusText("资源预览") feathrise_editor_ui::feedback::GlobalPanelStatus
            ~{FocusPolicy::Pass} // 占位说明不成为额外鼠标所有者。
            Text("")
            TextLayout { linebreak: bevy::text::LineBreak::AnyCharacter }
            TextFont {
                font: FontSourceTemplate::Handle(feathrise_editor_core::editor_font_template(FONT_PATH)),
                font_size: px(ui_metrics::FONT_HINT),
            }
            TextColor(colors::TEXT_HINT)
            Node { display: Display::None }
        --
            @pose_toolbar-- // 编辑动画时常驻画布左侧，随中央 GLB 画布一起迁移。
            @super::rigging::scene::dots()--
            @super::weights::panel::viewport_tools()
        ]
    };
    let hint = bsn! {
        AssetPreviewNavigationHint // 图片与模型分别显示准确的手势说明。
        Text("") // 未加载或失败时保持隐藏。
        TextLayout { linebreak: bevy::text::LineBreak::AnyCharacter }
        TextFont {
            font: FontSourceTemplate::Handle(feathrise_editor_core::editor_font_template(FONT_PATH)), // 使用统一中文字体。
            font_size: px(ui_metrics::FONT_HINT), // 次要操作说明不抢占预览画布。
        }
        TextColor(colors::TEXT_HINT) // 沿用F12提示色。
        Node { display: Display::None } // 兼容原手势同步；说明由标题旁?展示。
    };
    let phase = bsn! {
        AssetPreviewPhaseText crate::ui::status_bar::PanelStatusText("预览阶段") feathrise_editor_ui::feedback::GlobalPanelStatus
        Text("") ~{FocusPolicy::Pass}
        TextFont { font: FontSourceTemplate::Handle(feathrise_editor_core::editor_font_template(FONT_PATH)), font_size: px(ui_metrics::FONT_HINT) }
        TextColor(colors::TEXT_MUTED) Node { display: Display::None }
    };
    let status = bsn! {
        AssetPreviewStatusText
        crate::ui::status_bar::PanelStatusText("资源预览") feathrise_editor_ui::feedback::GlobalPanelStatus
        Text("")
        TextLayout { linebreak: bevy::text::LineBreak::AnyCharacter }
        TextFont {
            font: FontSourceTemplate::Handle(feathrise_editor_core::editor_font_template(FONT_PATH)),
            font_size: px(ui_metrics::FONT_HINT),
        }
        TextColor(colors::TEXT_MUTED)
        Node { display: Display::None }
    };
    let model_caption = bsn! {
        super::EmbeddedModelCaption AssetPreviewStatusText
        Text("") ~{FocusPolicy::Pass}
        TextFont { font: FontSourceTemplate::Handle(feathrise_editor_core::editor_font_template(FONT_PATH)), font_size: px(ui_metrics::FONT_HINT) }
        TextColor(colors::TEXT_MUTED)
        Node { display: Display::None, width: percent(100), flex_shrink: 0.0 }
    };
    let workspace = crate::viewport::scene::workspace(
        crate::viewport::components::ViewportHost::Asset,
        canvas_content,
        vec![animation_panel, timeline_dock, Box::new(model_caption), Box::new(hint), Box::new(phase), Box::new(status)],
    );
    bsn! {
        super::components::AssetPreviewSidebarFrame
        Node {
            display: Display::None, // 未选择文件时，标题与侧栏装饰一起退出布局。
            width: percent(100),
            min_width: px(0),
            min_height: px(220),
            flex_grow: 1.0,
            flex_shrink: 0.0,
            flex_direction: FlexDirection::Column,
            row_gap: px(3),
            padding: UiRect::all(px(4)),
            border: UiRect::top(px(1)),
        }
        BackgroundColor(colors::PANEL_BG_SECTION)
        BorderColor::all(colors::COPPER_BORDER_WEAK)
        Children [
            @preview_chrome()--
            AssetPreviewPanel @workspace
        ]
    }
}
