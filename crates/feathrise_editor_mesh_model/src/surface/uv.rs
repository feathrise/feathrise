//! UV 缓存复用和后台结果采纳共用一份源面角映射与请求身份。

use super::material::Graph;
use crate::{geometry::{NativeFaceSource, WorldMesh}, selection::MeshSelection, tools::UvMode};
use bevy::{math::DVec2, prelude::*};
use feathrise_editor_animation_model::data::AnimationDocument;
use std::sync::{Arc, Weak};

/// 诊断面号直接索引同一工作网格，供三维高亮、自动展开和 UV 窗口共用。
#[derive(Default)]
pub struct Report {
    pub overlap: MeshSelection,
    pub stretch: MeshSelection,
    pub collapsed: MeshSelection,
    pub missing: MeshSelection,
    pub peak: f64,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Projection {
    pub center: DVec2,
    pub scale: f64,
}

impl Projection {
    pub fn project(self, uv: Vec2) -> DVec2 {
        (uv.as_dvec2() - self.center) * self.scale + DVec2::splat(0.5)
    }
}

#[derive(Clone, Copy, PartialEq)]
pub struct Pick {
    pub start: Vec2,
    pub end: Vec2,
    pub extend: bool,
    pub mode: UvMode,
    pub ticket: u64,
}

pub struct Layout {
    pub uv: Vec<Option<Vec<Vec2>>>,
    pub fitted: Projection,
    pub islands: Vec<usize>,
    pub count: usize,
    pub edges: Vec<[usize; 3]>,
    pub seams: MeshSelection,
}

impl Layout {
    pub fn triangle(&self, source: &NativeFaceSource, projection: Projection) -> Option<[DVec2; 3]> {
        let uv = self.uv[source.primitive].as_ref()?;
        Some(source.corners.map(|corner| projection.project(uv[corner])))
    }
}

#[derive(Clone)]
pub struct Request {
    pub selected: MeshSelection,
    pub edges: MeshSelection,
    pub mode: UvMode,
    pub camera: Option<Projection>,
    pub offset: Vec2,
    pub marquee: Option<Rect>,
    pub pick: Option<Pick>,
    pub gesture: Option<u64>,
    pub size: usize,
    pub radius: f64,
    pub checking: bool,
    pub graph: Weak<Graph>,
}

impl Request {
    pub fn same_content(&self, other: &Self) -> bool {
        self.checking == other.checking && self.graph.ptr_eq(&other.graph)
    }

    fn same_context(&self, other: &Self) -> bool {
        self.same_content(other) && self.selected.same_snapshot(&other.selected)
            && self.edges.same_snapshot(&other.edges)
            && self.size == other.size && self.radius == other.radius && self.mode == other.mode
            && self.pick == other.pick && self.gesture == other.gesture
    }

    pub fn same(&self, other: &Self) -> bool {
        self.same_context(other) && self.camera == other.camera
            && self.offset == other.offset && self.marquee == other.marquee
    }

    // 单槽确保完成顺序单调。拖动较快时显示同一手势最近完成的位置，再渲染最新输入。
    // 框选、移动或手动视图结束后，旧预览和迟到的拾取均不得覆盖当前画面。
    pub fn can_display(&self, current: &Self) -> bool {
        if self.pick.is_some() { return self.same(current); }
        self.same_context(current) && self.camera.is_some() == current.camera.is_some()
            && self.marquee.is_some() == current.marquee.is_some()
            && (self.offset == Vec2::ZERO) == (current.offset == Vec2::ZERO)
    }
}

pub struct Frame {
    pub image: Image,
    pub layout: Option<Arc<Layout>>,
    pub report: Option<Arc<Report>>,
    pub rendered: Request,
}

/// 源文档只在后台借用。连续移动和缩放共享已确认的布局与诊断结果。
pub struct Source<'a> {
    pub node: usize,
    pub primitives: &'a [(Vec<Vec3>, Vec<u32>)],
    pub mesh: &'a WorldMesh,
    pub document: &'a AnimationDocument,
    pub layout: Option<Arc<Layout>>,
    pub existing: Option<Arc<Report>>,
}
