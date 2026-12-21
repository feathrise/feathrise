//! 捕获输入只借用本帧的权威来源。快照与完成版本可跨帧共享，后台工作槽留在预览插件。
use crate::{
    source_glbs::{SourceGlbEdits, SourceGlbIdentity},
    terrain::TerrainCanvas,
};
use bevy::prelude::Resource;
use feathrise_scene_content::*;
use std::{
    collections::{BTreeMap, BTreeSet},
    sync::Arc,
};

#[derive(Clone, Debug, PartialEq)]
pub struct SourceIdentity {
    pub scene_id: SceneId,
    pub active: Option<TerrainId>,
    pub revisions: [u64; 15],
    pub glbs: SourceGlbIdentity,
}

/// 同名水层可能分别归属场景根和活动网格，不能在投影时相互替代。
pub struct WaterSource<'a> {
    pub water: Option<&'a SceneWaterAsset>,
    pub masks: &'a BTreeMap<String, Arc<Vec<u8>>>,
    pub asset_path: &'a str,
}

pub struct SnapshotDraft<'a> {
    pub scene_id: &'a SceneId,
    pub manifest: &'a SceneManifestAsset,
    pub folder: &'a str,
    pub placements: &'a ScenePlacementsAsset,
    pub portals: &'a ScenePortalsAsset,
    pub boundaries: Option<&'a SceneBoundariesAsset>,
    pub source_glb_edits: &'a SourceGlbEdits,
    pub terrain_manifest: &'a SceneManifestAsset,
    pub terrain_folder: &'a str,
    pub terrain_values: &'a BTreeMap<TerrainId, Arc<TerrainCanvas>>,
    pub surface: Option<&'a SceneSurfaceAsset>,
    pub surface_weights: &'a Option<Arc<Vec<u8>>>,
    pub surface_indices: &'a Option<Arc<Vec<u8>>>,
    pub puddle_mask: &'a Option<Arc<Vec<u8>>>,
    pub vegetation: Option<&'a SceneVegetationAsset>,
    pub vegetation_densities: &'a BTreeMap<String, Arc<Vec<u8>>>,
    pub water: WaterSource<'a>,
    pub root_water: WaterSource<'a>,
}

/// 只在开始一次捕获时读取，避免逐帧重复计算目录及外部作者状态。
pub struct SnapshotHeader<'a> {
    pub domain_dirty: bool,
    pub boundary_path: Option<String>,
    pub root_vegetation: Option<&'a SceneVegetationAsset>,
}

/// 与同一完整字节快照一起后台冻结；只有真实采用回执才能给新对象发临时姿态。
#[derive(Default)]
pub struct EmbeddedPoseTargets {
    pub subscenes: BTreeSet<feathrise_scene_content::SceneInstanceId>,
    pub terrains: BTreeSet<feathrise_scene_content::TerrainId>,
}
impl EmbeddedPoseTargets {
    pub fn capture(manifest: &feathrise_scene_content::SceneManifestAsset) -> Self {
        Self {
            subscenes: manifest
                .subscenes
                .iter()
                .map(|value| value.id.clone())
                .collect(),
            terrains: manifest
                .terrains
                .iter()
                .flat_map(|values| values.iter())
                .map(|value| value.id.clone())
                .collect(),
        }
    }
}

/// 编码完成的完整不可变快照；宿主只传字节，不取得作者资源或 GPU 句柄。
pub struct EmbeddedSnapshot {
    pub scene_id: String,
    pub author_revision: u64,
    pub bytes: Arc<Vec<u8>>,
    pub pose_targets: Arc<EmbeddedPoseTargets>,
}

#[derive(Resource, Default)]
pub struct EmbeddedSnapshotState {
    /// 原独立 World 模式默认关闭，不为对照模式增加整图捕获工作。
    pub enabled: bool,
    pub revision: u64,
    pub scene_id: Option<String>,
    pub ready: Option<Arc<EmbeddedSnapshot>>,
    /// 当前作者数据仍在收口、捕获或编码；纯浮层遮挡和鼠标静默释放不改变此状态。
    pub pending: bool,
    pub error: Option<String>,
}
