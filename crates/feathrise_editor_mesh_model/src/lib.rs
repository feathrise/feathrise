//! 共享网格快照和计算契约。文档适配、输入与结果采用由宿主的场景会话负责。

pub mod brush;
pub mod jobs;
pub mod overlay;
pub mod surface;
pub mod geometry;
pub mod gesture;
pub mod precision;
pub mod preview;
pub mod tools;
pub mod toolbar;
pub mod quality;
pub mod selection;
pub mod selection_geometry;
pub mod source;
pub mod topology;
mod operations;

pub use operations::*;
use std::sync::atomic::{AtomicBool, Ordering};

/// 原有 64 点路径经过定向测量，沿用该同步小预算；作者网格的容量由几何数据契约决定。
pub const IMMEDIATE_VERTICES: usize = 64;

pub fn check_cancel(cancel: &AtomicBool) -> Result<(), String> {
    if cancel.load(Ordering::Acquire) { Err("场景网格候选已取消".into()) }
    else { Ok(()) }
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum MeshElementKind {
    #[default]
    Vertex,
    Edge,
    Face,
}

impl MeshElementKind {
    pub fn label(self) -> &'static str {
        match self {
            Self::Vertex => "点",
            Self::Edge => "边",
            Self::Face => "面",
        }
    }
}

/// 点、边、面的增删和接合统一从当前选择生成候选，选择模式决定删除范围。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ShapeEdit {
    Mirror,
    Delete,
    Merge,
    MergeByDistance,
    Fill,
    Bridge,
    SubdivisionSurface,
    ShadeSmooth,
    RecalculateNormals,
    FlipNormals,
    Retopologize,
    RotateEdge,
}

impl ShapeEdit {
    /// 菜单、快捷键和后台计算共用前置条件，环是否完整由后台按真实拓扑检查。
    pub fn unavailable(self, kind: MeshElementKind, count: usize) -> Option<&'static str> {
        use MeshElementKind::*;
        match self {
            Self::FlipNormals if kind != Face || count == 0 => Some("请在面模式选择要翻转法线的面"),
            Self::Retopologize if kind != Face || count == 0 => Some("请在面模式选择要重新布线的区域"),
            Self::RotateEdge if kind != Edge || count == 0 => Some("请在边模式选择相邻三角形之间的共边"),
            Self::Delete if count == 0 => Some("请先选择要删除的点、边或面"),
            Self::Mirror if kind != Face || count == 0 => Some("请在面模式选择要镜像的一侧"),
            Self::Merge | Self::MergeByDistance if kind != Vertex || count < 2 =>
                Some("请在点模式选择至少两个顶点"),
            Self::Fill if kind == Face || count < 3 => Some("请选择开口边界上的一圈边或顶点"),
            Self::Bridge if kind == Face || count < 6 => Some("请选择两个开口边环的边或顶点"),
            _ => None,
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::Mirror => "镜像复制 X",
            Self::Delete => "删除所选",
            Self::Merge => "合并到中心",
            Self::MergeByDistance => "按距离合并",
            Self::Fill => "填充面",
            Self::Bridge => "桥接边环",
            Self::SubdivisionSurface => "细分曲面",
            Self::ShadeSmooth => "平滑着色",
            Self::RecalculateNormals => "重算法线",
            Self::FlipNormals => "翻转法线",
            Self::Retopologize => "重拓扑",
            Self::RotateEdge => "翻转共边",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct JoinCounts {
    pub triangles: usize,
    pub quads: usize,
}

/// 统一操作参数可表达的范围；可用刀数最终由当前对象的真实顶点和面容量决定。
pub const MAX_SUBDIVISION_CUTS: u8 = 100;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum SubdivisionCorner {
    InnerVertex,
    Path,
    #[default]
    StraightCut,
    Fan,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct SubdivisionOptions {
    pub cuts: u8,
    pub corner: SubdivisionCorner,
    pub create_ngons: bool,
}

impl Default for SubdivisionOptions {
    fn default() -> Self {
        Self { cuts: 1, corner: SubdivisionCorner::StraightCut, create_ngons: true }
    }
}
