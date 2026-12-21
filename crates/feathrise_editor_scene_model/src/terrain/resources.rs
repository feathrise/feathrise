//! 地形后端的唯一操作表。任务只返回候选，启动帧不复制几何或画布像素。
use super::{GroundHit, GroundRay, TerrainCanvas, TerrainDocumentIdentity, TerrainRequest, Prepared, TerrainSavePlan};
use bevy::{prelude::Resource, tasks::Task};
use crate::terrain_ground::{SurfaceInput, TerrainGroundSnapshot};
use std::collections::BTreeSet;
use feathrise_scene_content::{SceneId, ScenePortalRecord, TerrainId, SceneManifestAsset, SceneTerrainObject};
use std::{path::PathBuf, sync::Arc};

/// 跨网格绘制和批量换预设只在已有 IO 任务中读取需要的植被画布。
pub type LoadVegetation = fn(TerrainDocumentIdentity, Option<Arc<TerrainCanvas>>, bool) -> Result<TerrainCanvas, String>;

#[derive(Resource, Clone, Copy)]
pub struct TerrainTools {
    pub height: super::height::HeightWorker,
    pub refresh_ground: fn(
        Option<Arc<TerrainGroundSnapshot>>, SceneId, u64,
        Arc<[SceneTerrainObject]>, Vec<SurfaceInput>,
    ) -> Result<Arc<TerrainGroundSnapshot>, String>,
    pub trace: fn(&TerrainGroundSnapshot, &BTreeSet<TerrainId>, GroundRay) -> Option<GroundHit>,
    pub follow_portals: fn(&TerrainGroundSnapshot, &mut [ScenePortalRecord]) -> Result<(), String>,
    pub prepare: fn(
        PathBuf,
        SceneManifestAsset,
        Arc<[SceneTerrainObject]>,
        TerrainRequest,
        [f32; 8],
        u64,
    ) -> Task<Result<Prepared, String>>,
    pub load: fn(TerrainDocumentIdentity, Option<Arc<TerrainCanvas>>, bool, bool) -> Result<TerrainCanvas, String>,
    pub load_vegetation: LoadVegetation,
    pub plan_save: fn(SceneManifestAsset, Vec<Arc<TerrainCanvas>>) -> Task<Result<TerrainSavePlan, String>>,
}
