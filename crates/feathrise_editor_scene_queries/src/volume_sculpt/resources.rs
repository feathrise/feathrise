//! 活动作者域只保留一个后台任务、一个空间批次和一份待联合采用的候选。
use super::types::*;
use feathrise_editor_scene_model::terrain::ObjectBrushInput;
use bevy::{prelude::*, tasks::Task};
use feathrise_scene_content::SceneId;
use feathrise_scene_content::{
    SceneManifestAsset, ScenePlacementsAsset, SceneTerrainObject,
    authoring_transaction::PreparedWrite,
};
use feathrise_terrain::volume::sparse::{VolumeMemoryBudget, VolumeSource};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Weak};

pub const HISTORY_BYTES: usize = 64 * 1024 * 1024;
pub const RECORD_SCAN: usize = 128;

#[derive(Resource, Default)]
pub struct VolumeAuthoringState {
    pub scope: Option<SceneId>,
    pub current: Option<VolumeSnapshot>,
    pub current_index: usize,
    pub root: Option<Entity>,
    pub stroke: Option<Stroke>,
    pub work: Option<Work>,
    pub spatial_transaction: Option<SpatialSculptTransaction>,
    pub adoption: Option<Adoption>,
    pub release: Option<Task<()>>,
    pub index: RecordIndex,
    pub sources: Vec<Weak<VolumeSource>>, // 弱引用仅计唯一源，不延长历史寿命。
    pub holds: Vec<Arc<VolumeSource>>,    // 保证通用历史清空不会在主帧成为大密度数组的最后释放者。
    pub budget: Arc<VolumeMemoryBudget>, // 所有块/缓存共享真实分配额度，Arc历史重复引用不重复计费。
    pub files: Vec<VolumeSaveFile>,      // 最多32条Arc文件；保存前按稳定ID及路径复核。
    pub unsaved_region: Option<String>,
    pub saved_sequence: u64,
    pub retired_files: Vec<VolumeSaveFile>,
}
impl VolumeAuthoringState {
    /// 复用已完成的体积索引判定二维快刷资格，不在每个刷印上重扫任意数量的摆放记录。
    pub fn planar_density_refresh_available(
        &self,
        scene: Option<&SceneId>,
        structure_revision: u64,
    ) -> bool {
        !self.busy()
            && self.index.ready
            && self.index.error.is_none()
            && self.index.records.is_empty()
            && self.index.identity.as_ref().is_some_and(|(map, revision)| {
                Some(map) == scene && *revision == structure_revision
            })
    } // 有洞壁/体积继承时仍采用完整植被来源，不能只更新室外草窗而留下旧三维密度。

    pub fn retarget_terrain_canvas(&mut self) {
        self.current = None;
        self.current_index = 0;
        self.root = None;
        self.index = RecordIndex::default();
        // 文件和历史属于整个场景，切换画布只丢弃可重建的当前拾取缓存。
    }

    /// 首次采用已登记历史，松手仅收口，避免再追加第二条命令。
    pub fn finish_stroke(&mut self) {
        if self.work.is_none()
            && self.adoption.is_none()
            && self.spatial_transaction.is_none()
            && self.stroke.as_ref().is_some_and(|stroke| {
                stroke.released
                    && stroke.first_click_done
                    && stroke.tail.is_none()
                    && stroke.seed.is_none()
            })
        {
            self.stroke = None;
        }
    }
    pub fn flatten_height(&self) -> Option<f32> {
        self.stroke
            .as_ref()
            .filter(|s| s.tool == feathrise_editor_scene_model::EditorTool::VolumeFlatten)
            .and_then(|s| s.flatten_height)
    }

    pub fn brush_height(&self) -> Option<f32> {
        self.stroke.as_ref().and_then(|s| s.flatten_height)
    }

    pub fn busy(&self) -> bool {
        self.stroke.is_some()
            || self.work.is_some()
            || self.spatial_transaction.is_some()
            || self.adoption.is_some()
            || self.release.is_some()
    }
    pub fn writing_placements_for(&self, scene: &SceneId) -> bool {
        self.work
            .as_ref()
            .is_some_and(|work| &work.scene_id == scene)
            || self.scope.as_ref() == Some(scene)
                && (self.stroke.is_some()
                    || self.spatial_transaction.is_some()
                    || self.adoption.is_some())
    }
    pub fn surface_paint_busy(&self) -> bool {
        self.stroke
            .as_ref()
            .is_some_and(|stroke| stroke.tool == feathrise_editor_scene_model::EditorTool::Surface)
    }
    pub fn save_files(&self) -> Vec<VolumeSaveFile> {
        self.files.clone()
    }
    pub fn reserve_source(&mut self) -> Result<(), String> {
        self.sources.retain(|source| source.strong_count() > 0);
        let bytes: usize = self
            .holds
            .iter()
            .filter(|s| Arc::strong_count(s) > 1 && !s.is_sparse())
            .map(|s| s.memory_bytes())
            .sum();
        let one = 65usize.pow(3) * 2 + 65usize.pow(2) * 4;
        if bytes + self.budget.used_bytes() + one > HISTORY_BYTES || self.sources.len() >= 128 {
            return Err("三维雕刻历史达到64MiB预算；请结束当前会话后重新打开场景".into());
        }
        self.budget.reserve_legacy_bytes(bytes + one)?;
        Ok(())
    }
    pub fn reserve_restore(&mut self) -> Result<(), String> {
        // 历史源已被计入额度，恢复只派生网格/文件；不能拿“下一份源”的额度阻止撤销。
        let bytes = self
            .holds
            .iter()
            .filter(|s| Arc::strong_count(s) > 1 && !s.is_sparse())
            .map(|s| s.memory_bytes())
            .sum();
        self.budget.reserve_legacy_bytes(bytes)
    }
    pub fn register_source(&mut self, source: &Arc<VolumeSource>) {
        // 持久版本只有固定大小的索引根，历史不占密度缓存额度，也不受旧128份源门限制。
        if matches!(source.as_ref(), VolumeSource::Paged(_)) {
            return;
        }
        if !self
            .sources
            .iter()
            .any(|old| old.as_ptr() == Arc::as_ptr(source))
        {
            self.sources.push(Arc::downgrade(source));
            self.holds.push(source.clone());
        }
    }
}

pub type ObjectEdit<T> =
    fn(PathBuf, SceneId, SceneTerrainObject, T, String) -> Task<Result<SceneTerrainObject, String>>;

/// 只传本次操作所需的快照。体素对象和 Clipmap 内嵌雕刻共用同一插件，
/// 预览、历史和保存必须始终指向被当前会话接受的完整作者版本。
#[derive(Resource, Clone, Copy)]
pub struct VolumeSculptTools {
    pub edit_voxel: ObjectEdit<ObjectBrushInput>,
    pub edit_fields: ObjectEdit<NativeFieldInput>,
    pub start_segment: fn(
        &mut VolumeAuthoringState,
        SegmentInput<'_>,
        &mut dyn FnMut() -> String,
    ) -> Result<(), String>,
    pub restore: fn(
        VolumeSnapshot,
        String,
        Option<Vec3>,
        Arc<[feathrise_terrain::volume::sparse::paged::VolumeDisplayLod]>,
    ) -> Task<Result<JobOutput, String>>,
    pub poll: fn(
        &mut VolumeAuthoringState,
        &mut super::VolumeRuntime,
        super::VolumeFrame,
    ) -> super::VolumeUpdate,
    pub publish: fn(
        &mut VolumeAuthoringState,
        &mut ScenePlacementsAsset,
        Rect,
        u64,
        Adoption,
    ) -> Result<String, String>,
    pub verify: fn(&[VolumeSaveFile]) -> Result<Vec<VerifiedVolume>, String>,
    pub prepare_verified: for<'a> fn(
        &Path,
        &str,
        &SceneManifestAsset,
        &ScenePlacementsAsset,
        &[VolumeSaveFile],
        &[VerifiedVolume],
        &mut Vec<PreparedWrite<'a>>,
    ) -> Result<(), String>,
}
