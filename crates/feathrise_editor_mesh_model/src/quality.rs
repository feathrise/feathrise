//! 检查结果保留原工作网格的编号，工具栏和视口可直接显示并选择异常元素。
use crate::{MeshElementKind, selection::MeshSelection};
use bevy::math::Vec3;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Issue {
    Boundary, NonManifold, Degenerate, Duplicate, Loose, Winding, Inward, Normals,
}

impl Issue {
    pub const ALL: [Self; 8] = [Self::Boundary, Self::NonManifold, Self::Degenerate, Self::Duplicate,
        Self::Loose, Self::Winding, Self::Inward, Self::Normals];

    pub fn label(self) -> &'static str {
        match self {
            Self::Boundary => "开放边界",
            Self::NonManifold => "非流形边",
            Self::Degenerate => "退化三角",
            Self::Duplicate => "重复面",
            Self::Loose => "孤立点",
            Self::Winding => "绕序冲突",
            Self::Inward => "朝内面",
            Self::Normals => "异常法线",
        }
    }
}

#[derive(Default)]
pub struct Report {
    locations: [MeshSelection; Issue::ALL.len()],
    degenerate: usize,
}

impl Report {
    pub fn selection(&self, issue: Issue) -> (MeshElementKind, &MeshSelection) {
        let kind = match issue {
            Issue::Boundary | Issue::NonManifold => MeshElementKind::Edge,
            Issue::Degenerate | Issue::Loose | Issue::Normals => MeshElementKind::Vertex,
            Issue::Duplicate | Issue::Winding | Issue::Inward => MeshElementKind::Face,
        };
        (kind, &self.locations[issue as usize])
    }

    pub fn count(&self, issue: Issue) -> usize {
        if issue == Issue::Degenerate { self.degenerate } else { self.locations[issue as usize].len() }
    }

    pub fn add_degenerate(&mut self) { self.degenerate += 1; }

    pub fn mark(&mut self, issue: Issue, index: usize) { self.locations[issue as usize].insert(index); }
}

/// 诊断只借用原图元、形态偏移和坏法线编号，不跨工作线程传递场景来源。
pub struct SourceGeometry<'a> {
    pub primitives: &'a [(Vec<Vec3>, Vec<u32>)],
    pub offsets: Option<&'a [Option<Vec<Vec3>>]>,
    pub bad_normals: &'a [(usize, usize)],
}
