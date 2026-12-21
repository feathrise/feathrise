//! 批量摆放的不可变输入与准备结果。地形、建筑与当前文档的采用门仍归场景管理。
use bevy::prelude::*;
use feathrise_scene_content::{
    BuildingPresetDescriptor, SceneId, ScenePlacementRecord, SceneTerrainObject,
    TerrainObjectTransform,
};
use std::sync::Arc;

pub struct ClipboardData {
    pub records: Vec<ScenePlacementRecord>,
    // 三维地形记录仍保存源局部姿态；独立冻结父变换，切换场景或关闭源文档后也能恢复完整世界矩阵。
    pub patch_frames: Arc<Vec<Option<TerrainObjectTransform>>>,
    pub origin: Vec3,
    pub source_scene: SceneId,
}
#[derive(Clone)]
pub struct PatchTarget {
    pub object: Arc<SceneTerrainObject>,
    // None是未命中/不支持；旧主Clipmap必须有显式身份，不能用空TerrainId猜测成功。
    pub legacy: bool,
}

#[derive(Clone, Copy, Default)]
pub struct PatchBudget {
    pub roots: usize,
    pub holes: usize,
}

pub struct PatchPasteContext {
    pub frames: Arc<Vec<Option<TerrainObjectTransform>>>,
    pub target: PatchTarget,
    pub existing: PatchBudget,
}

pub struct ClipboardCapture {
    pub scene_id: SceneId,
    pub records: Vec<(usize, ScenePlacementRecord)>,
    pub bounds: Rect,
    pub source_objects: Arc<[SceneTerrainObject]>,
}

pub struct RemovedBatch {
    pub records: Vec<(usize, ScenePlacementRecord)>,
    pub original_len: usize,
    pub heap_bytes: usize,
}

/// 只借用后台任务已经冻结的源表。重试缺页时保留此前算出的目标姿态，不再次叠加位移。
pub struct PasteInput<'a> {
    pub source: &'a [ScenePlacementRecord],
    pub delta: Vec3,
    pub presets: &'a [Option<BuildingPresetDescriptor>],
    pub work_plane: bool,
    pub has_buildings: bool,
    pub patch: Option<&'a PatchPasteContext>,
    pub bounds: Rect,
}

#[derive(Resource, Clone, Copy)]
pub struct BatchOperations {
    pub copy: fn(ClipboardCapture) -> Result<Arc<ClipboardData>, String>,
    pub remove: fn(Vec<(usize, ScenePlacementRecord)>, usize) -> Result<RemovedBatch, String>,
    pub ghosts: fn(&ClipboardData, &str) -> Result<Arc<Vec<ScenePlacementRecord>>, String>,
    pub paste: fn(PasteInput, &mut Vec<ScenePlacementRecord>) -> Result<Rect, String>,
    pub members: fn(
        &[ScenePlacementRecord],
        usize,
        &SceneId,
        Rect,
        Option<&PatchPasteContext>,
    ) -> Result<Vec<crate::selection::multi::SelectedMember>, String>,
}

/// 估算摆放记录所持有的几何版本和节点身份。只读容量，不遍历网格的顶点与面。
pub fn placement_record_heap_bytes(record: &ScenePlacementRecord) -> usize {
    let bytes = record.editor.name.capacity()
        + record.editor.group.capacity()
        + record
            .id
            .capacity()
            .saturating_add(record.asset_path.capacity())
            .saturating_add(
                record
                    .building_preset_id
                    .as_ref()
                    .map_or(0, String::capacity),
            ) // 建筑稳定身份属于完整撤销快照持有的堆字符串。
            .saturating_add(record.courtyard.as_ref().map_or(0, |courtyard| {
                courtyard
                    .instance_id
                    .capacity()
                    .saturating_add(courtyard.preset_id.capacity())
                    .saturating_add(courtyard.member_id.capacity())
            })); // 院落副本、预设和成员身份都由完整撤销快照持有。
    bytes.saturating_add(authored_mesh_bytes(record))
}

pub fn authored_mesh_bytes(record: &ScenePlacementRecord) -> usize {
    match &record.asset_target {
        feathrise_scene_content::ScenePlacementAssetTarget::EditableMesh { geometry, .. } => {
            geometry.allocation_bytes()
        }
        _ => 0,
    }
}
