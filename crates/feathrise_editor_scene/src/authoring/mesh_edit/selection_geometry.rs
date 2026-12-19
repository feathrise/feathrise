//! 选区、受影响顶点与世界支点来自同一工作网格快照。拾取、手柄及建模操作只消费完整结果。

use super::{
    geometry::selection_center,
    jobs::{IMMEDIATE_VERTICES, JobKind, Prepared},
    mesh_geometry::WorldMesh,
    resources::MeshEditState,
    selection::MeshSelection,
    types::{MeshEditAction, MeshElementKind, MoveConfirmation, MoveConstraint},
};
use crate::viewport::{modes::ViewportMode, placement_move::MoveCamera};
use bevy::prelude::*;
use std::sync::{Arc, Weak, atomic::{AtomicBool, Ordering}};

#[cfg(test)]
#[path = "selection_geometry_tests.rs"]
mod tests;

pub(super) struct SelectionGeometry {
    mesh: Weak<WorldMesh>,
    kind: MeshElementKind,
    elements: MeshSelection,
    uv_edges: bool,
    pub vertices: MeshSelection,
    pub origin: Option<Vec3>,
}

/// 选区换代前继续显示原画面。等待期间最多保留一个后续动作和它的原始指针起点。
pub(super) struct PendingSelection {
    before: MeshSelection,
    kind: MeshElementKind,
    pub action: Option<MeshEditAction>,
    pub transform: Option<SelectionTransform>,
}

#[derive(Clone, Copy)]
pub(super) struct SelectionTransform {
    pub mode: ViewportMode,
    pub camera: MoveCamera,
    pub cursor: Option<Vec2>,
    pub constraint: MoveConstraint,
    pub confirmation: Option<MoveConfirmation>,
}

impl SelectionTransform {
    pub fn new(mode: ViewportMode, camera: MoveCamera, cursor: Option<Vec2>) -> Self {
        Self { mode, camera, cursor, constraint: MoveConstraint::View, confirmation: None }
    }
}

impl WorldMesh {
    /// 沿用现有 64 顶点同步预算，按实际读取的边界角计费；单击一个高编号元素仍是局部计算。
    fn local_selection(&self, kind: MeshElementKind, indices: impl Iterator<Item = usize>) -> bool {
        let mut remaining = IMMEDIATE_VERTICES;
        for index in indices {
            let count = match kind {
                MeshElementKind::Vertex => 1,
                MeshElementKind::Edge => 2,
                MeshElementKind::Face => self.faces().get(index).map_or(1, |face| face.indices().len()),
            };
            let Some(left) = remaining.checked_sub(count) else { return false; };
            remaining = left;
        }
        true
    }
}

impl SelectionGeometry {
    fn matches(&self, mesh: &WorldMesh, kind: MeshElementKind, selected: &MeshSelection) -> bool {
        std::ptr::eq(self.mesh.as_ptr(), mesh) && self.kind == kind && self.elements.same_snapshot(selected)
    }

    fn build(mesh: &Arc<WorldMesh>, kind: MeshElementKind, elements: MeshSelection, uv_edges: bool) -> Self {
        // 标缝只改 UV 视图的几何边集，不能替换三维选面，也无需计算变换支点。
        let vertices = if uv_edges { MeshSelection::default() } else { mesh.selected_vertices(kind, &elements) };
        let origin = selection_center(&mesh.vertices, &vertices);
        Self { mesh: Arc::downgrade(mesh), kind, elements, vertices, origin, uv_edges }
    }
}

impl MeshEditState {
    pub(super) fn cached_origin(&self, mesh: &WorldMesh) -> Option<Vec3> {
        self.pivot.as_ref().filter(|cached| cached.matches(mesh, self.kind, &self.selected))?.origin
    }

    pub(super) fn selection_origin(&mut self, mesh: &Arc<WorldMesh>) -> Option<Vec3> {
        if self.selected.is_empty() { return None; }
        if !self.pivot.as_ref().is_some_and(|cache| cache.matches(mesh, self.kind, &self.selected))
            && mesh.local_selection(self.kind, self.selected.iter()) {
            self.pivot = Some(SelectionGeometry::build(mesh, self.kind, self.selected.clone(), false));
        }
        self.cached_origin(mesh)
    }

    pub(super) fn cancel_selection(&mut self) {
        if self.jobs.waiting() == Some(JobKind::SelectionGeometry) {
            self.jobs.cancel();
        }
        self.pending_selection = None;
    }

    /// 模式转换需要遍历目标元素，全选需要建立整个位集。两者都和支点一起在原单飞队列中处理。
    pub(super) fn change_selection(&mut self, mesh: &Arc<WorldMesh>, kind: MeshElementKind, all: bool) {
        if !all && self.kind == kind { return; }
        if !all && self.selected.is_empty() {
            self.pivot = None;
            self.set_selection_kind(kind);
            return;
        }
        self.prepare_selection(mesh, self.selected.clone(), kind, all);
    }

    fn set_selection_kind(&mut self, kind: MeshElementKind) {
        self.kind = kind;
        if !self.supports_tool(self.tool) { self.tool = ViewportMode::Move; }
    }

    /// 正常点选和等待来源校验的拟选区都使用这一入口；后者不能提前覆盖已确认选区。
    pub(super) fn ensure_selection(&mut self, mesh: &Arc<WorldMesh>, selected: &MeshSelection) -> bool {
        if self.pivot.as_ref().is_some_and(|cached| cached.matches(mesh, self.kind, selected)) { return true; }
        self.prepare_selection(mesh, selected.clone(), self.kind, false)
    }

    fn prepare_selection(&mut self, mesh: &Arc<WorldMesh>, selected: MeshSelection, kind: MeshElementKind, all: bool) -> bool {
        let old = self.kind;
        let projecting = kind != old && kind != MeshElementKind::Vertex;
        let local = (all || mesh.local_selection(old, selected.iter()))
            && (!(all || projecting) || mesh.local_selection(kind, 0..mesh.count(kind)));
        let mesh = Arc::clone(mesh);
        let uv_edges = all && kind == MeshElementKind::Edge && self.uv_expanded();
        let before = if uv_edges { self.surface.view.edges.clone() } else { selected.clone() };
        let work = move |cancel: &AtomicBool| {
            let check = || if cancel.load(Ordering::Acquire) { Err("选区已过期".to_owned()) } else { Ok(()) };
            check()?;
            let elements = if all { mesh.all(kind) } else { mesh.convert_selection(old, kind, &selected) };
            check()?;
            let geometry = SelectionGeometry::build(&mesh, kind, elements, uv_edges);
            check()?;
            Ok(geometry)
        };
        if local {
            let geometry = work(&AtomicBool::new(false)).expect("同步选区没有取消来源");
            self.adopt_selection(geometry);
            return true;
        }
        self.pending_selection = Some(PendingSelection { before, kind: old, action: None, transform: None });
        self.jobs.submit_async_cancellable(JobKind::SelectionGeometry, move |cancel| async move {
            work(&cancel).map(Prepared::SelectionGeometry)
        });
        false
    }

    fn adopt_selection(&mut self, geometry: SelectionGeometry) {
        if geometry.uv_edges {
            self.surface.view.edges = geometry.elements;
            return;
        }
        if !self.waiting_pick.as_ref().is_some_and(|pick| pick.proposed.same_snapshot(&geometry.elements)) {
            self.set_selection_kind(geometry.kind);
            self.selected = geometry.elements.clone();
        }
        self.pivot = Some(geometry);
    }

    pub(super) fn finish_selection(&mut self, mesh: &WorldMesh, result: Result<Prepared, String>)
        -> Result<PendingSelection, String> {
        let pending = self.pending_selection.take().ok_or("选区请求已取消")?;
        let Prepared::SelectionGeometry(geometry) = result? else { return Err("选区任务不匹配".into()); };
        let current = if geometry.uv_edges {
            if !self.uv_expanded() || self.surface.view.mode != super::UvMode::Edge {
                return Err("UV 选边已结束，已忽略过期选区".into());
            }
            &self.surface.view.edges
        } else {
            self.waiting_pick.as_ref().map_or(&self.selected, |pick| &pick.proposed)
        };
        if !std::ptr::eq(geometry.mesh.as_ptr(), mesh) || pending.kind != self.kind || !current.same_snapshot(&pending.before) {
            return Err("网格或选择已变化，已忽略过期选区".into());
        }
        self.adopt_selection(geometry);
        Ok(pending)
    }
}
