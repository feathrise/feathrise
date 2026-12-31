//! 植被预设多标签工作区的会话与异步任务状态。
//!
//! 【功能设计】场景视口是永久标签；每个新建或编辑预设拥有独立强类型草稿。
//! 中央工作区只实例化活动标签、当前 LOD 与当前部件的字段，预设和 LOD 总量不设 UI 硬上限。

use feathrise_editor_core::PresetWorkspaceState;
mod asset_reference; // 单字段资产赋值的冻结目标、子资产游标与请求状态。
mod ui;

pub(super) use asset_reference::*; // 仅供植被预设域使用，不暴露到运行时目录协议。

pub(crate) use ui::*;

use std::collections::{HashSet, VecDeque}; // GLTF 树按预算遍历，访问集阻止损坏层级形成循环。
pub(super) use feathrise_editor_surface_model::vegetation::preset::{InspectedAsset, PresetDraft, PresetDraftMode};
pub(crate) use feathrise_editor_surface_model::vegetation::preset::PresetEditorTabState;
use feathrise_editor_surface_model::vegetation::preset::KnownPresets;

use bevy::asset::AssetId; // 节点访问身份不依赖句柄内存地址。
use bevy::gltf::{Gltf, GltfMesh, GltfNode}; // 根资产与分帧节点、网格检查任务。
use bevy::prelude::*; // Component、Handle、Resource、Task 与 Transform。
use bevy::tasks::Task; // 全局目录写入始终占用唯一 IO 任务槽。
use feathrise_scene_content::{MeshPresetPart, VegetationPresetRegistry};

/// 一次 GLTF 检查完成后的目标；目标标签和 LOD 在请求时冻结。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum InspectionPurpose {
    CreateBlade,
    CreateMesh,
    ReplaceLod { tab_id: u64, lod: usize },
    AppendMesh { tab_id: u64 },
}

/// 根 GLTF 正在异步加载的强句柄与冻结用途。
#[derive(Clone, Debug)]
pub(super) struct PendingInspection {
    pub(super) handle: Handle<Gltf>,
    pub(super) source_path: String,
    pub(super) purpose: InspectionPurpose,
}

/// GLTF 检查的一个常数工作单元。
#[derive(Clone, Debug)]
pub(super) enum InspectionJob {
    Node {
        handle: Handle<GltfNode>,
        parent: Transform,
    },
    Primitive {
        mesh: Handle<GltfMesh>,
        transform: Transform,
        index: usize,
    },
}

/// 已加载 GLTF 的有界分帧检查状态。
pub(super) struct GltfInspectionWork {
    pub(super) source_path: String,
    pub(super) purpose: InspectionPurpose,
    pub(super) queue: VecDeque<InspectionJob>,
    pub(super) visited_nodes: HashSet<AssetId<GltfNode>>,
    pub(super) blade_mesh_paths: Vec<String>,
    pub(super) blade_error: Option<String>,
    pub(super) mesh_parts: Vec<MeshPresetPart>,
}

use feathrise_editor_core::preset_catalog::CatalogWriteResult;

/// 文件已原子替换、等待 AssetServer 采用完整新目录的状态。
#[derive(Debug)]
pub(super) struct CatalogAdoption {
    pub(super) baseline_revision: u64,
    pub(super) preset_id: String,
    pub(super) deleted: bool,
    pub(super) tab_id: Option<u64>,
    pub(super) message: String,
}

/// 植被预设文档会话。当前活动页只向中央工作区查询，切换到其他工具时保留已打开的草稿。
#[derive(Resource)]
pub struct VegetationPresetEditorState {
    pub(crate) tabs: Vec<PresetEditorTabState>,
    pub(super) next_tab_id: u64,
    pub(super) delete_confirmation_id: Option<String>,
    pub(super) active_field: Option<PresetField>,
    pub(super) input_buffer: String,
    pub(super) pending_inspection: Option<PendingInspection>,
    pub(super) inspection_work: Option<GltfInspectionWork>,
    pub(super) asset_reference: Option<AssetReferenceRequest>, // 同一时刻仅一个字段资产选择/验证，取消不改草稿。
    pub(super) next_reference_ticket: u64,                     // 旧选择按钮不能操作后续新请求。
    pub(super) delete_preflight: Option<crate::ui::preset_reference_check::CatalogDelete>,
    pub(super) write_task: Option<Task<Result<CatalogWriteResult, feathrise_editor_core::preset_catalog::CatalogFailure>>>,
    pub(crate) catalog_save: feathrise_editor_core::preset_catalog::CatalogSave,
    pub(super) adoption: Option<CatalogAdoption>,
    pub(super) save_feedback_target: Option<crate::types::EditorStatusTarget>,
    pub(super) save_feedback_error: Option<std::sync::Arc<str>>,
    pub(super) status: String,
}

impl Default for VegetationPresetEditorState {
    fn default() -> Self {
        Self {
            tabs: Vec::new(),
            next_tab_id: 1,
            delete_confirmation_id: None,
            active_field: None,
            input_buffer: String::new(),
            pending_inspection: None,
            inspection_work: None,
            asset_reference: None,    // 首次打开没有待赋值目标。
            next_reference_ticket: 1, // 零号保留为未初始化身份。
            delete_preflight: None,
            write_task: None,
            catalog_save: Default::default(),
            adoption: None,
            save_feedback_target: None,
            save_feedback_error: None,
            status: String::new(), // 初始教程归入分组帮助，底栏只接收实际发生的操作反馈。
        }
    }
}

impl VegetationPresetEditorState {
    #[cfg(test)]
    pub(super) fn single_draft_mut(&mut self) -> &mut PresetDraft {
        let [tab] = self.tabs.as_slice() else { panic!("测试夹具应只有一个标签") };
        self.draft_mut(tab.id).unwrap()
    }

    /// 单文档夹具用真实标签身份安装独立的中央工作区。
    #[cfg(test)]
    pub(super) fn single_tab_workspace(&self) -> PresetWorkspaceState {
        assert_eq!(self.tabs.len(), 1);
        PresetWorkspaceState { active_tab: PresetWorkspaceTab::Vegetation(self.tabs[0].id), ..Default::default() }
    }

    /// 已保存试玩只等待实际文件提交/采用，不因草稿脏位、只读模型检查或字段焦点阻止启动。
    pub(crate) fn saved_play_pending(&self) -> bool {
        self.delete_preflight.is_some() || self.write_task.is_some() || self.adoption.is_some()
    }

    /// 原生窗口退出只读全部标签；切到场景页不能遗漏停放的预设草稿。
    pub(crate) fn exit_blocker(&self) -> Option<&'static str> {
        if self.busy() { return Some("植被预设的检查、写入或热采用尚未完成"); }
        if self.active_field.is_some() { return Some("植被预设字段尚未完成，请先Enter提交或Esc取消"); }
        self.tabs.iter().any(|tab| tab.draft.needs_save())
            .then_some("存在未保存的植被预设，请先保存或使用原标签关闭确认丢弃")
    }

    /// 仅描述目录保存的原任务/采用阶段，模型检查和预设删除不冒充保存。
    pub(crate) fn save_feedback_task(&self) -> Option<String> {
        let target = self.save_feedback_target.as_ref()?;
        let phase = if self.write_task.is_some() {
            "后台处理中"
        } else if self.adoption.is_some() {
            "等待运行时目录采用"
        } else {
            return None;
        };
        Some(format!(
            "植被预设“{}” [{}] · {phase}",
            target.label, target.id
        ))
    }

    pub(super) fn record_save_warning(&self, active: PresetWorkspaceTab, editor: &mut crate::resources::SceneEditorState) {
        if let Some(draft) = self.active_draft(active) {
            let target = crate::types::EditorStatusTarget::new(
                &draft.descriptor.id,
                &draft.descriptor.label,
            );
            editor.record_operation_result(
                crate::types::EditorStatusOperation::VegetationPresetSave,
                &target,
                crate::types::EditorStatusKind::Warning,
            );
        }
    }

    pub(crate) fn save_feedback_failure(
        &self,
    ) -> Option<(&crate::types::EditorStatusTarget, &str)> {
        self.adoption.as_ref()?;
        Some((
            self.save_feedback_target.as_ref()?,
            self.save_feedback_error.as_deref()?,
        ))
    }

    pub(super) fn observe_save_adoption_error(
        &mut self,
        editor: &mut crate::resources::SceneEditorState,
        error: Option<&str>,
    ) {
        let Some(error) = error else {
            self.save_feedback_error = None;
            return;
        };
        if let Some(target) = self.save_feedback_target.as_ref()
            && self.save_feedback_error.as_deref() != Some(error)
        {
            self.save_feedback_error = Some(std::sync::Arc::from(error));
            editor.record_operation_feedback(
                crate::types::EditorStatusOperation::VegetationPresetSave,
                target,
                crate::types::EditorStatusKind::Error,
                std::sync::Arc::from(format!(
                    "文件已发布，但运行时目录采用失败：{error}；原采用门仍在等待"
                )),
            );
        }
    }

    /// 快捷键系统用此判断字符是否属于预设输入框。
    pub(crate) fn text_input_active(&self) -> bool {
        self.active_field.is_some()
    }

    /// 目录写入、热采用和 GLTF 检查期间拒绝覆盖另一个请求。
    pub(in crate::ui) fn busy(&self) -> bool {
        self.pending_inspection.is_some()
            || self.inspection_work.is_some()
            || self.asset_reference.is_some() // 选择期间冻结草稿结构，防止LOD和部件下标漂移。
            || self.saved_play_pending()
    }

    /// 关闭最后一份其他预设时沿用原返回规则，只查询仍打开的植被标签，不借用其草稿控制工作区。
    pub(in crate::ui) fn fallback(state: Option<&Self>) -> PresetWorkspaceTab {
        state.and_then(|state| state.tabs.last()).map_or(PresetWorkspaceTab::Scene, |tab| PresetWorkspaceTab::Vegetation(tab.id))
    }

    /// 中央文档还原前只检查打开标签，不读取或修改预设内容。
    pub(crate) fn has_tab(&self, id: u64) -> bool {
        self.tabs.iter().any(|tab| tab.id == id)
    }

    /// 返回活动预设草稿。
    pub(super) fn active_draft(&self, active: PresetWorkspaceTab) -> Option<&PresetDraft> {
        let PresetWorkspaceTab::Vegetation(id) = active else { return None; };
        self.tabs
            .iter()
            .find(|tab| tab.id == id)
            .map(|tab| &tab.draft)
    }

    pub(in crate::ui) fn active_preset_needs_save(&self, active: PresetWorkspaceTab) -> Option<bool> {
        self.active_draft(active).map(PresetDraft::needs_save)
    }

    /// 新建与复制同时避开已保存项和各标签预留的身份，连续打开的草稿可按任意顺序保存。
    pub(super) fn known_presets<'a>(&'a self, registry: &'a VegetationPresetRegistry) -> KnownPresets<'a> {
        KnownPresets { registry, tabs: &self.tabs }
    }

    /// 返回活动预设草稿的可变引用。
    pub(super) fn active_draft_mut(&mut self, active: PresetWorkspaceTab) -> Option<&mut PresetDraft> {
        let PresetWorkspaceTab::Vegetation(id) = active else { return None; };
        self.draft_mut(id)
    }

    /// 按标签 ID 返回草稿。
    pub(super) fn draft_mut(&mut self, tab_id: u64) -> Option<&mut PresetDraft> {
        let draft = &mut self.tabs
            .iter_mut()
            .find(|tab| tab.id == tab_id)?
            .draft;
        draft.invalidate_dirty();
        Some(draft)
    }

    /// 打开一个新草稿；编辑同一稳定预设时直接聚焦已有标签。
    pub(super) fn open_draft(&mut self, workspace: &mut PresetWorkspaceState, draft: PresetDraft) -> u64 {
        let tab = PresetEditorTabState {
            id: self.next_tab_id,
            draft,
            close_confirmation: false,
        };
        let (id, _) = feathrise_editor_core::workspace_tabs::open_preset(
            &mut self.tabs, &mut self.next_tab_id, tab,
        );
        workspace.activate(PresetWorkspaceTab::Vegetation(id));
        id
    }
}
