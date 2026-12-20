//! 选区、受影响顶点与世界支点来自同一工作网格快照。拾取、手柄及建模操作只消费完整结果。

use super::{
    jobs::{JobKind, Prepared},
    mesh_geometry::WorldMesh,
    resources::MeshEditState,
    selection::MeshSelection,
    types::MeshElementKind,
};
use crate::viewport::{modes::ViewportMode, placement_move::MoveCamera};
use bevy::prelude::*;
use std::sync::{Arc, atomic::AtomicBool};
pub(super) use feathrise_editor_mesh_model::{gesture::{PickElement, SelectionTransform},
    selection_geometry::{PendingSelection, PickSequence, SelectionGeometry, SelectionInput}};

#[cfg(test)]
#[path = "selection_geometry_tests.rs"]
mod tests;

impl MeshEditState {
    pub(super) fn cached_origin(&self, mesh: &WorldMesh) -> Option<Vec3> {
        self.pivot.as_ref().filter(|cached| cached.matches(mesh, self.kind, &self.selected))?.origin
    }

    pub(super) fn selection_origin(&mut self, mesh: &Arc<WorldMesh>) -> Option<Vec3> {
        if self.selected.is_empty() { return None; }
        if !self.pivot.as_ref().is_some_and(|cache| cache.matches(mesh, self.kind, &self.selected))
            && mesh.local_selection(self.kind, self.selected.iter()) {
            self.pivot = Some(SelectionGeometry::build(mesh, self.kind, self.selected.clone(), false,
                &AtomicBool::new(false)).expect("同步选区没有取消来源"));
        }
        self.cached_origin(mesh)
    }

    pub(super) fn cancel_selection(&mut self) {
        if self.jobs.waiting() == Some(JobKind::SelectionGeometry) {
            self.jobs.cancel();
        }
        self.pending_selection = None;
    }

    pub(super) fn defer_pick(&mut self, mesh: &Arc<WorldMesh>, camera: MoveCamera, proposed: MeshSelection) {
        self.waiting_pick = Some(super::types::WaitingSourcePick {
            mesh: Arc::clone(mesh), original: self.selected.clone(), proposed,
            kind: self.kind, tool: self.tool, camera,
            #[cfg(feature = "validation")]
            serial: self.validation_pick_press_serial,
        });
    }

    /// 精确拾取和支点共用选区任务。点击后移动鼠标不改变按下点，后续变换沿用等待中的起点。
    pub(super) fn select_at(&mut self, pick: PickElement, mesh: &Arc<WorldMesh>, camera: MoveCamera, cursor: Vec2, shift: bool) {
        let proposed = self.waiting_pick.as_ref().map_or(&self.selected, |pick| &pick.proposed).clone();
        self.pending_selection = Some(PendingSelection::new(proposed.clone(), self.kind,
            SelectionInput::Elements(self.kind), Some((camera, self.tool))));
        self.submit_pick(pick, mesh, camera, cursor, shift, proposed);
    }

    fn submit_pick(&mut self, pick: PickElement, mesh: &Arc<WorldMesh>, camera: MoveCamera, cursor: Vec2, shift: bool,
        mut proposed: MeshSelection) {
        let kind = self.kind;
        let mesh = mesh.clone();
        self.jobs.submit(JobKind::SelectionGeometry, move |cancel| {
            let hit = pick(&mesh, kind, *camera, cursor, Some(cancel));
            super::jobs::check_cancel(cancel)?;
            proposed.pick(hit, shift);
            SelectionGeometry::build(&mesh, kind, proposed, false, cancel).map(Prepared::SelectionGeometry)
        });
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

    pub(super) fn set_selection_kind(&mut self, kind: MeshElementKind) {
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
        self.resolve_selection(before, SelectionInput::Elements(kind), local, move |cancel| {
            let elements = if all { MeshSelection::all_checked(mesh.count(kind), cancel)? } else {
                mesh.convert_selection(old, kind, &selected, cancel)?
            };
            SelectionGeometry::build(&mesh, kind, elements, uv_edges, cancel)
        })
    }

    /// 选区与手柄支点必须一起发布。后台计算同样保留下一笔操作及确认，不因网格大小吞掉快捷键。
    pub(super) fn resolve_selection(&mut self, before: MeshSelection, input: SelectionInput, local: bool,
        work: impl FnOnce(&AtomicBool) -> Result<SelectionGeometry, String> + Send + Sync + 'static) -> bool {
        if local {
            let geometry = work(&AtomicBool::new(false)).expect("同步选区没有取消来源");
            self.adopt_selection(geometry);
            return true;
        }
        self.pending_selection = Some(PendingSelection::new(before, self.kind, input, None));
        self.jobs.submit(JobKind::SelectionGeometry, move |cancel| work(cancel).map(Prepared::SelectionGeometry));
        false
    }

    pub(super) fn adopt_selection(&mut self, geometry: SelectionGeometry) {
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

    pub(super) fn finish_selection(&mut self, pick: PickElement, mesh: &Arc<WorldMesh>, result: Result<Prepared, String>, waiting: bool)
        -> Result<Option<PendingSelection>, String> {
        let mut pending = self.pending_selection.take().ok_or("选区请求已取消")?;
        let Prepared::SelectionGeometry(geometry) = result? else { return Err("选区任务不匹配".into()); };
        let current = if geometry.uv_edges {
            if !self.uv_expanded() || self.surface.view.mode != super::UvMode::Edge {
                return Err("UV 选边已结束，已忽略过期选区".into());
            }
            &self.surface.view.edges
        } else {
            self.waiting_pick.as_ref().map_or(&self.selected, |pick| &pick.proposed)
        };
        if !pending.accepts(&geometry, mesh, self.kind, current) {
            return Err("网格或选择已变化，已忽略过期选区".into());
        }
        if let Some(camera) = pending.pick_camera() {
            // 仅将中间结果交给下一次拾取。Esc、换代和失焦仍能完整撤销整条未完成的输入。
            if let Some(cursor) = pending.next_click() {
                self.pending_selection = Some(pending);
                self.submit_pick(pick, mesh, camera, cursor, true, geometry.elements);
                return Ok(None);
            }
            if waiting {
                self.defer_pick(mesh, camera, geometry.elements.clone());
            }
            #[cfg(feature = "validation")]
            if !waiting {
                self.validation_pick_press_handled = self.validation_pick_press_serial;
            }
        }
        self.adopt_selection(geometry);
        Ok(Some(pending))
    }
}
