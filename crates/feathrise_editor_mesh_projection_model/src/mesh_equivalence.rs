//! 保留跨帧比较游标，按发起此次比较的算法继续推进。每个图元沿用内联状态。

use bevy::prelude::*;
pub use feathrise_scene_core::mesh_asset_versions::MeshVersions;

/// 比较期间只要任一 Mesh 资产可能变化，整份证明就必须重新开始。
pub struct MeshEquivalence {
    pub versions: MeshVersions,
    pub attribute: usize,
    pub offset: usize,
    pub attributes: usize,
    pub phase: Phase,
    pub step: fn(&mut Self, &Mesh, &Mesh, MeshVersions, &mut usize) -> Result<bool, String>,
}

#[derive(Clone, Copy)]
pub enum Phase { Attributes, Indices, Morph, Names(usize), SkinBounds, SkinJoints, Done }

impl MeshEquivalence {
    /// 每次最多比较 budget 字节；持有资产借用仅限当前帧，版本变化会失败关闭。
    pub fn advance(&mut self, a: &Mesh, b: &Mesh, versions: MeshVersions, budget: usize) -> Result<bool, String> {
        let mut remaining = budget.max(4);
        self.advance_budgeted(a, b, versions, &mut remaining)
    }

    /// 多图元共享同一帧的比较预算，不能为每个图元各发放一份完整字节预算。
    pub fn advance_budgeted(&mut self, a: &Mesh, b: &Mesh, versions: MeshVersions, remaining: &mut usize) -> Result<bool, String> {
        (self.step)(self, a, b, versions, remaining)
    }
}
