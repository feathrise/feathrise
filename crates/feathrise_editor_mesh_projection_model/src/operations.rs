//! 网格投影跨库操作。按扫描批次、完整比较、表面或回收批次派发，状态随所属文档保存。

use bevy::{camera::primitives::Aabb, prelude::*};
use feathrise_scene_content::{EditableMeshGeometry, ScenePlacementAssetTarget};
use super::{CandidateSurface, NodeSurfaces, candidate_asset::MeshCandidateAsset,
    instance_scan::{CapturedNode, InstanceNodeScan}, mesh_equivalence::{MeshEquivalence, MeshVersions}};

type CompareMeshes = fn(&Mesh, &Mesh, MeshVersions) -> Result<MeshEquivalence, String>;

/// 仅场景摆放安装。主线程读取当前根的配方，后台任务只接收冻结值和同一个网格生成函数。
#[derive(Resource)]
pub struct BuiltinProjection {
    pub asset_target: fn(&World, Entity) -> Option<ScenePlacementAssetTarget>,
    pub generate: fn(EditableMeshGeometry) -> Mesh,
}

#[derive(Resource)]
pub struct MeshProjection {
    pub assets: &'static dyn super::candidate_asset::CandidateAssets,
    pub primitives: &'static dyn super::PrimitiveAssembler,
    pub scan: fn(&mut InstanceNodeScan, &mut World, usize) -> Result<Option<CapturedNode>, String>,
    pub compare: CompareMeshes,
    pub compare_content: CompareMeshes,
    pub swap: fn(&NodeSurfaces) -> GeometrySwap,
    pub prepare: fn(&mut CandidateSurface, &mut World, &NodeSurfaces, &MeshCandidateAsset,
        usize, Entity, Option<&[f32]>, usize) -> Result<(), String>,
    pub reclaim: fn(&mut World, &mut CandidateSurface, &MeshCandidateAsset,
        &mut Option<usize>, &mut Option<String>, usize) -> Result<bool, String>,
}

/// 逐组持有原图元及显示快照，场景交接与文件历史只能通过同一事务写入和回滚。
pub type GeometrySwap = Box<dyn GeometryTransfer>;
pub trait GeometryTransfer: Send + Sync {
    fn count(&self) -> usize;
    fn recorded(&self) -> usize;
    fn applied(&self) -> usize;
    fn conflicted(&self) -> bool;
    fn verify(&mut self, world: &World, applied: bool) -> Result<(), String>;
    fn record(&mut self, world: &World, entity: Entity, new_mesh: Handle<Mesh>, new_bounds: Aabb) -> Result<(), String>;
    fn apply(&mut self, world: &mut World, budget: usize) -> Result<bool, String>;
    fn rollback(&mut self, world: &mut World, budget: usize) -> Result<bool, String>;
}

/// 手势失败仍由调用方显示，投影层无需访问场景编辑器的活动工具或状态。
#[derive(Event)]
pub struct GestureFailed(pub String);
