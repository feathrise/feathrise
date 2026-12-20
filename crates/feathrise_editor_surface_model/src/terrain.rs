//! 地形对象集合的写入请求与采用结果。场景冻结输入并保存新源，后台算法由地表插件提供。
use bevy::{prelude::Resource, tasks::Task};
use feathrise_scene_content::*;
use std::{path::PathBuf, sync::Arc};

pub mod creation;
pub mod fields;

pub enum Mutation {
    StitchNearest(TerrainId, std::collections::BTreeSet<TerrainId>),
    Unstitch(TerrainId),
    Enabled(TerrainId, bool),
    Rename(TerrainId, String),
    LodPolicy(TerrainId, Option<feathrise_scene_content::MeshLodPolicy>),
    /// 雕刻与原生场写侧已完成源版本核对，按原对象身份替换，复用集合校验。
    Replace(TerrainId, Box<SceneTerrainObject>),
    Transform(TerrainId, TerrainObjectTransform),
    Add(SceneTerrainKind),
    Remove(TerrainId),
    Value(TerrainId, usize, f32, bool),
    AddLod(TerrainId, bool),
    /// 删除提交时冻结的真实层下标，不把列表选中项默认为末层。
    RemoveLod(TerrainId, bool, usize),
}

/// 所有权交给单个后台任务，不在输入帧展开对象集合。
pub struct TerrainWork {
    pub root: PathBuf,
    pub owner: SceneManifestAsset,
    pub objects: Arc<[SceneTerrainObject]>,
    pub mutation: Mutation,
    pub creation: [f32; 8],
    pub serial: u64,
    /// 碰撞窗口预算应与运行时一致，场景宿主提供正式校验器。
    pub validate_collision: fn(&SparseHeightSpec, &[SceneCollisionLod]) -> Result<(), String>,
}

pub struct Prepared {
    pub stitch_bytes: usize,
    /// 相等性比较只在worker进行，主线程不扫描整个对象列表。
    pub changed: bool,
    pub objects: Arc<[SceneTerrainObject]>,
    pub selected: Option<TerrainId>,
    pub selected_index: Option<usize>,
}

pub enum NewSource {
    Voxel(String, Vec<u8>),
    Clipmap(SceneId, TerrainId, SparseHeightSpec),
}

#[derive(Resource, Clone, Copy)]
pub struct TerrainTools {
    pub prepare: fn(TerrainWork) -> Task<Result<(Prepared, Option<NewSource>), String>>,
}
