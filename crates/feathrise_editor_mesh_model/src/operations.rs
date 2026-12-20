//! 单个后台请求只借用一次工作网格和图元，不将编辑状态或文档生命周期交给算法库。
use crate::{
    JoinCounts, MeshElementKind, ShapeEdit, SubdivisionOptions, brush::BrushOperations,
    geometry::WorldMesh, quality::{Report, SourceGeometry}, selection::MeshSelection,
    topology::NativeSubdivision,
};
use bevy::prelude::{Mat3, Mat4, Resource, Vec3};
use std::sync::atomic::AtomicBool;

use std::sync::Arc;
use feathrise_editor_animation_model::data::PrimitivePositionTransform;

/// 按原图元身份冻结位置和拓扑，供场景、独立 GLB 使用同一原生网格事务。
#[derive(Clone)]
pub struct SourcePrimitivePositionEdit {
    pub primitive: usize,
    pub expected_positions: Arc<[Vec3]>,
    pub expected_indices: Arc<[u32]>,
    pub positions: Arc<[Vec3]>,
    pub local_linear: Mat3,
    pub affected: Arc<[u32]>,
    pub mirrored: Arc<[u32]>,
    pub weighted: Arc<[(u32, Mat3)]>,
}

impl SourcePrimitivePositionEdit {
    /// 预览和写入必须以同一组局部变换更新法线、切线和形态偏移。
    pub fn transform(&self) -> PrimitivePositionTransform<'_> {
        PrimitivePositionTransform {
            primitive: self.primitive, local_linear: self.local_linear,
            affected: &self.affected, mirrored: &self.mirrored, weighted: &self.weighted,
        }
    }
}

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
    pub surface: &'static crate::surface::SurfaceOperations,
    pub markers: crate::overlay::BuildMarkers,
    pub draw: crate::overlay::DrawOverlay,
    pub brush_cursor: crate::overlay::DrawBrushCursor,
    pub toolbar: &'static crate::toolbar::Toolbar,
    pub input: &'static crate::gesture::InputOperations,
    pub preview: fn(&crate::preview::PreviewSource<'_>, &crate::gesture::Gesture, &WorldMesh, MeshElementKind,
        bevy::math::Vec2, bool, &AtomicBool) -> Result<crate::preview::PreviewChange, String>,
    pub transform: fn(&Parts, &WorldMesh, &MeshSelection, Mat4, ElementTransform, &[f32], &AtomicBool)
        -> Result<(Vec<Vec<Vec3>>, Vec<NativePositionTransform>), String>,
    pub topology: &'static TopologyOperations,
    pub brush: &'static BrushOperations,
    pub check: fn(&WorldMesh, Option<SourceGeometry<'_>>, &AtomicBool) -> Result<Report, String>,
}
