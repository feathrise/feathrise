//! 对已冻结的工作网格执行环选、边环滑移、比例编辑和雕刻，不持有编辑会话或文档。

use crate::{MeshElementKind, geometry::WorldMesh, selection::MeshSelection};
use bevy::math::{Vec2, Vec3};
use feathrise_editor_animation_model::gizmo::GizmoCamera;
use std::sync::atomic::AtomicBool;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SculptTip { Raise, Lower, Smooth, Flatten, Grab }

impl SculptTip {
    pub fn label(self) -> &'static str {
        match self {
            Self::Raise => "抬高",
            Self::Lower => "压低",
            Self::Smooth => "平滑",
            Self::Flatten => "压平",
            Self::Grab => "抓取",
        }
    }
}

/// 按下时冻结修饰键、半径和遮罩。遮罩借用原选区，连续笔段不复制整份选择。
pub struct Stroke<'a> {
    pub camera: GizmoCamera,
    pub start: Vec2,
    pub cursor: Vec2,
    pub tip: SculptTip,
    pub radius: f32,
    pub strength: u8,
    pub mask: Option<(MeshElementKind, &'a MeshSelection)>,
}

/// 受影响顶点与按工作顶点编号排列的世界空间位移。空操作允许返回空表。
pub type Displacement = (MeshSelection, Vec<Vec3>);

pub struct BrushOperations {
    pub select: fn(&WorldMesh, &MeshSelection, bool, &AtomicBool) -> Result<MeshSelection, String>,
    pub slide: fn(&WorldMesh, &MeshSelection, f32, &AtomicBool) -> Result<Displacement, String>,
    pub stroke: fn(&WorldMesh, Stroke<'_>, &AtomicBool) -> Result<Displacement, String>,
    pub validate_displacement: fn(&WorldMesh, &WorldMesh, &AtomicBool) -> Result<(), String>,
    pub influence: fn(&WorldMesh, &MeshSelection, f32, bool, &AtomicBool) -> Result<(MeshSelection, Vec<f32>), String>,
}
