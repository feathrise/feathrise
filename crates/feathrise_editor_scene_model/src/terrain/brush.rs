//! 一次刷印冻结世界米制参数与按压票据；后台不得重新读取可变UI。
use crate::EditorTool;
use bevy::prelude::*;
#[derive(Clone, Copy)]
pub struct ObjectBrushInput {
    pub stroke: u64,
    pub tool: EditorTool,
    pub center: Vec3,
    pub radius: f32,
    pub strength: f32,
    pub speed: f32,
    pub delta_seconds: f32,
    /// 冻结首次命中的完整世界点，倾斜网格不能仅用世界Y还原本地整平面。
    pub plane_point: Vec3,
    pub shape: feathrise_terrain::volume::VolumeBrushShape,
    pub half_height: f32,
}
