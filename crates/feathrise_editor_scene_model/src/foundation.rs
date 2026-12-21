//! 建筑地基与场景历史共享的输入、局部差分和后台操作。地形作者源只在联合事务中替换。
use crate::history::HeightChange;
use bevy::prelude::Resource;
use feathrise_scene_content::{
    BuildingWorldQuad, SparseHeightSpec, SparseTerrainAuthorSession, SparseTerrainPreparedEdit,
};
use feathrise_terrain::{TerrainEditingIndex, TerrainMeshInput};
use std::sync::Arc;

/// 建筑后台任务执行联合整平所需的完整不可变地形输入。
#[derive(Clone, Debug)]
pub struct TerrainLevelingInput {
    /// 多对象光标不借另一网格的三角号；真实源三角在原CPU校验槽重新定位。
    pub locate_hit_triangle: bool,
    pub mesh: Arc<TerrainMeshInput>, // 当前作者GLB顶点；深复制只允许发生在CPU池。
    pub editing_index: Arc<TerrainEditingIndex>, // 同一拓扑的分桶、焊接组和真实邻接。
    pub hit_position: [f32; 3],      // 视口射线在目标表层的三维命中。
    pub hit_triangle: u32,           // 洞穴分层BFS使用的真实源三角。
    pub resolution: [u32; 2],        // 计算至少一个地形单元对角线的平台外扩。
    pub world_min: [f32; 2],         // 单元X/Z米制跨度来自当前清单。
    pub world_max: [f32; 2],         // 与resolution共同决定有限过渡带。
    pub minimum_height: f32,         // 结果不得越过GLB可编码量程。
    pub maximum_height: f32,         // 平台最高点和全部抬升都必须保持在此范围。
}

/// 后台完整计算后供主线程一次换指针采用的联合整平结果。
#[derive(Clone, Debug)]
pub struct TerrainLevelingOutput {
    pub source_mesh_identity: usize, // 采用前与当前Arc分配身份复核，拒绝同修订异常换源。
    pub mesh: Arc<TerrainMeshInput>, // 已完成全部局部Y修改的新完整网格。
    pub changes: Vec<HeightChange>,  // 同一建筑命令撤销和重做所需的精确源下标差分。
    pub platform_height: f32,        // 建筑模型地基基准对齐的最终平台世界Y。
}

/// 先在 IO 任务中确定覆盖范围并预取，再把同一窗口交给 CPU 任务。两步都不写回作者源。
pub type PlatformGrid = ([u64; 2], [u64; 2], f32);

#[derive(Resource, Clone, Copy)]
pub struct BuildingFoundations {
    pub level_mesh: fn(TerrainLevelingInput, BuildingWorldQuad) -> Result<TerrainLevelingOutput, String>,
    pub grid_bounds: fn(&SparseHeightSpec, BuildingWorldQuad) -> Result<PlatformGrid, String>,
    pub level_sparse: fn(
        &mut SparseTerrainAuthorSession, BuildingWorldQuad, PlatformGrid,
    ) -> Result<(SparseTerrainPreparedEdit, f32), String>,
}
