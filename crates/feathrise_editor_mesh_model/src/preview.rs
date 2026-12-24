//! 一次手势的只读来源和结果，位置与拓扑都保留原图元身份。
use crate::{NativePositionTransform, SourcePrimitivePositionEdit, quality::SourceGeometry, topology::NativeSubdivision};
use bevy::math::{Vec3, Mat4};

/// 连续雕刻才读取上一笔已采用的位置，其余工具总是从按下时的几何重新求值。
pub struct PreviewSource<'a> {
    pub geometry: SourceGeometry<'a>,
    pub world: Mat4,
    pub previous: Option<&'a [SourcePrimitivePositionEdit]>,
}

pub enum PreviewChange {
    Unchanged,
    KeepPrevious,
    /// 命中点随同一次求值返回，轴约束下它与实际移动后的支点可以不同。
    Positions(Vec<Vec<Vec3>>, Vec<NativePositionTransform>, Option<Vec3>),
    Topology(NativeSubdivision),
}
