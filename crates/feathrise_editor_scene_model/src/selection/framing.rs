//! 一次内容取景的有界捕获票据；大块只持有Arc，完成前不改变相机。
use bevy::{prelude::*};
use feathrise_scene_content::{SceneId, SparseHeightTile, SparseHeightTileKey};
use std::{collections::BTreeMap, sync::Arc};

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Bounds {
    pub min: Vec3,
    pub max: Vec3,
}
impl Bounds {
    pub fn merge(target: &mut Option<Self>, next: Self) {
        if !next.min.is_finite() || !next.max.is_finite() || next.min.cmpgt(next.max).any() {
            return;
        }
        *target = Some(target.map_or(next, |old| Self {
            min: old.min.min(next.min),
            max: old.max.max(next.max),
        }));
    }
    pub fn transformed(min: Vec3, max: Vec3, matrix: Mat4) -> Self {
        let center = matrix.transform_point3((min + max) * 0.5);
        let half = (max - min) * 0.5;
        let extent = matrix.transform_vector3(Vec3::X).abs() * half.x
            + matrix.transform_vector3(Vec3::Y).abs() * half.y
            + matrix.transform_vector3(Vec3::Z).abs() * half.z;
        Self {
            min: center - extent,
            max: center + extent,
        }
    }
}

pub struct SparseSource {
    pub entity: Option<Entity>,
    pub scene_id: SceneId,
    pub path: String,
    pub frame: Mat4,
    pub live: BTreeMap<SparseHeightTileKey, Arc<SparseHeightTile>>,
    pub last: Option<SparseHeightTileKey>,
}
/// 内容取景对稀疏高度的求值从工作台后台任务调用。
#[derive(Resource)]
pub struct SparseBounds(pub fn(&std::path::Path, SparseSource) -> Result<Bounds,String>);
