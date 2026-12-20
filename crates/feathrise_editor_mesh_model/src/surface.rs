//! 网格表面运算只接收已冻结的输入及取消令牌，不接触文档调度、选区归属和历史。

pub mod material;
pub mod uv;

use crate::{geometry::WorldMesh, tools::PaintAction};
use bevy::prelude::*;
use feathrise_editor_animation_model::{data::{GlbStructure, MeshSurfaceEdit}, gizmo::handles::MoveCamera};
use std::sync::atomic::AtomicBool;

/// 快捷色仅提供常用的 sRGB 初值。材质、画笔和颜色节点共同使用当前的实际 RGB。
pub const SWATCHES: [[u8; 3]; 8] = [
    [255, 255, 255], [245, 180, 134], [182, 66, 56], [239, 177, 71],
    [49, 148, 123], [68, 125, 199], [113, 75, 144], [39, 48, 64],
];

/// 鼠标轨迹绑定了按下时的相机、文档节点和期望网格，松手才交给计算任务。
pub struct Stroke {
    pub camera: MoveCamera,
    pub points: Vec<Vec2>,
    pub radius: f32,
    pub color: [u8; 3],
    pub mode: PaintAction,
    pub mirror: Option<Mat4>,
    pub node: usize,
    pub expected: usize,
}

pub struct SurfaceOperations {
    pub blank: fn(&AtomicBool) -> Result<Vec<u8>, String>,
    pub validate: fn(&[u8], &AtomicBool) -> Result<(), String>,
    pub sample: fn(&Stroke, &GlbStructure, &WorldMesh, &AtomicBool) -> Result<[u8; 3], String>,
    pub paint: fn(&Stroke, &mut GlbStructure, &WorldMesh, &AtomicBool) -> Result<bool, String>,
    pub bake: fn(&material::Graph, &AtomicBool) -> Result<MeshSurfaceEdit, String>,
    pub render: fn(uv::Request, uv::Source<'_>, &AtomicBool) -> Result<uv::Frame, String>,
}
