//! 单个后台请求只借用一次工作网格和图元，不将编辑状态或文档生命周期交给算法库。
use crate::{
    JoinCounts, MeshElementKind, ShapeEdit, SubdivisionOptions, brush::BrushOperations,
    geometry::WorldMesh, quality::{Report, SourceGeometry}, selection::MeshSelection,
    topology::NativeSubdivision,
};
use bevy::prelude::{Mat3, Mat4, Resource, Vec3};
use std::sync::atomic::AtomicBool;

type Parts = [(Vec<Vec3>, Vec<u32>)];
type Offsets<'a> = Option<&'a [Option<Vec<Vec3>>]>;
type Preview = Result<Option<NativeSubdivision>, String>;
type WidthEdit = fn(&Parts, &WorldMesh, Mat4, MeshElementKind, &MeshSelection, f32, Offsets<'_>, &AtomicBool) -> Preview;

/// 指针与手柄先求世界空间变换，再按源面角映射回写局部坐标。
#[derive(Clone, Copy)]
pub enum ElementTransform {
    Move(Vec3),
    Rotate { origin: Vec3, axis: Vec3, radians: f32 },
    Scale { origin: Vec3, axes: Vec3, factor: f32 },
}

/// 来源图元中实际受手势影响的顶点，以及同一个局部线性变换。
#[derive(Clone)]
pub struct NativePositionTransform {
    pub local_linear: Mat3,
    pub affected: Vec<u32>,
    pub mirrored: Vec<u32>,
    pub weighted: Vec<(u32, Mat3)>,
}

impl NativePositionTransform {
    pub fn edit(&self, primitive: usize) -> feathrise_editor_animation_model::data::PrimitivePositionTransform<'_> {
        feathrise_editor_animation_model::data::PrimitivePositionTransform {
            primitive, local_linear: self.local_linear, affected: &self.affected, mirrored: &self.mirrored, weighted: &self.weighted,
        }
    }
}

pub struct TopologyOperations {
    pub shape: fn(&Parts, &WorldMesh, Mat4, ShapeEdit, MeshElementKind, &MeshSelection, f32, Offsets<'_>,
        &AtomicBool) -> Result<NativeSubdivision, String>,
    pub subdivide: fn(&Parts, &WorldMesh, Mat4, MeshElementKind, &MeshSelection, SubdivisionOptions,
        Offsets<'_>, &AtomicBool) -> Result<NativeSubdivision, String>,
    pub join: fn(&WorldMesh, &Parts, &MeshSelection, u8, &AtomicBool) -> Result<(JoinCounts, Option<NativeSubdivision>), String>,
    pub extrusion_normal: fn(&Parts, &WorldMesh, Mat4, usize, Offsets<'_>) -> Result<Vec3, String>,
    pub extrude: fn(&Parts, &WorldMesh, Mat4, &MeshSelection, f32, Offsets<'_>, &AtomicBool) -> Preview,
    pub knife: fn(&Parts, &WorldMesh, Mat4, Vec3, Vec3, Offsets<'_>, &AtomicBool) -> Preview,
    pub inset: WidthEdit,
    pub bevel: WidthEdit,
    pub loop_cut: WidthEdit,
}

/// 场景与文件编辑器从同一个资源取得实现。后台作业只复制静态入口，仍由原任务槽管理取消和采用。
#[derive(Resource, Clone, Copy)]
pub struct MeshOperations {
    pub transform: fn(&Parts, &WorldMesh, &MeshSelection, Mat4, ElementTransform, &[f32], &AtomicBool)
        -> Result<(Vec<Vec<Vec3>>, Vec<NativePositionTransform>), String>,
    pub topology: &'static TopologyOperations,
    pub brush: &'static BrushOperations,
    pub check: fn(&WorldMesh, Option<SourceGeometry<'_>>, &AtomicBool) -> Result<Report, String>,
}
