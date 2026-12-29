//! 体素查询携带 SDK 已冻结的表面。普通文档操作无需引入运行时几何。
use feathrise_editor_scene_model::terrain::{
    GroundHit, GroundRay, LoadVegetation, Mutation, ObjectBrushInput, Prepared, TerrainCanvas,
    TerrainDocumentIdentity, TerrainSavePlan, height::HeightWorker,
};
use crate::volume_sculpt::{NativeFieldInput, ObjectEdit};
use bevy::{prelude::Resource, tasks::Task};
use crate::terrain_ground::TerrainGroundSnapshot;
use std::collections::BTreeSet;
use feathrise_scene_content::{ScenePortalRecord, TerrainId, SceneManifestAsset, SceneTerrainObject};
use std::{path::PathBuf, sync::Arc};

/// 雕刻和体素场输入含运行时查询快照，地形后台事务只调用本次输入冻结的体素实现。
pub enum TerrainRequest {
    Edit(Mutation),
    Brush(
        TerrainId,
        ObjectBrushInput,
        Option<ObjectEdit<ObjectBrushInput>>,
    ),
    /// 独立体素的材质、种植和积水沿用同一来源版本与整笔历史，不开第二个IO槽。
    Field(
        TerrainId,
        NativeFieldInput,
        ObjectEdit<NativeFieldInput>,
    ),
}

impl From<Mutation> for TerrainRequest {
    fn from(mutation: Mutation) -> Self {
        Self::Edit(mutation)
    }
}

/// 同一条真实射线可给出悬停点，但缺页或失败时不能把后层命中交给正式编辑。
pub struct GroundTrace {
    pub visible: Option<GroundHit>,
    pub complete: Result<(), feathrise_scene::ClipmapGroundHit>,
}

#[derive(Resource, Clone, Copy)]
pub struct TerrainTools {
    pub ground: &'static crate::terrain_ground::GroundOperations,
    pub height: HeightWorker,
    pub trace: fn(&TerrainGroundSnapshot, &BTreeSet<TerrainId>, GroundRay) -> GroundTrace,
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
