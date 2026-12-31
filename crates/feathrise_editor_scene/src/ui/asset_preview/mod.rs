//! F12 资产内容适配：二维纹理、GLB/GLTF 与公共场景视口对接。
//!
//! 【功能设计】资产选择只建立预览，不创建场景摆放或预设引用；文本文档只有显式保存才写盘。图片直接交给UI；
//! Scene0在独立渲染层中加载，并按固定后代预算计算完整包围盒后自动取景；
//! GLB/GLTF 的子项来自左侧公共文件树，右侧呈现当前项。单图元沿用原材质并按顶点预算兜底取景。
//! 图片导航保留独立二维适配；模型的相机和输入由公共视口实例管理。

use feathrise_editor_scene_model::preview::PreviewStage as Stage;
use bevy::clipboard::Clipboard; // 子资产完整引用复制复用项目唯一系统剪贴板。
use super::vegetation_preset_editor::VegetationPresetEditorState;
use bevy::prelude::*; // App、PostUpdate与系统排序。

use crate::SceneEditorSystemSet; // 加载、表现继续服从编辑器既有阶段。

mod mounting; // 应用可提交已有宿主，唯一画布仍由普通预览负责迁移与回收。
mod embedded;
pub(in crate::ui) mod mesh_assembly;
pub(crate) use embedded::{EmbeddedPreviewView, EmbeddedModelCaption, EmbeddedPreviewIdle, EmbeddedPreviewHost, primitive_preview_reference};
pub(crate) use mounting::AssetPreviewMounts;
#[cfg(feature = "validation")]
pub(crate) mod rigging_validation;
#[cfg(feature = "validation")]
pub(crate) mod project_browser_validation;
mod audio; // 侧栏与中央标签为同一个试听插件提供输入和播放权限。
pub(crate) mod animation; // 动画GLB关键帧时间轴、骨架预览和独立草稿保存。
pub(crate) mod rigging; // 静态人形 GLB 的本地绑骨、关节点和独立动作选择。
pub(crate) mod weights; // 已蒙皮 GLB 的独立权重草稿与预览。
pub(crate) mod components; // 图片/模型中央标签与原位挂载入口。
mod focus; // 浏览文件与预设展示显式切换，同一相机不会被活动草稿持续占用。
mod interaction; // 对选中场景或图元执行预览并复制完整引用。
mod loading; // 图片与Scene0选择、异步状态和离屏视图生命周期。
pub(crate) mod compatible_texture; // UI与缩略图PBR共用的二维采样契约和后台数值可视化。
mod messages;
pub(in crate::ui) mod opening; // 列表、缩略图和问题来源共用文件标签。
pub(crate) mod documents; // 文本、源码、配置与Markdown连续排版，共用整篇草稿和显式受检保存。
pub(crate) mod gltf_tree; // 中央 GLB 标签的左栏结构，数据只读并在后台解析。
pub(in crate::ui) mod humanoid;
pub(crate) mod structure_edits; // 独立 GLB 按现有文档历史提交结构编辑。
pub(crate) mod batch_rename_ui; // 原多选预检与确认共用同一个重命名表。
mod model {
    pub(super) use feathrise_editor_scene_model::preview::model::*;
    #[cfg(test)]
    pub(super) use feathrise_editor_asset_preview::testing::{advance_asset_preview_bounds, observe_asset_preview_world_ready, reveal_asset_preview};
}
pub(crate) mod draft_projection; // 草稿沿用同一隐藏 Scene0 与范围扫描，完整后原子换代。
pub(crate) mod surface_projection; // 独立文件与场景实例共用同一候选资产及图元换代。
pub(in crate::ui) mod tree_eyes;
#[cfg(feature = "validation")]
pub(crate) use tree_eyes::AssetTreeEyes;
mod model_selection; // 普通 GLB 的真实网格命中接入公共树定位。
pub(crate) mod morph_author; // 静态图元的点、边、面偏移进入同一个 GLB 草稿。
mod navigation; // 二维图片的鼠标手势与视图应用。
mod presentation; // 仅按预览状态变更原位更新固定UI节点。
pub(crate) mod resources; // 独立导航状态不触发资产重新加载或扫描。
mod scene; // 固定标题、画布、占位与状态文本。
pub(crate) mod sidebar; // 目录与所选资源留在侧栏，唯一预览面板仍可原位迁移。
#[cfg(feature = "validation")]
pub(crate) use sidebar::{validation_item_fields, validation_object_info_toggle};
mod subasset_presentation; // 同步选中场景或图元的预览操作与引用。
mod subassets {
    pub(super) use feathrise_editor_scene_model::preview::subassets::*;
    #[cfg(test)]
    pub(super) use feathrise_editor_asset_preview::testing::advance_model_catalog;
}
pub(crate) use crate::ui::mesh_projection::subassets::scene0;
pub(crate) mod types; // 预览状态、阶段和专用marker。
mod file_tabs;
mod workspace; // 图片/模型中央页只迁移唯一画布，切标签保留轻量观察状态。
mod tab_menu; // 文件标签右键批量关闭，草稿和作者预设仍由原会话维护。
#[cfg(test)]
mod workspace_gpu_tests; // 真实PNG与GLTF加载、中央RTT和原位返回的离屏验证。

pub(crate) use resources::AssetPreviewFocus; // 资产点击与作者预览动作共享唯一来源选择。
pub(crate) use resources::AssetPreviewNavigation; // 仅向统一鼠标门与外层滚动公开只读所有权判定。
pub(crate) use resources::AssetPreviewWorkspace;
pub(crate) use feathrise_editor_scene_model::audio::AudioReadout;
pub(crate) use animation::{AnimationEditorState, sync_blender_writes};
pub(crate) use types::{AssetPreviewFileKind, preview_file_kind};
pub(crate) use tab_menu::{AssetTabMenuState, AssetTabMenuInputSet};
pub(crate) use messages::{OpenAssetPreview, PickProjectAnimationClip};
#[cfg(feature = "validation")]
pub(crate) use gltf_tree::validation_rows as gltf_tree_validation;
pub(crate) use scene::asset_preview_panel; // 右侧资产页只依赖一个稳定Scene入口。
pub(crate) use sidebar::{asset_properties_page, assets_page};
pub(in crate::ui) use sidebar::source_collision_lod;
#[cfg(test)]
pub(crate) use sidebar::install_snapshot_presentation;
pub(crate) use types::AssetPreviewState; // 摆放工具只读取当前预览的Scene0或primitive稳定目标。
pub(crate) use model_selection::{DisplayedModel, ModelSelectionSource};
pub(crate) use documents::DocumentState; // 文字编辑独占本页快捷键，格式识别由资产目录统一维护。
pub(crate) use documents::OpenProjectDocument;
pub(crate) use documents::DocumentMinimapState; // 中央小场景与世界编辑共用鼠标及滚轮所有权。
pub(crate) use documents::{AssetSearchState, OpenAssetReferences, asset_search_panel};
pub(crate) use documents::AssetReplaceState; // 中央替换预览视区接管滚轮，不改变原保存入口。
pub(crate) use documents::DocumentBatchSaveState; // 保存结果的局部滚轮不能穿透资产栏。
pub(crate) use documents::center_host as document_center_host;
#[cfg(test)]
pub(crate) use documents::{install_snapshot_document_tabs, set_snapshot_document_tabs_active};
pub(crate) use workspace::{center_host as asset_preview_center_host, sidebar_launch as asset_preview_sidebar_launch};
pub(crate) use workspace::FileMediaReaders;

/// 目录交互验证当前行之后，预览才解析当前标签的动作目标。
#[derive(SystemSet, Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub(crate) struct ProjectAnimationPickSet;

/// 来源切换先完成，公共视口随后才能读取本帧正确的标签与模型身份。
#[derive(SystemSet, Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub(crate) struct AssetPreviewInputSet;

/// 独立工作台只装配原目录属性和复制路径，不在宿主创建第二个3D/音频运行时。
pub(crate) fn install_workbench_asset_sidebar(app: &mut App) {
    app.init_resource::<Clipboard>();
    sidebar::install(app);
}

/// 工程浏览器离屏夹具装配原文档系统；与工作台已安装的目录/侧栏系统保持单一实例。
#[cfg(test)]
pub(crate) fn install_project_browser_test_documents(app: &mut App) {
    app.init_resource::<AssetPreviewFocus>(); // 轻量工作台夹具也能从文件栏切换到中央引用页。
    documents::install(app);
}

/// 把预览生命周期安装到F12既有输入、任务与表现阶段。
pub(crate) fn install(app: &mut App) {
    #[cfg(test)]
    if !app.is_plugin_added::<feathrise_editor_asset_preview::AssetPreviewPlugin>() {
        app.add_plugins(feathrise_editor_asset_preview::AssetPreviewPlugin);
    }
    app.configure_sets(Update, (Stage::Input, Stage::ImageGesture)
        .in_set(AssetPreviewInputSet)
        .before(super::numeric_scrub_mouse_guard::update_scene_editor_numeric_scrub_mouse_guard));
    app.configure_sets(Update, crate::game_authoring::AssetPreviewLoading
        .after(crate::asset_catalog::poll_asset_scan).after(crate::game_authoring::AssetPreviewPrepare));
    compatible_texture::install(app);
    audio::install(app);
    animation::install(app);
    rigging::install(app);
    weights::install(app);
    documents::install(app);
    gltf_tree::install(app);
    mesh_assembly::install(app);
    structure_edits::install(app);
    batch_rename_ui::install(app);
    humanoid::install(app);
    surface_projection::install(app);
    draft_projection::install(app);
    morph_author::install(app);
    tab_menu::install(app);
    sidebar::install(app);
    sidebar::install_details(app);
    app.add_systems(Update, sidebar::open_tree_clip
        .before(feathrise_editor_animation_model::assembly::AnimationSystems::Input)
        .before(crate::ui::scene_context_menu::SceneMenuDispatch)
        .run_if(crate::scene_browser_general_input_available)
        .in_set(SceneEditorSystemSet::Input));
    app.init_resource::<types::AssetPreviewState>()
        .init_resource::<crate::game_authoring::ExternalAssetPreviewRequest>()
        .add_message::<OpenAssetPreview>()
        .init_resource::<AssetPreviewFocus>() // 默认展示当前工作区，文件点击可明确切换来源。
        .init_resource::<AssetPreviewNavigation>() // 固定一份当前资产的临时导航状态。
        .init_resource::<AssetPreviewWorkspace>()
        .init_resource::<Clipboard>() // 右键菜单未安装的测试/最小应用也具备同一剪贴板资源契约。
        .add_systems(Update, opening::open
            .after(crate::asset_catalog::handle_asset_row_clicks)
            .in_set(SceneEditorSystemSet::Input))
        .add_systems(
            Update, // 共享 UI 控件已完成本帧专业数值输入，随后才判定新的预览手势。
            (
                workspace::actions, // 先完成中央来源切换，再判定子资产和画布输入。
                interaction::handle_asset_preview_actions, // 属性动作只使用当前树项绑定的目标与引用。
                navigation::control_asset_preview,         // 仅处理二维图片手势；三维来源由公共视口处理。
            )
                .chain() // 同帧primitive选择不能被旧模型导航继续应用。
                .after(AssetTabMenuInputSet) // 文件菜单先消费关闭点击，预览不能抢同一次手势。
                .after(crate::scene_browser::handle_scene_browser_input) // 先让文件夹模态和场景拖动完成本帧判定。
                .in_set(Stage::Input),
        ) // 原始事件每帧消费，不使用run_if积压输入。
        .add_systems(Update, (
            workspace::sync_activity.in_set(Stage::Activity),
            (mesh_assembly::invalidate_sources.run_if(resource_exists::<VegetationPresetEditorState>),
                loading::sync_asset_preview_selection).chain().in_set(Stage::Source),
            (mesh_assembly::advance_preview.run_if(resource_exists::<VegetationPresetEditorState>),
                embedded::advance_embedded_target).chain().in_set(Stage::Embedded),
        ))
        .add_systems(
            Update,
            (
                presentation::sync_asset_preview_presentation, // 保留原有加载与失败表现。
                presentation::sync_asset_preview_controls,     // 独立回显缩放倍率、按钮与手势说明。
                subasset_presentation::sync_asset_preview_subassets, // 原位更新所选目标的引用及适用操作。
                mounting::mount_asset_preview_panel.after(crate::ui::vegetation_preset_editor::PresetWorkspaceRebuildSet),
                workspace::sync_presentation, // 固定入口和多个文件标签同步，不创建第二套预览。
            )
                .chain()
                .in_set(SceneEditorSystemSet::Presentation), // 文案与视图使用同一帧最终导航状态。
        )
        .add_systems(Last, mesh_assembly::retire_parts);
}
