//! 工程目录浏览与所选文件属性分区；保留固定行池与唯一预览。

use feathrise_editor_ui::InteractionButton;
use feathrise_editor_ui::metrics as ui_metrics;
use feathrise_editor_documents_model::search::components::SearchAction;
use bevy::prelude::*;
use bevy::text::{FontSourceTemplate, LineBreak};
use bevy::ui::{FocusPolicy, RelativeCursorPosition};

use super::components::*;
use super::types::SidebarField;
use crate::components::{
    SceneEditorAssetList, SceneEditorAssetListTitle,
    SceneEditorLeftPanelScroll,
};
use crate::ui::scene::FONT_PATH;
use crate::ui::scene_sidebar::TREE_DISCLOSURE_ICON_SIZE;
use crate::ui::sidebars::{
    EditorNavigatorTab, EditorRightSidebarTab, EditorSidebarHelp, EditorSidebarTab,
    SceneEditorSidebarPage, sidebar_help_body, sidebar_help_in_flow,
};
use crate::ui::theme as colors;
use crate::ui::asset_thumbnails::ViewModeButton;
use crate::ui::project_browser::{
    ProjectBrowserContent, ProjectBrowserView, directory_toolbar, refresh_button, toolbar_button,
};
use crate::ui::tooltips::{EditorTooltipTarget, TooltipAction};
use super::super::{components::AssetPreviewWorkspaceAction, types::AssetPreviewAction};

fn field(field: SidebarField, initial: &str) -> impl Scene {
    let feedback = matches!(field, SidebarField::DirectoryFeedback | SidebarField::CopyFeedback)
        .then(|| bsn! { ~{crate::ui::status_bar::PanelStatusText("资产目录")} feathrise_editor_ui::feedback::GlobalPanelStatus });
    (bsn! {
        ~{AssetSidebarText(field)}
        Text(initial) ~{FocusPolicy::Pass}
        TextFont { font: FontSourceTemplate::Handle(feathrise_editor_core::editor_font_template(FONT_PATH)),
            font_size: px(if field == SidebarField::Name { ui_metrics::FONT_CONTROL + 2.0 } else { ui_metrics::FONT_CONTROL }) }
        TextLayout { linebreak: LineBreak::AnyCharacter }
        TextColor(colors::TEXT_VALUE)
        Node { width: percent(100), min_width: px(0), flex_shrink: 0.0, overflow: Overflow::clip_y() }
    }, feedback)
}

fn copy_button() -> impl Scene {
    bsn! {
        InteractionButton AssetSidebarCopyPath::default()
        Node { height: px(26), flex_shrink: 0.0, padding: UiRect::horizontal(px(6)),
            align_items: AlignItems::Center, justify_content: JustifyContent::Center,
            border: px(1), border_radius: BorderRadius::all(px(3)) }
        BackgroundColor(colors::BUTTON_DEV_SMALL_NORMAL) BorderColor::all(colors::COPPER_BORDER_WEAK)
        Children [
            Text("复制路径") @feathrise_editor_ui::localization::label_scene("复制路径") ~{FocusPolicy::Pass} TextLayout::no_wrap()
            TextFont { font: FontSourceTemplate::Handle(feathrise_editor_core::editor_font_template(FONT_PATH)), font_size: px(ui_metrics::FONT_CONTROL) }
            TextColor(colors::TEXT_PRIMARY)
        ]
    }
}

fn inspector_toggle(toggle: GlbInspectorToggle) -> impl Scene {
    let more = toggle == GlbInspectorToggle::More;
    let label = match toggle {
        GlbInspectorToggle::More => "⋯",
        GlbInspectorToggle::FileInfo => "文件信息",
        GlbInspectorToggle::ObjectInfo => "来源信息",
        GlbInspectorToggle::CollisionLod => "碰撞与 LOD",
    };
    let node = if more {
        Node { position_type: PositionType::Absolute, right: px(0), top: px(0), width: px(28),
            height: px(24), justify_content: JustifyContent::Center, ..default() }
    } else {
        Node { width: percent(100), min_width: px(0), min_height: px(24), flex_wrap: FlexWrap::Wrap,
            column_gap: px(4), padding: UiRect::vertical(px(3)),
            margin: UiRect::top(px(3)), border: UiRect::top(px(1)), ..default() }
    };
    let arrow = (!more).then(|| bsn! {
        ~{GlbInspectorArrow(toggle)} ImageNode::default() Pickable::IGNORE
        Node { width: px(TREE_DISCLOSURE_ICON_SIZE), height: px(TREE_DISCLOSURE_ICON_SIZE), flex_shrink: 0.0 }
    });
    let overrides = (toggle == GlbInspectorToggle::CollisionLod).then(|| bsn! {
        ~{GlbInspectorGroup::Overrides} Text("节点已覆盖") @feathrise_editor_ui::localization::label_scene("节点已覆盖")
        TextFont { font: FontSourceTemplate::Handle(feathrise_editor_core::editor_font_template(FONT_PATH)), font_size: px(ui_metrics::FONT_HINT) }
        TextLayout { linebreak: LineBreak::NoWrap }
        TextColor(colors::TEXT_ACCENT) Node { display: Display::None, flex_shrink: 0.0 } Pickable::IGNORE
    });
    bsn! {
        InteractionButton ~{toggle}
        ~{Node { display: Display::None, align_items: AlignItems::Center, ..node }}
        ~{feathrise_editor_ui::ButtonColors::new(colors::BUTTON_DEV_SMALL_NORMAL, colors::SELECT_BG_HOVER, colors::SELECT_BG_PRESSED)}
        BackgroundColor(colors::BUTTON_DEV_SMALL_NORMAL)
        BorderColor::all(colors::COPPER_BORDER_WEAK)
        Children [
            @arrow--
            Text(label) @feathrise_editor_ui::localization::label_scene(label) ~{FocusPolicy::Pass}
            TextFont { font: FontSourceTemplate::Handle(feathrise_editor_core::editor_font_template(FONT_PATH)),
                font_size: px(if more { ui_metrics::FONT_CONTROL + 2. } else { ui_metrics::FONT_CONTROL }) }
            TextColor(colors::TEXT_PRIMARY)--
            @overrides
        ]
    }
}

/// 沿用文件信息与来源信息的折叠控件，开合只影响布局，原属性输入和草稿身份不变。
pub(in crate::ui) fn source_collision_lod(controls: impl Scene) -> impl Scene {
    bsn! { Node { width: percent(100), min_width: px(0), flex_direction: FlexDirection::Column, flex_shrink: 0.0 }
        Children [
            @inspector_toggle(GlbInspectorToggle::CollisionLod)--
            ~{GlbInspectorGroup::CollisionLod} @controls
        ]
    }
}

fn inspector_menu() -> impl Scene {
    use feathrise_editor_animation_model::assembly::AnimationCreateClipMenu;
    bsn! {
        // 和工作台其他弹出列表使用同一层级，让菜单覆盖标题分支之外的文件信息行。
        ~{GlbInspectorGroup::More} GlobalZIndex(422)
        Node { display: Display::None, position_type: PositionType::Absolute, right: px(0), top: px(27),
            width: px(124), flex_direction: FlexDirection::Column, row_gap: px(2), padding: UiRect::all(px(3)),
            border: px(1), border_radius: BorderRadius::all(px(3)) }
        BackgroundColor(colors::PANEL_BG_STRONG) BorderColor::all(colors::COPPER_BORDER_WEAK)
        Children [
            AnimationCreateClipMenu Node { width: percent(100), flex_direction: FlexDirection::Column }--
            @super::super::scene::reference_copy_button("复制场景引用", AssetPreviewAction::CopyPrimaryReference, true)--
            @super::super::workspace::launch_button("返回侧栏", AssetPreviewWorkspaceAction::RestoreSidebar)
        ]
    }
}

pub(super) fn property_row(label: &'static str, value: &str, local: Option<LocalField>) -> impl Scene + use<> {
    // 文本按分栏后的宽度换行。滚动范围只采用排版后的行高，避免最窄宽度测量撑出空白。
    bsn! { Node { width: percent(100), min_width: px(0), flex_shrink: 0.0,
            align_items: AlignItems::Start, column_gap: px(8), padding: UiRect::vertical(px(3)) }
        Children [
            Text(label) @feathrise_editor_ui::localization::label_scene(label) Pickable::IGNORE
            TextFont { font: FontSourceTemplate::Handle(feathrise_editor_core::editor_font_template(FONT_PATH)), font_size: px(ui_metrics::FONT_HINT) }
            TextColor(colors::TEXT_MUTED) Node { width: percent(30), min_width: px(0), overflow: Overflow::clip_y() }--
            ~{ItemValue(local)} Text(value) Pickable::IGNORE TextLayout { linebreak: LineBreak::AnyCharacter }
            TextFont { font: FontSourceTemplate::Handle(feathrise_editor_core::editor_font_template(FONT_PATH)), font_size: px(ui_metrics::FONT_CONTROL) }
            TextColor(colors::TEXT_VALUE) Node { flex_grow: 1.0, flex_basis: px(0), min_width: px(0), overflow: Overflow::clip_y() }
        ]
    }
}

pub(super) fn open_clip(revision: u64) -> impl Scene + use<> {
    bsn! {
        InteractionButton ~{feathrise_editor_animation_model::request::OpenTreeClip(revision)}
        Node { min_height: px(26), align_self: AlignSelf::Start, align_items: AlignItems::Center,
            padding: UiRect::horizontal(px(6)), border: px(1), border_radius: BorderRadius::all(px(3)) }
        BackgroundColor(colors::SLOT_BG) BorderColor::all(colors::COPPER_BORDER_WEAK)
        Children [Text("打开时间轴") @feathrise_editor_ui::localization::label_scene("打开时间轴") Pickable::IGNORE
            TextFont { font: FontSourceTemplate::Handle(feathrise_editor_core::editor_font_template(FONT_PATH)),
                font_size: px(ui_metrics::FONT_CONTROL) } TextColor(colors::TEXT_PRIMARY)]
    }
}

/// 左侧只浏览目录；右侧属性独立显示所选文件，切换工具不会让列表消失。
pub(crate) fn assets_page(scenes: &feathrise_editor_documents_model::DocumentScenes) -> impl Scene + use<> {
    bsn! {
        SceneEditorSidebarPage(EditorSidebarTab::Navigator(EditorNavigatorTab::Assets))
        Node { display: Display::None, width: percent(100), min_width: px(0), min_height: px(0),
            flex_grow: 1.0, flex_direction: FlexDirection::Column, row_gap: px(4), overflow: Overflow::clip() }
        Children [
            @crate::ui::project_browser::filter_toolbar()--
            @file_tools()--
            @directory_toolbar()--
            @super::super::asset_search_panel(scenes)-- // 两种目录保留同一套搜索表单和访问记录面板。
            @crate::ui::asset_shortcuts::panel()--
            @assets_view()--
            @crate::ui::project_browser::files_panel()
        ]
    }
}

fn file_tools() -> impl Scene {
    const ICON_WIDTH: f32 = 22.0;
    const HELP: &str = concat!(
        "内容搜索按文字查找文件内容，可按文件类型筛选。按 Ctrl+Shift+F 打开，按 Enter 搜索。\n",
        "缺失检查核对场景和配置引用的资产路径。再次点击可收起结果。\n",
        "收藏显示已收藏的文件和目录。右键文件或目录可以加入收藏。\n",
        "最近访问列出近期访问的文件和目录，点击条目可定位。\n",
        "刷新会重新读取当前目录。\n",
        "缩略图按钮在资产目录中切换列表和缩略卡片。\n",
        "点击文件行或卡片主体查看属性。点击动画文件上的箭头展开片段。",
    );
    bsn! {
        // 窄栏也为六个操作及帮助预留完整命中区，路径使用下一行的整栏宽度。
        Node { width: percent(100), min_width: px(0), height: px(24), column_gap: px(2),
            flex_shrink: 0.0, padding: UiRect::right(px(20)), align_items: AlignItems::Center }
        Children [
            @toolbar_button("icons/editor/tool_search.png", ICON_WIDTH)
                ~{SearchAction::Toggle} ~{EditorTooltipTarget(TooltipAction::AssetSearch)}--
            @toolbar_button("icons/editor/tool_missing_assets.png", ICON_WIDTH)
                ~{SearchAction::MissingAssets} ~{EditorTooltipTarget(TooltipAction::AssetMissingCheck)}--
            @crate::ui::asset_shortcuts::toolbar_buttons()--
            @refresh_button(ICON_WIDTH)--
            @toolbar_button("icons/editor/tree_image.png", ICON_WIDTH)
                ViewModeButton ~{EditorTooltipTarget(TooltipAction::AssetThumbnails)}--
            @crate::ui::context_help::help_button("工程工具", HELP)
        ]
    }
}

/// 登记资产目录继续借用原行池与功能；离开目录只隐藏，不销毁任何选择或草稿。
fn assets_view() -> impl Scene {
    bsn! {
        ProjectBrowserContent(ProjectBrowserView::Assets)
        SceneEditorLeftPanelScroll RelativeCursorPosition::default() ScrollPosition::default() feathrise_editor_ui::EditorScrollArea
        Node { display: Display::None, width: percent(100), min_width: px(0), flex_grow: 1.0,
            min_height: px(0), flex_direction: FlexDirection::Column, row_gap: px(4),
            padding: UiRect::top(px(3)), overflow: Overflow::scroll_y() }
        Children [
                SceneEditorAssetListTitle Text("工程 · 等待目录") @feathrise_editor_ui::localization::label_scene("工程 · 等待目录") ~{FocusPolicy::Pass}
                TextFont { font: FontSourceTemplate::Handle(feathrise_editor_core::editor_font_template(FONT_PATH)), font_size: px(ui_metrics::FONT_HINT) }
                TextLayout { linebreak: LineBreak::AnyCharacter } TextColor(colors::TEXT_MUTED)
                Node { width: percent(100), min_width: px(0), flex_shrink: 0.0 }
            --
            @field(SidebarField::DirectoryFeedback, "等待目录同步")--

                SceneEditorAssetList
                Node { display: Display::None, width: percent(100), min_width: px(0), height: px(0),
                    flex_direction: FlexDirection::Column, row_gap: px(2),
                    flex_shrink: 0.0, overflow: Overflow::clip() }

        ]
    }
}

/// 文件及所选内部对象共用此区。场景里需要显示实例变换时，整个实体移入场景检查器。
fn item_summary() -> impl Scene {
    let fields = bsn! {
        ~{GlbInspectorGroup::ObjectInfo}
        Node { width: percent(100), min_width: px(0), flex_direction: FlexDirection::Column, row_gap: px(4), flex_shrink: 0.0 }
        Children [
            Node { width: percent(100), min_width: px(0), flex_direction: FlexDirection::Column }
            Children [
                crate::ui::scene_motion::ClipNameHeading
                Node { width: percent(100), min_width: px(0), flex_direction: FlexDirection::Column }
                Children [@field(SidebarField::Name, "尚未选择文件")]--
                @crate::ui::scene_motion::clip_name_row()--
                @inspector_toggle(GlbInspectorToggle::More)-- @inspector_menu()
            ]--
            Node { width: percent(100), min_width: px(0), align_items: AlignItems::Center, column_gap: px(4) }
            Children [
                Node { flex_grow: 1.0, flex_basis: px(0), min_width: px(0) }
                Children [@field(SidebarField::Kind, "")]--
                @sidebar_help_in_flow(EditorSidebarHelp::Assets)
            ]--
            @field(SidebarField::Section, "")--
            AssetItemFields Node { width: percent(100), min_width: px(0), flex_shrink: 0.0,
                flex_direction: FlexDirection::Column }--
            AssetFileInfoHome Node { width: percent(100), min_width: px(0), flex_direction: FlexDirection::Column }
            Children [
                AssetFileInfoContent Node { width: percent(100), min_width: px(0), flex_direction: FlexDirection::Column, row_gap: px(4) }
                Children [
                    AssetSidebarPathRow
                    Node { display: Display::None, width: percent(100), min_width: px(0), flex_shrink: 0.0,
                        align_items: AlignItems::Center, column_gap: px(6) }
                    Children [
                        ~{AssetSidebarText(SidebarField::Path)} Text("") ~{FocusPolicy::Pass}
                        TextFont { font: FontSourceTemplate::Handle(feathrise_editor_core::editor_font_template(FONT_PATH)),
                            font_size: px(ui_metrics::FONT_CONTROL) }
                        TextLayout { linebreak: LineBreak::AnyCharacter } TextColor(colors::TEXT_VALUE)
                        Node { flex_grow: 1.0, flex_basis: px(0), min_width: px(0), overflow: Overflow::clip_y() }--
                        @copy_button()
                    ]--
                    @super::details::panel()
                ]
            ]--
            @field(SidebarField::CopyFeedback, "")
        ]
    };
    bsn! {
        AssetItemSummary Node { width: percent(100), min_width: px(0), flex_shrink: 0.0,
            flex_direction: FlexDirection::Column, row_gap: px(4) }
        Children [@inspector_toggle(GlbInspectorToggle::ObjectInfo)-- @fields]
    }
}

/// 文件独有的详情与命令追加到公共检查器，不能另建对象属性栏或滚动区。
pub(crate) fn asset_properties_page(
    scenes: &feathrise_editor_documents_model::DocumentScenes,
    weight_scenes: &feathrise_editor_weights_model::WeightPanelScenes,
    rig_scenes: &feathrise_editor_scene_model::rigging::RigScenes,
    animation_scenes: &feathrise_editor_animation_model::assembly::AnimationScenes,
    audio_scenes: &feathrise_editor_scene_model::audio::AudioScenes,
) -> impl Scene + use<> {
    use feathrise_editor_weights_model::components::Action;
    let rig_entry = (rig_scenes.launch)();
    let manual_entry = (rig_scenes.manual_entry)();
    let motion_host = (rig_scenes.motion_properties_host)();
    let weight_entry = (weight_scenes.entry)(Action::Open);
    let pose_weight_entry = (weight_scenes.entry)(Action::OpenFromPose);
    let bind_model = (animation_scenes.binding_properties_host)();
    let animation_properties = (animation_scenes.properties_host)();
    bsn! {
        SceneEditorSidebarPage(EditorSidebarTab::Right(EditorRightSidebarTab::Assets))
        Node { display: Display::None, width: percent(100), min_width: px(0), flex_shrink: 0.0,
            flex_direction: FlexDirection::Column, row_gap: px(4) }
        Children [
            AssetSummaryHome Node { width: percent(100), min_width: px(0), flex_shrink: 0.0, flex_direction: FlexDirection::Column }
            Children [@item_summary()]--
            @pose_weight_entry--
            @super::super::morph_author::panel()--
            AssetFileProperties Node { width: percent(100), min_width: px(0), flex_shrink: 0.0,
                flex_direction: FlexDirection::Column, row_gap: px(4) }
            Children [
                @bind_model--
                @super::super::asset_preview_panel(scenes, animation_scenes, audio_scenes)--
                @super::super::asset_preview_sidebar_launch(scenes)--
                @rig_entry--
                @manual_entry--
                Node { width: percent(100), min_width: px(0), flex_wrap: FlexWrap::Wrap, column_gap: px(4), row_gap: px(4) }
                Children [@motion_host-- @weight_entry]--
                @inspector_toggle(GlbInspectorToggle::FileInfo)--
                ~{GlbInspectorGroup::FileInfo}
                Node { display: Display::None, width: percent(100), min_width: px(0), flex_direction: FlexDirection::Column }
            ]--
            @super::super::scene::subasset_properties()--
            @animation_properties--
            @sidebar_help_body(EditorSidebarHelp::Assets,
                "单击文件只选择并预览，双击打开中央文件标签；右键可复制文件或目录路径。模型默认Scene0，可选择静态MeshN/PrimitiveN并复制精确网格和原材质引用；蒙皮网格仅支持完整场景。选择不放置实例、不改预设或场景。Cube KTX2请到环境页查看，同目录需有_diffuse与_specular派生图。")
        ]
    }
}
