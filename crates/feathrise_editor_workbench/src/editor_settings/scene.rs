//! 设置唯一模态壳：顶部常规/快捷键页、各自滚动正文和共用固定操作区。

use feathrise_editor_ui::InteractionButton;
use feathrise_editor_ui::metrics as ui_metrics;
use super::components::*;
use super::settings_button;
use feathrise_editor_scene_model::workbench::{
    SceneEditorSettingsButton, SceneEditorSettingsPanel, SceneEditorSettingsScaleText,
};
use feathrise_editor_scene_model::workbench::EditorSettingsAction;
use feathrise_editor_core::FONT_PATH;
use crate::context_help::section_header as help_header;
use feathrise_editor_ui::colors;
use bevy::prelude::*;
use bevy::text::{FontSourceTemplate, LineBreak};
use bevy::ui::{FocusPolicy, RelativeCursorPosition};
use feathrise_editor_core::{EditorColorTheme, EditorLocalePreference};

fn fixed_backdrop_colors() -> impl Scene {
    // ButtonColors没有Default/Template，沿共享按钮配色的原构造方式插入完整组件。
    bevy::ecs::template::template(|_| Ok(feathrise_editor_ui::ButtonColors::new(
        feathrise_editor_ui::colors::DIALOG_BACKDROP,
        feathrise_editor_ui::colors::DIALOG_BACKDROP,
        feathrise_editor_ui::colors::DIALOG_BACKDROP,
    )))
}

pub(super) fn settings_panel(build_optimization: bool) -> impl Scene {
    let mut groups: Vec<Box<dyn Scene>> = vec![Box::new(locale_group()), Box::new(blender_path_group())];
    // 只有独立编辑器具备编译和窗口调度权。游戏内 F12 继续使用原设置页。
    if build_optimization {
        groups.push(Box::new(build_optimization_group()));
    }
    groups.extend([
        Box::new(viewport_group()) as Box<dyn Scene>,
        Box::new(super::mesh_lod::panel()),
        Box::new(scale_group()),
        Box::new(wheel_scroll_group()),
        Box::new(theme_group()),
        Box::new(snapping_group()),
        Box::new(layout_group()),
    ]);
    bsn! {
        SceneEditorSettingsPanel
        Node {
            display: Display::None, position_type: PositionType::Absolute,
            left: px(0), top: px(0), width: percent(100), height: percent(100),
            padding: px(8), align_items: AlignItems::Center, justify_content: JustifyContent::Center,
        }
        FocusPolicy::default() GlobalZIndex(900)
        Children [
            InteractionButton SceneEditorSettingsButton(EditorSettingsAction::Close)
            feathrise_editor_ui::EditorDialogBackdrop
            // 遮罩Button只承载点外关闭；悬停、按压都保持同一遮罩色，不能照普通按钮增亮。
            @fixed_backdrop_colors()
            Node {
                position_type: PositionType::Absolute, left: px(0), top: px(0),
                width: percent(100), height: percent(100),
            }
            BackgroundColor(feathrise_editor_ui::colors::DIALOG_BACKDROP)
        --
            SettingsFrame ~{FocusPolicy::Block}
            // 两页共用标题、页签和底栏；操作说明只由标题问号展开，不挤占设置值正文。
            ~{Node {
                width: px(540), max_width: percent(100), height: px(540), max_height: percent(100),
                ..feathrise_editor_ui::dialog_panel_node()
            }}
            // 标题、正文、底栏与日志/详情/关闭确认共用同一套边界和背景，不再维护设置专属外框。
            BackgroundColor(feathrise_editor_ui::colors::DIALOG_BG)
            BorderColor::all(feathrise_editor_ui::colors::DIALOG_BORDER)
            Children [
                SettingsHeader
                ~{feathrise_editor_ui::dialog_header_node()}
                BackgroundColor(feathrise_editor_ui::colors::DIALOG_HEADER_BG)
                BorderColor::all(feathrise_editor_ui::colors::DIALOG_BORDER)
                Children [
                    Node { flex_grow: 1.0, min_width: px(0) }
                    Children [@help_header("设置", "更改即时生效并自动保存；完成只关闭面板。快捷键页面点击对应绑定后录入，冲突和录入进度仍在页面内明确显示。")]
                -- @close_button()]
            --
                SettingsTabs
                Node { width: percent(100), min_width: px(0), flex_shrink: 0.0,
                    column_gap: px(6), row_gap: px(4), flex_wrap: FlexWrap::Wrap,
                    padding: UiRect { left: px(12), right: px(12), top: px(4), bottom: px(0) } }
                Children [
                    @page_button("常规", EditorSettingsAction::Open, 72.0)--
                    @page_button("快捷键", EditorSettingsAction::OpenShortcuts, 84.0)
                ]
            --
                SettingsBody SettingsGeneralOnly feathrise_editor_scene_model::workbench::WorkbenchSettingsBody
                @settings_scroll_body(Display::Flex)
                Children [{groups}]
            --
                @super::shortcuts_scene::shortcut_page()
            --
                SettingsFooter
                ~{feathrise_editor_ui::dialog_footer_node()}
                BackgroundColor(feathrise_editor_ui::colors::DIALOG_HEADER_BG)
                BorderColor::all(feathrise_editor_ui::colors::DIALOG_BORDER)
                Children [

                        SettingsGeneralOnly
                        Node { min_width: px(0), flex_shrink: 0.0 }
                        Children [@utility_button("重置缩放", EditorSettingsAction::SetScale(100), 90.0)]
                    --
                        SettingsShortcutsOnly
                        Node { display: Display::None, min_width: px(0), flex_shrink: 0.0 }
                        // 与常规页重置同宽，避免窄窗切页时底栏使用不同的折行阈值。
                        Children [@utility_button("恢复默认", EditorSettingsAction::ResetShortcuts, 90.0)]
                    --
                    @utility_button("完成", EditorSettingsAction::Close, 72.0)
                ]
            ]
        ]
    }
}

pub(super) fn settings_scroll_body(display: Display) -> impl Scene {
    bsn! {
        RelativeCursorPosition::default() ScrollPosition::default() feathrise_editor_ui::EditorScrollArea
        // 内边距留在滚动视口内，两页的轨道贴齐面板右侧，行尾按钮仍有间距。
        ~{Node {
            display, flex_grow: 1.0, overflow: Overflow::scroll_y(),
            ..feathrise_editor_ui::dialog_body_node()
        }}
    }
}

pub(super) fn group_node() -> Node {
    Node {
        width: percent(100),
        min_width: px(0),
        flex_shrink: 0.0,
        flex_direction: FlexDirection::Column,
        row_gap: px(6),
        padding: UiRect::all(px(8)),
        border: UiRect::all(px(1)),
        border_radius: BorderRadius::all(px(4)),
        ..default()
    }
}

fn locale_group() -> impl Scene {
    bsn! {
        SettingsGroup ~{group_node()}
        BackgroundColor(colors::PANEL_BG_SECTION) BorderColor::all(colors::COPPER_BORDER_WEAK)
        Children [
            @help_header("界面语言", "立即切换编辑器界面语言，重启后恢复此选择。")--

                Node { width: percent(100), min_width: px(0), flex_wrap: FlexWrap::Wrap, column_gap: px(6), row_gap: px(6) }
                Children [
                    @settings_button("跟随系统", EditorSettingsAction::SetLocale(EditorLocalePreference::System), 112.0)--
                    @settings_button("简体中文", EditorSettingsAction::SetLocale(EditorLocalePreference::Chinese), 84.0)--
                    @settings_button("English", EditorSettingsAction::SetLocale(EditorLocalePreference::English), 84.0)
                ]

        ]
    }
}

fn blender_path_group() -> impl Scene {
    bsn! {
        SettingsGroup SettingsGeneralOnly BlenderPathGroup ~{Node { display: Display::None, ..group_node() }}
        BackgroundColor(colors::PANEL_BG_SECTION) BorderColor::all(colors::COPPER_BORDER_WEAK)
        Children [
            @help_header("Blender 程序", "选择本机 Blender 的可执行文件，供场景建模和人形绑定使用。")--
            Node { width: percent(100), min_width: px(0), flex_wrap: FlexWrap::Wrap, column_gap: px(6), row_gap: px(4) }
            Children [
                ~{Name::new("blender-path-choose")}
                @settings_button("选择 Blender…", EditorSettingsAction::ChooseBlenderPath, 128.0)--
                ~{Name::new("blender-path-auto")}
                @settings_button("自动查找", EditorSettingsAction::UseAutomaticBlenderPath, 104.0)
            ]--
            // 文件路径可包含不带空格的中文与目录名，按字符排版以显示完整内容。
            BlenderPathValue ~{Name::new("blender-path-value")} Text("")
            TextFont { font: FontSourceTemplate::Handle(feathrise_editor_core::editor_font_template(FONT_PATH)), font_size: px(ui_metrics::FONT_CONTROL) }
            TextColor(colors::TEXT_PRIMARY) TextLayout::linebreak(LineBreak::AnyCharacter)
            Node { width: percent(100), min_width: px(0), flex_shrink: 0.0 }
        ]
    }
}

fn scale_group() -> impl Scene {
    bsn! {
        SettingsGroup ~{group_node()}
        BackgroundColor(colors::PANEL_BG_SECTION) BorderColor::all(colors::COPPER_BORDER_WEAK)
        Children [
            @help_header("界面缩放", "手动与自动均为60%–200%，加减每次5%。自动按窗口尺寸调整，加减可微调自动比例。只影响编辑器界面，不影响运行界面或三维渲染比例。")--

                Node { width: percent(100), min_width: px(0), align_items: AlignItems::Center, column_gap: px(6) }
                Children [
                    @settings_button("−", EditorSettingsAction::DecreaseScale, 32.0)--

                        // 字形由子实体的真实行高居中，不在Text自身固定高度上伪装对齐。
                        Node { flex_grow: 1.0, min_width: px(0), height: px(28),
                            align_items: AlignItems::Center, justify_content: JustifyContent::Center }
                        Children [
                            SceneEditorSettingsScaleText Text("100%") TextLayout::no_wrap()
                            TextFont { font: FontSourceTemplate::Handle(feathrise_editor_core::editor_font_template(FONT_PATH)), font_size: px(18) }
                            TextColor(colors::TEXT_ACCENT)
                        ]
                    --
                    @settings_button("+", EditorSettingsAction::IncreaseScale, 32.0)
                ]
            --
                Node { width: percent(100), min_width: px(0), flex_wrap: FlexWrap::Wrap, column_gap: px(6), row_gap: px(4) }
                Children [
                    @settings_button("75%", EditorSettingsAction::SetScale(75), 58.0)--
                    @settings_button("100%", EditorSettingsAction::SetScale(100), 58.0)--
                    @settings_button("125%", EditorSettingsAction::SetScale(125), 58.0)--
                    @settings_button("150%", EditorSettingsAction::SetScale(150), 58.0)--
                    @settings_button("自动", EditorSettingsAction::SetAutoScale, 58.0)
                ]

        ]
    }
}

fn build_optimization_group() -> impl Scene {
    bsn! {
        SettingsGroup ~{group_node()}
        BackgroundColor(colors::PANEL_BG_SECTION) BorderColor::all(colors::COPPER_BORDER_WEAK)
        Children [
            @help_header("编译优化", "Cargo 和 DX 编译期间，空闲约 5 FPS，有操作约 15 FPS。编译结束后恢复日常帧率。")--
            Text("日常帧率上限") @feathrise_editor_ui::localization::label_scene("日常帧率上限")
            TextFont { font: FontSourceTemplate::Handle(feathrise_editor_core::editor_font_template(FONT_PATH)), font_size: px(ui_metrics::FONT_CONTROL) }
            TextColor(colors::TEXT_PRIMARY)
        --
            Node { width: percent(100), min_width: px(0), flex_wrap: FlexWrap::Wrap, column_gap: px(6), row_gap: px(4) }
            Children [
                @settings_button("不限", EditorSettingsAction::SetMaxFps(0), 76.0)--
                @settings_button("30 FPS", EditorSettingsAction::SetMaxFps(30), 72.0)--
                @settings_button("60 FPS", EditorSettingsAction::SetMaxFps(60), 72.0)--
                @settings_button("120 FPS", EditorSettingsAction::SetMaxFps(120), 76.0)--
                @settings_button("144 FPS", EditorSettingsAction::SetMaxFps(144), 76.0)
            ]
        --
            @settings_button("显示编辑器帧率", EditorSettingsAction::ToggleEditorFpsDisplay, 216.0)--
            @settings_button("编译时降低帧率", EditorSettingsAction::ToggleBuildFrameLimit, 216.0)
        ]
    }
}

/// 视口偏好独立于场景作者数据；置于首组，让各倍率下都能直接找到开关。
fn viewport_group() -> impl Scene {
    bsn! {
        SettingsGroup ~{group_node()}
        BackgroundColor(colors::PANEL_BG_SECTION) BorderColor::all(colors::COPPER_BORDER_WEAK)
        Children [
            @help_header("视口显示", "开启时按钮高亮；父场景与子场景生效，退出编辑后仍保留。")--
            @settings_button("显示地形背面", EditorSettingsAction::ToggleTerrainBackfaces, 148.0)
        ]
    }
}

fn wheel_scroll_group() -> impl Scene {
    bsn! {
        SettingsGroup ~{group_node()}
        BackgroundColor(colors::PANEL_BG_SECTION) BorderColor::all(colors::COPPER_BORDER_WEAK)
        Children [
            @help_header("滚轮步幅", "设置面板每格滚轮的移动倍率，范围 0.2 至 20，默认 1。作为个人偏好全局保存，未打开工程时也可修改。")--
            @super::wheel_scroll::slot()
        ]
    }
}

fn theme_group() -> impl Scene {
    bsn! {
        SettingsGroup ~{group_node()}
        BackgroundColor(colors::PANEL_BG_SECTION) BorderColor::all(colors::COPPER_BORDER_WEAK)
        Children [
            @help_header("主题配色", "只影响编辑器工具界面；运行界面、场景和模型颜色保持原样。")--

                SettingsThemeText Text("当前：中性深灰") @feathrise_editor_ui::localization::label_scene("当前：中性深灰")
                TextFont { font: FontSourceTemplate::Handle(feathrise_editor_core::editor_font_template(FONT_PATH)), font_size: px(ui_metrics::FONT_CONTROL) }
                TextColor(colors::TEXT_PRIMARY) TextLayout::linebreak(LineBreak::AnyCharacter)
                Node { width: percent(100), min_width: px(0), flex_shrink: 0.0 }
            --
                Node { width: percent(100), min_width: px(0), flex_wrap: FlexWrap::Wrap, column_gap: px(6), row_gap: px(4) }
                Children [
                    @settings_button("中性深灰", EditorSettingsAction::SetColorTheme(EditorColorTheme::NeutralGray), 84.0)--
                    @settings_button("石墨灰＋雾蓝", EditorSettingsAction::SetColorTheme(EditorColorTheme::GraphiteBlue), 108.0)--
                    @settings_button("暖墨铜金", EditorSettingsAction::SetColorTheme(EditorColorTheme::WarmCopper), 84.0)
                ]

        ]
    }
}

/// 吸附沿用公共数值框和原偏好事务，随常规设置正文滚动且不进入场景作者历史。
fn snapping_group() -> impl Scene {
    bsn! {
        SettingsGroup ~{group_node()}
        BackgroundColor(colors::PANEL_BG_SECTION) BorderColor::all(colors::COPPER_BORDER_WEAK)
        Children [
            @help_header("变换吸附", "工具条切换网格、吸附和移动模式，Y切换常开。Ctrl临时反转；左拖调值，左键单击精确输入，自动保存。建筑连接与90°规则优先；移动模式只改变位置取整基准。")--
            @super::snapping::input_slot(super::snapping::SnapField::Translation)--
            @super::snapping::input_slot(super::snapping::SnapField::Rotation)--
            @super::snapping::input_slot(super::snapping::SnapField::Scale)--
            @utility_button("恢复吸附默认值", EditorSettingsAction::ResetSnapping, 130.0)
        ]
    }
}

/// 布局恢复复用原动作，只恢复两栏偏好；独立卡片避免改变两页共用固定底栏的高度。
fn layout_group() -> impl Scene {
    bsn! {
        SettingsGroup ~{group_node()}
        BackgroundColor(colors::PANEL_BG_SECTION) BorderColor::all(colors::COPPER_BORDER_WEAK)
        Children [
            @help_header("侧栏布局", "侧栏宽度和显隐自动保存，下次启动恢复。恢复布局只重置两栏偏好，不改变其他设置或场景作者数据。")--
            @utility_button("恢复默认布局", EditorSettingsAction::ResetLayout, 112.0)
        ]
    }
}

fn page_button(label: &str, action: EditorSettingsAction, width: f32) -> impl Scene {
    let style = feathrise_editor_ui::dialog_button_style(false);
    bsn! {
        InteractionButton SettingsPageButton SceneEditorSettingsButton(action)
        ~{Node { width: px(width), min_width: px(0), ..style.node }}
        @feathrise_editor_ui::dialog_button_colors_scene(false)
        ~{BackgroundColor(style.colors.normal)} BorderColor::all(feathrise_editor_ui::colors::DIALOG_BORDER)
        Children [
            Text(label) @feathrise_editor_ui::localization::label_scene(label) TextLayout::no_wrap()
            TextFont { font: FontSourceTemplate::Handle(feathrise_editor_core::editor_font_template(FONT_PATH)), font_size: px(ui_metrics::FONT_CONTROL) }
            TextColor(colors::TEXT_PRIMARY)
        ]
    }
}

pub(super) fn utility_button(label: &str, action: EditorSettingsAction, width: f32) -> impl Scene {
    let style = feathrise_editor_ui::dialog_button_style(false);
    bsn! {
        InteractionButton SettingsUtilityButton SceneEditorSettingsButton(action)
        ~{Node { width: px(width), min_width: px(0), ..style.node }}
        @feathrise_editor_ui::dialog_button_colors_scene(false)
        ~{BackgroundColor(style.colors.normal)} BorderColor::all(feathrise_editor_ui::colors::DIALOG_BORDER)
        Children [
            Text(label) @feathrise_editor_ui::localization::label_scene(label) TextLayout::no_wrap()
            TextFont { font: FontSourceTemplate::Handle(feathrise_editor_core::editor_font_template(FONT_PATH)), font_size: px(ui_metrics::FONT_CONTROL) }
            TextColor(colors::TEXT_PRIMARY)
        ]
    }
}

fn close_button() -> impl Scene {
    let style = feathrise_editor_ui::dialog_close_button_style();
    bsn! {
        InteractionButton SettingsUtilityButton SceneEditorSettingsButton(EditorSettingsAction::Close)
        ~{style.node} @feathrise_editor_ui::dialog_button_colors_scene(false)
        ~{BackgroundColor(style.colors.normal)} BorderColor::all(feathrise_editor_ui::colors::DIALOG_BORDER)
        Children [
            Text("×") TextLayout::no_wrap()
            TextFont { font: FontSourceTemplate::Handle(feathrise_editor_core::editor_font_template(FONT_PATH)), font_size: px(ui_metrics::FONT_CONTROL) }
            TextColor(colors::TEXT_PRIMARY)
        ]
    }
}
