//! 右侧唯一属性正文和动态工具页。场景与独立文件只提供不同的选择和专属操作。

use crate::ui::theme as colors;
use bevy::prelude::*; // BSN Scene、UI布局、滚动位置与显示切换。
use bevy::ui::RelativeCursorPosition; // 每页独立判断滚轮悬停。 // 右栏复用水墨铜木配色。

use crate::components::*; // 资产行池、环境摘要和滚动marker。
use crate::constants::EDITOR_INSPECTOR_WIDTH;
use feathrise_editor_weights_model::WeightPanelScenes;
use crate::types::EditorPane; // 布局标记不改变既有作者动作协议。

use super::super::asset_preview::asset_properties_page; // 目录位于左侧；所选文件与唯一预览留在右侧属性。
use super::{
    EditorRightSidebarTab, EditorSidebarTab, SceneEditorSidebarPage,
    sidebar_tab_button,
}; // 右页身份、帮助折叠和上下文marker。

pub(crate) fn inspector_scroll() -> impl Scene {
    bsn! {
        crate::ui::scene_inspector::InspectorBody
        SceneEditorRightPanelScroll RelativeCursorPosition::default() ScrollPosition::default() feathrise_editor_ui::EditorScrollArea
        Node { width: percent(100), min_width: px(0), min_height: px(0), flex_grow: 1.0, flex_basis: px(0),
            flex_direction: FlexDirection::Column, row_gap: px(3), overflow: Overflow::scroll_y() }
    }
}

/// 同一标题、滚动区和对象编辑区只挂载一次。文件详情、材质槽、动作和权重工具在其后按需出现。
pub(crate) fn scene_page(file_details: impl Scene, material_slots: impl Scene) -> impl Scene {
    bsn! {
        SceneEditorSidebarPage(EditorSidebarTab::Right(EditorRightSidebarTab::Scene))
        Node {
            display: Display::Flex, // 首次打开显示场景页。
            width: percent(100),
            flex_grow: 1.0,
            min_width: px(0),
            min_height: px(0),
            flex_direction: FlexDirection::Column,
            row_gap: px(3),
            padding: UiRect::top(px(3)),
            overflow: Overflow::clip(),
        }
        Children [

                SceneEditorSceneContext
                Node { width: percent(100), min_width: px(0), min_height: px(0), flex_grow: 1.0, flex_basis: px(0), flex_direction: FlexDirection::Column }
                Children [
                    @inspector_scroll() Children [
                    @crate::ui::scene_inspector::scene_inspector_overview()--
                    ~{crate::ui::scene_inspector::InspectorSection::SceneOnly} ~{crate::ui::placement_transform::property_column()}
                    Children [
                    @crate::ui::terrain_objects::properties_panel()--
                    crate::game_authoring::DomainInspectorHost Node { width:percent(100),min_width:px(0),flex_direction:FlexDirection::Column }--
                    @crate::ui::water_scene::water_properties_panel()--
                    @crate::ui::vegetation_scene::vegetation_properties_panel()--
                    @crate::ui::subscenes::properties_panel()--
                    @crate::ui::scene_objects::properties_panel()
                    ]--
                    @crate::ui::scene_inspector::scene_inspector_properties(material_slots)--
                    @crate::ui::scene_inspector::scene_inspector_feedback()--
                    @file_details
                        ]
                ]
            --
            crate::game_authoring::DomainPreviewHost Node { width:percent(100),min_width:px(0),flex_direction:FlexDirection::Column }
        ]
    }
}

/// 属性与动态工具页签独立；点击文件或对象明确切换属性来源，工具表单保留滚动与缓冲。
pub(crate) fn right_sidebar(
    scenes: &feathrise_editor_documents_model::DocumentScenes,
    weight_scenes: &WeightPanelScenes,
    rig_scenes: &feathrise_editor_scene_model::rigging::RigScenes,
    animation_scenes: &feathrise_editor_animation_model::assembly::AnimationScenes,
    audio_scenes: &feathrise_editor_scene_model::audio::AudioScenes,
) -> impl Scene + use<> {
    let rig_page = (rig_scenes.sidebar_page)();
    bsn! {
        SceneEditorPane(EditorPane::Inspector)
        Node {
            width: px(EDITOR_INSPECTOR_WIDTH), // 预览和属性共享可调宽度，不创建第二个视图。
            height: percent(100),
            flex_shrink: 0.0, // 右栏不因视口宽度竞争而缩窄或换行。
            flex_direction: FlexDirection::Column,
            padding: UiRect::all(px(6)),
            border: UiRect::left(px(1)),
        }
        BackgroundColor(colors::PANEL_BG)
        BorderColor::all(colors::COPPER_BORDER_WEAK)
        Children [

                Node {
                    width: percent(100), // 一级导航分区占满右栏正文宽度。
                    flex_shrink: 0.0, // 三个工作页签固定在滚动正文之外。
                    flex_direction: FlexDirection::Column,
                    row_gap: px(2),
                    padding: UiRect::all(px(2)), // 页签直接表达右栏职责，减少重复标题和留白。
                    margin: UiRect::bottom(px(3)), // 导航与右栏活动页正文分隔。
                    border: UiRect::bottom(px(1)), // 用细分隔线与页面分层，避免导航套多重铜框。
                }
                BackgroundColor(colors::PANEL_BG_STRONG) // 一级页签与页内资产工具形成墨色差异。
                BorderColor::all(colors::COPPER_BORDER_WEAK)
                Children [

                        Node {
                            width: percent(100), // 属性、资产和当前工具严格等宽占满右栏。
                            height: px(24), // 与左侧导航、顶部模块统一紧凑高度。
                            flex_shrink: 0.0, // 正文增长时不压扁固定页签行。
                            column_gap: px(2), // 页签之间使用统一细缝。
                        }
                        Children [
                            @sidebar_tab_button("属性", EditorSidebarTab::Right(EditorRightSidebarTab::Scene))--
                            @sidebar_tab_button("网格", EditorSidebarTab::Right(EditorRightSidebarTab::Tools))
                        ]

                ]
            --
            crate::viewport::content_selection::LayerCandidateSlot
                Node { display: Display::None, width: percent(100), min_width: px(0), flex_shrink: 0.0, flex_direction: FlexDirection::Column }--
            @scene_page(asset_properties_page(scenes, weight_scenes, rig_scenes, animation_scenes, audio_scenes), (animation_scenes.material_slots)())--
            @super::left::tools_page()--
            SceneEditorSidebarPage(EditorSidebarTab::Right(EditorRightSidebarTab::Surface))
            SceneEditorRightPanelScroll RelativeCursorPosition::default() ScrollPosition::default()
            feathrise_editor_ui::EditorScrollArea
            Node {
                display: Display::None, width: percent(100), min_width: px(0), min_height: px(0),
                flex_grow: 1.0, flex_basis: px(0), flex_direction: FlexDirection::Column,
                overflow: Overflow::scroll_y(),
            }--
            @rig_page--
            @super::super::asset_preview::weights::panel::sidebar_page(weight_scenes)--
            @crate::ui::asset_preview::documents::cinematic::properties_page()--
            @crate::ui::scene_sidebar::scene_properties_page()--
            @super::scene_config::properties()--
            @super::super::environment::environment_page() // 三种环境作用域在唯一滚动页内独立显示。
        ]
    }
}
