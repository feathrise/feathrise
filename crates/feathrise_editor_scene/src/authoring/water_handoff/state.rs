//! 正式水域文件交接的纯状态机。

use std::time::Duration;

use feathrise_scene_content::SceneId;
use feathrise_scene::{DynamicWaterPhase, ScenePlacementRuntimePhase};


/// 保存成功发布与失败后恢复旧磁盘版本共享同一事件门，但身份换代语义不同。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum WaterFileHandoffPurpose {
    SavePublish,     // 证明刚保存的新正式批次已被运行时原子采用。
    RollbackRestore, // 证明失败事务恢复的旧正式批次已重新覆盖AssetServer缓存。
}

/// 不依赖ECS的正式水域完成门身份与跨帧状态。
#[derive(Clone, Debug)]
pub(super) struct WaterFileHandoffGate {
    pub(super) purpose: WaterFileHandoffPurpose,
    pub(super) scene_id: SceneId,
    pub(super) water_revision: u64,
    pub(super) baseline_generation: u64,
    #[allow(dead_code)] // 保留发布开始时间作为诊断元数据，不再以总耗时拒收大水体。
    pub(super) started_at: Duration,
    pub(super) all_inputs_succeeded_frame: Option<u32>,
}

/// 当前帧用于纯状态门判断的全部运行时证据。
#[derive(Clone, Copy)]
pub(super) struct WaterFileHandoffEvidence<'a> {
    pub(super) active_scene_id: Option<&'a SceneId>,
    pub(super) status_scene_id: Option<&'a SceneId>,
    pub(super) phase: DynamicWaterPhase,
    pub(super) input_draft_revision: Option<u64>, // 作者Ready/Failed均不能冒充正式磁盘输入的采用证据。
    pub(super) desired_generation: u64,
    pub(super) applied_generation: u64,
    #[allow(dead_code)]
    pub(super) now: Duration,
    pub(super) frame: u32,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum WaterFileHandoffDecision {
    Waiting,
    Complete,
    RuntimeFailed,
}

/// 正式摆放发布后的纯完成门；资产内容无变化的失败重试也沿同一身份等待。
#[derive(Clone, Debug)]
pub(super) struct PlacementFileHandoffGate {
    pub(super) scene_id: SceneId,
    pub(super) baseline_revision: u64,
    pub(super) baseline_attempt_revision: u64,
    /// 最近一次已经观察到的当前场景真实运行时推进修订。
    pub(super) last_progress_revision: u64,
    /// 最近一次匹配场景推进的真实时间；总耗时可以超过三十秒。
    pub(super) last_progress_at: Duration,
}

/// 当前帧的正式摆放运行时证据。
#[derive(Clone, Copy)]
pub(super) struct PlacementFileHandoffEvidence<'a> {
    pub(super) active_scene_id: Option<&'a SceneId>,
    pub(super) status_scene_id: Option<&'a SceneId>,
    pub(super) phase: ScenePlacementRuntimePhase,
    pub(super) revision: u64,
    pub(super) attempt_revision: u64,
    pub(super) progress_revision: u64,
    pub(super) now: Duration,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum PlacementFileHandoffDecision {
    Waiting,
    Complete,
    RuntimeFailed,
}

impl PlacementFileHandoffGate {
    /// 旧失败不能放行刚发布的批次。正常交接和同批其他文件失败后的迟到候选共用此判据。
    pub(super) fn failed_attempt(&self, phase: ScenePlacementRuntimePhase, attempt: u64) -> bool {
        phase == ScenePlacementRuntimePhase::Failed && attempt > self.baseline_attempt_revision
    }
}

/// 只接受发布后严格更新的当前场景Ready；旧Failed必须先出现新尝试修订才可拒绝保存。
pub(super) fn placement_file_handoff_decision(
    gate: &mut PlacementFileHandoffGate,
    evidence: PlacementFileHandoffEvidence<'_>,
) -> PlacementFileHandoffDecision {
    if evidence.status_scene_id == Some(&gate.scene_id)
        && evidence.progress_revision > gate.last_progress_revision
    {
        gate.last_progress_revision = evidence.progress_revision;
        gate.last_progress_at = evidence.now; // 只接受匹配当前正式场景的单调真实推进，另一场景不能续命。
    }

    if evidence.active_scene_id != Some(&gate.scene_id) {
        return PlacementFileHandoffDecision::Complete; // 已离开场景时下次进入会从正式缓存完整重建。
    }
    if evidence.status_scene_id != Some(&gate.scene_id) {
        return PlacementFileHandoffDecision::Waiting; // 运行时尚未切到本次正式目标，不能借另一场景状态放行。
    }
    if gate.failed_attempt(evidence.phase, evidence.attempt_revision) {
        return PlacementFileHandoffDecision::RuntimeFailed; // 严格新尝试失败才恢复dirty并阻止自动关闭。
    }
    if evidence.phase == ScenePlacementRuntimePhase::Ready
        && evidence.revision > gate.baseline_revision
        && evidence.attempt_revision > gate.baseline_attempt_revision
    {
        return PlacementFileHandoffDecision::Complete; // 候选也必须在建门后开始，排除旧Building恰好随后完成。
    }
    PlacementFileHandoffDecision::Waiting
}

/// 正式文件一旦开始发布或恢复，缓存责任只跟随场景，不会被后续作者修订绕过。
pub(super) fn water_file_handoff_decision(
    gate: &WaterFileHandoffGate,
    evidence: WaterFileHandoffEvidence<'_>,
) -> WaterFileHandoffDecision {


    if let Some(success_frame) = gate.all_inputs_succeeded_frame
        && evidence.frame != success_frame
    {
        if evidence.active_scene_id != Some(&gate.scene_id) {
            return WaterFileHandoffDecision::Complete; // 已离开的场景只需证明缓存文件完整恢复。
        }
        let status_matches = evidence.status_scene_id == Some(&gate.scene_id)
            && evidence.input_draft_revision.is_none();
        if status_matches
            && evidence.phase == DynamicWaterPhase::Failed
            && evidence.desired_generation > gate.baseline_generation
        {
            return WaterFileHandoffDecision::RuntimeFailed;
        }
        if status_matches
            && evidence.phase == DynamicWaterPhase::Ready
            && evidence.desired_generation > gate.baseline_generation
            && evidence.applied_generation == evidence.desired_generation
        {
            return WaterFileHandoffDecision::Complete;
        }
    }

    WaterFileHandoffDecision::Waiting
}
