//! 承托与笔划查询只投递本次射线、相机和上一次已授权的真实命中信息。
use crate::EditorTool;
use bevy::prelude::{Mat4, Vec3};
use feathrise_scene_content::TerrainId;

pub struct GroundRay {
    pub origin: Vec3,
    pub direction: Vec3,
    pub camera: Mat4,
    pub orthographic: bool,
    pub paint: Option<EditorTool>,
    pub previous: Option<(TerrainId, Vec3)>,
}

pub struct GroundHit {
    pub terrain: TerrainId,
    pub point: Vec3,
    pub lower_layer: bool,
    pub volume_surface: bool,
    pub paint_point: Option<Vec3>,
    pub paint_from: Option<Vec3>,
}
