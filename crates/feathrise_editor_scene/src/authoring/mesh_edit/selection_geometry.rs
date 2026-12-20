//! 选区、受影响顶点与世界支点来自同一工作网格快照。拾取、手柄及建模操作只消费完整结果。

use super::{
    geometry::selection_center_checked,
    jobs::{IMMEDIATE_VERTICES, JobKind, Prepared},
    mesh_geometry::WorldMesh,
    resources::MeshEditState,
    selection::MeshSelection,
    types::{ElementMove, MeshEditAction, MeshElementKind, MoveConfirmation, MoveConstraint},
};
use crate::viewport::{modes::ViewportMode, placement_move::MoveCamera};
use bevy::prelude::*;
use std::{collections::VecDeque, sync::{Arc, Weak, atomic::AtomicBool}};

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

/// 三维与 UV 的替换选择可以覆盖旧请求，Shift 增减必须按输入顺序消费，重复点选也不能合并。
/// 三维取出下一笔接续当前选区，UV 保留队首供预览绘制。都只保存输入，不复制网格或启动并发任务。
pub(super) struct PickSequence<T>(VecDeque<T>);

impl<T> Default for PickSequence<T> {
    fn default() -> Self { Self(VecDeque::new()) }
}

impl<T: Copy> PickSequence<T> {
    pub fn push(&mut self, input: T, extend: bool) {
        if !extend { self.0.clear(); }
        self.0.push_back(input);
    }

    pub fn current(&self) -> Option<T> { self.0.front().copied() }

    fn pop(&mut self) -> Option<T> { self.0.pop_front() }

    pub fn advance(&mut self) -> Option<T> {
        self.pop();
        self.current()
    }
}

/// 框选按释放时的视图核验。全选、类型转换和环选只依赖几何，记录结果类型以区分切换模式。
pub(super) enum SelectionInput {
    Elements(MeshElementKind),
    Box(MoveCamera),
}

/// 选区换代前继续显示原画面。等待期间最多保留一个后续动作和它的原始指针起点。
pub(super) struct PendingSelection {
    before: MeshSelection,
    kind: MeshElementKind,
    input: SelectionInput,
    pick: Option<(MoveCamera, ViewportMode)>,
    clicks: PickSequence<Vec2>,
    pub action: Option<MeshEditAction>,
    pub transform: Option<SelectionTransform>,
}

impl PendingSelection {
    pub fn boxed(&self) -> bool { matches!(self.input, SelectionInput::Box(_)) }

    pub fn matches_view(&self, camera: MoveCamera, tool: ViewportMode) -> bool {
        !matches!(self.input, SelectionInput::Box(view) if view != camera)
            && self.pick.is_none_or(|expected| expected == (camera, tool))
    }

    pub fn extend_pick(&mut self, camera: MoveCamera, tool: ViewportMode, cursor: Vec2) -> bool {
        // 同类选区上的 Shift 必须在框选、环选或上一笔点选之后执行。跨类型的点击仍以当前可见模式为准。
        if matches!(self.input, SelectionInput::Elements(next) if next != self.kind) { return false; }
        self.pick.get_or_insert((camera, tool));
        self.clicks.push(cursor, true);
        true
    }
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
    pub(super) fn local_selection(&self, kind: MeshElementKind, indices: impl Iterator<Item = usize>) -> bool {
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
    /// 边界直接采用已经量化的预览网格。纯变换保留顶点编号，复用手势的顶点集和实际落点。
    pub(super) fn from_transform(mesh: &Arc<WorldMesh>, kind: MeshElementKind, movement: &ElementMove) -> Option<Self> {
        if movement.topology.is_some() { return None; }
        let origin = movement.visual_origin?;
        Some(Self {
            mesh: Arc::downgrade(mesh), kind, elements: movement.selected_elements.clone(),
            vertices: movement.selected_vertices.clone(), origin: Some(origin), uv_edges: false,
        })
    }

    fn matches(&self, mesh: &WorldMesh, kind: MeshElementKind, selected: &MeshSelection) -> bool {
        std::ptr::eq(self.mesh.as_ptr(), mesh) && self.kind == kind && self.elements.same_snapshot(selected)
    }

    pub(super) fn build(mesh: &Arc<WorldMesh>, kind: MeshElementKind, elements: MeshSelection, uv_edges: bool,
        cancel: &AtomicBool) -> Result<Self, String> {
        // 标缝只改 UV 视图的几何边集，不能替换三维选面，也无需计算变换支点。
        let vertices = if uv_edges { MeshSelection::default() } else {
            mesh.selected_vertices_checked(kind, &elements, cancel)?
        };
        let origin = selection_center_checked(&mesh.vertices, &vertices, cancel)?;
        Ok(Self { mesh: Arc::downgrade(mesh), kind, elements, vertices, origin, uv_edges })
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
    pub(super) fn select_at(&mut self, mesh: &Arc<WorldMesh>, camera: MoveCamera, cursor: Vec2, shift: bool) {
        let proposed = self.waiting_pick.as_ref().map_or(&self.selected, |pick| &pick.proposed).clone();
        self.pending_selection = Some(PendingSelection {
            kind: self.kind, before: proposed.clone(), input: SelectionInput::Elements(self.kind),
            pick: Some((camera, self.tool)), clicks: default(), action: None, transform: None,
        });
        self.submit_pick(mesh, camera, cursor, shift, proposed);
    }

    fn submit_pick(&mut self, mesh: &Arc<WorldMesh>, camera: MoveCamera, cursor: Vec2, shift: bool,
        mut proposed: MeshSelection) {
        let kind = self.kind;
        let mesh = mesh.clone();
        self.jobs.submit(JobKind::SelectionGeometry, move |cancel| {
            let hit = mesh.pick_checked(kind, camera, cursor, Some(cancel));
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
        self.pending_selection = Some(PendingSelection {
            before, kind: self.kind, input, pick: None, clicks: default(), action: None, transform: None,
        });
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

    pub(super) fn finish_selection(&mut self, mesh: &Arc<WorldMesh>, result: Result<Prepared, String>, waiting: bool)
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
        if !std::ptr::eq(geometry.mesh.as_ptr(), mesh.as_ref()) || pending.kind != self.kind || !current.same_snapshot(&pending.before) {
            return Err("网格或选择已变化，已忽略过期选区".into());
        }
        if let Some((camera, _)) = pending.pick {
            // 仅将中间结果交给下一次拾取。Esc、换代和失焦仍能完整撤销整条未完成的输入。
            if let Some(cursor) = pending.clicks.pop() {
                self.pending_selection = Some(pending);
                self.submit_pick(mesh, camera, cursor, true, geometry.elements);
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
