//! 植被作者图层编译任务与完成值资源。

use feathrise_editor_surface_model::vegetation::CompiledVegetation;

use bevy::prelude::*; // SceneId、Resource和Task。
use bevy::tasks::Task; // 同一场景最多一个在途完整编译任务。
use feathrise_scene_content::{SceneId, TerrainId}; // 同场景不同网格仍是不同作者画布。

/// 密度编译属于主地形画布或已载入的独立地形。
/// 来源捕获、停放和预览等待共用此口径，避免等待根槽永远不会产生的二维回执。
pub(crate) fn density_canvas_is_active(draft: &crate::authoring::EditorSceneDraft) -> bool {
    draft.manifest.terrains.is_none() || draft.terrain_documents.active.is_some()
}

/// 像素刷印不改变来源；结构或画布换代后，旧完整结果也不能借用新网格的预览槽。
#[derive(Clone, PartialEq, Eq)]
pub(crate) struct VegetationCompileSource {
    pub(crate) scene_id: SceneId,
    pub(crate) terrain: Option<TerrainId>,
    pub(crate) structure_revision: u64,
}
impl VegetationCompileSource {
    pub(crate) fn capture(session: &crate::authoring::EditorAuthoringSession) -> Option<Self> {
        let draft = session.draft.as_ref()?;
        if draft.vegetation.is_none() || draft.terrain_documents.loading
            || !density_canvas_is_active(draft) { return None; }
        Some(Self { scene_id: draft.scene_id.clone(),
            terrain: draft.terrain_documents.active.as_ref().map(|active| active.definition.id.clone()),
            structure_revision: session.vegetation_structure_revision })
    }
}

/// 后台任务返回场景、修订和完整成功或失败值。
pub(crate) type VegetationCompileTaskResult = (VegetationCompileSource, u64, Result<CompiledVegetation, String>);

/// 植被作者图层single-flight编译状态。
#[derive(Resource, Default)]
pub(crate) struct VegetationCompileState {
    /// 最新期望场景身份。
    pub(crate) desired_scene_id: Option<SceneId>,
    /// 最新期望作者修订。
    pub(crate) desired_revision: u64,
    pub(crate) desired_source: Option<VegetationCompileSource>,
    /// 当前唯一在途CPU任务。
    pub(crate) task: Option<Task<VegetationCompileTaskResult>>,
    /// 最近一次确定失败所属场景。
    pub(crate) failed_scene_id: Option<SceneId>,
    /// 最近一次确定失败修订，避免稳定帧无条件重试坏输入。
    pub(crate) failed_revision: Option<u64>,
}

impl VegetationCompileState {
    /// 切换场景或关闭会话时仅使身份失效；在途CPU任务自然完成后再释放并丢弃。
    pub(crate) fn invalidate(&mut self) {
        self.desired_scene_id = None; // 迟到结果不再匹配任何活动场景。
        self.desired_revision = 0; // 清除旧作者修订。
        self.desired_source = None;
        self.failed_scene_id = None; // 新场景允许首次尝试。
        self.failed_revision = None; // 新场景不继承旧错误门。
    }
}
