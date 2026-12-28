//! 密度源历史只浅共享；派生网格和文件字节不进入撤销栈。
use feathrise_editor_scene_model::EditorTool;
use bevy::prelude::*;
use bevy::tasks::Task;
use feathrise_scene::TerrainVolumePreviewTarget;
use feathrise_scene_content::{SceneId, ScenePlacementRecord, SceneTerrainCutout};
use feathrise_terrain::volume::{VolumeBrush, sparse::VolumeSource};
use std::sync::Arc;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SpatialBrushIdentity {
    pub scene_id: SceneId,
    pub folder: String,
    pub revision: u64,
    pub terrain: u64,
    pub structure: u64,
    pub tool: EditorTool,
}

#[derive(Clone, Debug)]
pub struct SpatialBrushRequest {
    pub identity: SpatialBrushIdentity,
    pub brush: VolumeBrush,
    pub path: Option<std::sync::Arc<feathrise_terrain::volume::VolumePathPlan>>,
}

#[derive(Clone)]
pub struct VolumeSnapshot {
    pub record: ScenePlacementRecord,
    pub source: Arc<VolumeSource>,
}
#[derive(Clone)]
/// 外部作者只携带该历史值；内容和创建仍由普通编辑器自己的受检事务掌握。
pub struct VolumeSculptChange {
    pub scene_id: SceneId,
    pub index: usize,
    pub before: Option<VolumeSnapshot>,
    pub after: VolumeSnapshot,
}
#[derive(Clone)]
pub struct VolumeSaveFile {
    pub placement_id: String,
    pub path: String,
    pub bytes: Arc<Vec<u8>>,
}

pub struct PreparedVolume {
    pub snapshot: VolumeSnapshot,
    pub render_record: ScenePlacementRecord,
    pub resident_window: Option<feathrise_scene::StreamedVolumeResident>,
    pub bytes: Arc<Vec<u8>>,
    pub meshes: Vec<Mesh>,
    pub fields: feathrise_scene::VolumeSurfaceFields,
}
pub enum JobOutput {
    Prepared(Box<PreparedVolume>),
    Staged(Box<SpatialSculptTransaction>), // 私有索引根进度；不能发布实体、场景记录或历史。
    Opened(VolumeSnapshot),
    Unchanged { at_boundary: bool },
}
pub struct Work {
    pub task: Task<Result<JobOutput, String>>,
    pub scene_id: SceneId,
    pub revision: u64,
    pub source: Option<Arc<VolumeSource>>,
    pub index: usize,
    pub history: Option<(bool, Box<VolumeSculptChange>)>,
    pub ground: Option<[u64; 7]>,
    pub opening: bool,
    pub spatial: Option<SpatialBrushRequest>,
}
/// 确认式长笔划只驻留一个私有版本与一个批次；基础作者源保持原样直到整笔完成。
pub struct SpatialSculptTransaction {
    pub request: SpatialBrushRequest,
    pub snapshot: VolumeSnapshot,
    pub batches: SpatialBatches,
    pub batch: Option<feathrise_terrain::volume::VolumeBrushBatch>,
    pub ground: [u64; 7],
    pub changed: bool,
}
pub struct Adoption {
    pub root: Entity,
    pub revision: u64,
    pub index: usize,
    pub next: Option<VolumeSnapshot>,
    pub bytes: Option<Arc<Vec<u8>>>,
    pub previous: Option<TerrainVolumePreviewTarget>,
    pub history: Option<(bool, Box<VolumeSculptChange>)>,
    pub started: f64,
    pub expected: Option<ScenePlacementRecord>,
    pub spatial: Option<SpatialBrushRequest>,
}

pub enum SpatialBatches {
    Line(feathrise_terrain::volume::VolumeBrushBatches),
    Path(feathrise_terrain::volume::VolumePathBatches),
}
pub struct Stroke {
    pub spatial: Option<SpatialBrushRequest>, // 保留整段和场景/作者/高度/结构身份，缺页等待也不能冒领新源。
    pub shape: feathrise_terrain::volume::VolumeBrushShape,
    pub half_height: f32,
    pub lock_height: bool,
    pub flatten_height: Option<f32>, // 首次真实落点冻结；缺页、打开旧源和后台分段都不得重采样。
    pub field: Option<(
        feathrise_terrain::volume::sparse::paged::VolumeFieldBrush,
        Vec3,
        Vec3,
    )>,
    pub tool: feathrise_editor_scene_model::EditorTool,
    pub revision: u64,
    pub before: Option<VolumeSnapshot>,
    pub index: usize,
    pub released: bool,
    pub last: Option<Vec3>,
    pub tail: Option<(Vec3, VolumeBrush)>,
    pub first_click_done: bool,
    pub seed: Option<(ScenePlacementRecord, f32, VolumeBrush)>,
    pub new_region: bool,
    pub history_slot: Option<usize>, // 首次完整采用即登记；后续段仅更新本笔末值。
    pub started: f64,
}
#[derive(Default)]
pub struct RecordIndex {
    pub identity: Option<(SceneId, u64)>,
    pub next: usize,
    pub ready: bool,
    pub error: Option<String>,
    pub records: Vec<(usize, ScenePlacementRecord, Option<SceneTerrainCutout>)>, // 至多32个三维根。
}

/// 一段三维涂绘冻结真实表面及世界笔触；对象姿态换代后由同一作者票据拒收。
#[derive(Clone)]
pub struct NativeFieldInput {
    pub stroke: u64,
    pub brush: feathrise_terrain::volume::sparse::paged::VolumeFieldBrush,
    pub query: feathrise_scene_queries::paint_surface::PaintSurfaceSnapshot,
    pub ray: (Vec3, Vec3),
}

pub struct VerifiedVolume {
    pub bytes: Arc<Vec<u8>>, // 同一不可变文件身份，IO阶段不能拿其他文件套用CPU证明。
    pub hash: String,
    pub footprint: Vec<[[f32; 2]; 2]>,
    pub paged: Option<feathrise_terrain::volume::sparse::paged::PagedVolume>,
}

/// 场景只提供当前活动画布的不可变元数据。候选计算不能保留或修改整个草稿。
pub struct SegmentInput<'a> {
    pub scene_id: SceneId,
    pub revision: u64,
    pub folder: String,
    pub terrain_id: Option<feathrise_scene_content::TerrainId>,
    pub transform: Mat4,
    pub bounds: Rect,
    pub next_index: usize,
    pub ground: &'a feathrise_scene::ClipmapGroundSnapshot,
    pub physics: Option<Vec3>,
    pub lods: Arc<[feathrise_terrain::volume::sparse::paged::VolumeDisplayLod]>,
}
