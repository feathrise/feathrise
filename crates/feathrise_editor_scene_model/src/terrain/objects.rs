//! 单次地形对象事务的目标、编辑意图和作者结果。
use feathrise_scene_content::*;
use std::sync::Arc;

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

pub struct Prepared {
    pub stitch_bytes: usize,
    /// 相等性比较只在worker进行，主线程不扫描整个对象列表。
    pub changed: bool,
    pub objects: Arc<[SceneTerrainObject]>,
    pub selected: Option<TerrainId>,
    pub selected_index: Option<usize>,
}
