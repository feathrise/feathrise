//! 中央多标签工作区的字段路径、按钮动作与 ECS 标记。

use bevy::prelude::*;
pub(crate) use feathrise_editor_core::{PresetWorkspaceDynamicRoot, PresetWorkspaceTab}; // 共享标签身份由编辑器契约库唯一拥有。

pub(crate) use feathrise_editor_surface_model::vegetation::preset::{
    BladeAppearanceGroup, BladeBoundsField, BladeLodField, BladeLodPreview, BladeMotionField,
    BladeViewGroup, CollisionField, MeshLodField, MeshPartField, PresetChange, PresetEditorSection, PresetField,
};

/// 预设管理和中央工作区的结构化按钮动作。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum PresetEditorAction {
    SelectBladePreview(BladeLodPreview),
    MeshWire(bool),
    ToggleMeshSolo,
    ToggleMeshGroup(MeshGroup),
    /// 选择左栏连续目录中的真实预设；绝对索引只用于当前已采用目录快照。
    SelectCatalogPreset(usize),
    CreateBlade,
    CreateMesh,
    EditSelected,
    DuplicateSelected,
    ViewUsages,
    BatchChangeUsages,
    DeleteSelected,
    ActivateSceneTab,
    ActivatePresetTab(u64),
    ClosePresetTab(u64),
    SelectSection(PresetEditorSection),
    SelectLod(usize),
    SelectPart(usize),
    Focus(PresetField),
    ResetSeed,
    AssetReference(AssetReferenceAction), // 路径行的定位、赋值与带票据子资产选择由专用输入系统处理。
    ApplySelectedAsset,
    AppendMeshLod,
    Change(PresetChange),
}

/// 顶栏保存请求冻结当前植被标签，接收时再次核对身份。
#[derive(Message)]
pub(in crate::ui) struct SaveVegetationPreset(pub u64);

/// 单字段资产控件动作；每个子资产按钮携带不可复用的请求票据。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum AssetReferenceAction {
    Locate(PresetField),                  // 只在右侧定位，不提交输入、不改草稿。
    UseSelected(PresetField),             // 明确把右侧资产赋给这一行。
    Choose { ticket: u64, index: usize }, // 选择已完成枚举中的真实子资产。
    Previous { ticket: u64 },             // 子资产列表固定可见行，更多项目仍可访问。
    Next { ticket: u64 },                 // 不对GLB网格或材质总数设置产品上限。
    Cancel { ticket: u64 },               // 放弃当前请求，原字段完整保留。
}

/// 详细页所属草稿身份；路径按钮从自己的祖先读取，不猜当前全局焦点。
#[derive(Component, Clone, Copy, Debug)]
pub(crate) struct PresetReferenceOwner(pub(crate) u64);

impl Default for PresetEditorAction {
    fn default() -> Self {
        Self::ActivateSceneTab // 模板默认值不会触发破坏性动作。
    }
}

/// 所有预设工作区按钮携带的局部动作。
#[derive(Component, Clone, Copy, Debug, Default)]
pub(crate) struct PresetEditorButton(pub(crate) PresetEditorAction);

/// 左栏当前选择、稳定 ID、后端和 Asset 摘要文本。
#[derive(Component, Clone, Copy, Debug, Default)]
pub(crate) struct PresetEditorSummaryText;

/// 左栏校验、加载、引用保护与保存结果文本。
#[derive(Component, Clone, Copy, Debug, Default)]
pub(crate) struct PresetEditorStatusText;

/// 一个动态详细字段的文字。
#[derive(Component, Clone, Copy, Debug, Default)]
pub(crate) struct PresetEditorFieldText(pub(crate) PresetField);

/// 一个动态详细字段的聚焦边框节点。
#[derive(Component, Clone, Copy, Debug, Default)]
pub(crate) struct PresetEditorFieldButton(pub(crate) PresetField);

/// 公共数值框的提交按字段路径写回当前正文所属草稿。
#[derive(Component, Clone, Copy, Debug)]
pub(crate) struct PresetNumericField(pub(crate) PresetField);

pub(crate) use feathrise_editor_core::PresetNotesScroll;

/// 中央永久标签条中动态内容的挂载点。
#[derive(Component, Clone, Copy, Debug, Default)]
pub struct PresetWorkspaceTabHost;

/// 场景、文件与预设共用的顶部固定标签行，不随活动正文显隐。
#[derive(Component, Clone, Copy, Debug, Default)]
pub(crate) struct PresetWorkspaceTabBar;

/// 永久场景视口页；仅活动标签为场景时参与布局。
#[derive(Component, Clone, Copy, Debug, Default)]
pub(crate) struct PresetWorkspaceScenePage;

/// 预设详细编辑页；仅活动标签为预设时参与布局。
#[derive(Component, Clone, Copy, Debug, Default)]
pub(crate) struct PresetWorkspaceEditorPage;

/// 活动预设详细正文的动态挂载点。
#[derive(Component, Clone, Copy, Debug, Default)]
pub struct PresetWorkspaceEditorHost;

/// 作者展开的检查组只随当前草稿标签保存。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum MeshGroup { Transform, Geometry, Wind, Identity, Notes }
