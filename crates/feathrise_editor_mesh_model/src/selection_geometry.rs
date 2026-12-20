//! 选区几何、排队点击与手势共用同一网格快照，场景只在来源仍有效时采用。
use crate::{MeshElementKind, geometry::WorldMesh, gesture::{Gesture, SelectionTransform}, selection::MeshSelection, tools::MeshEditAction};
use bevy::prelude::{Vec2, Vec3};
use feathrise_editor_animation_model::gizmo::handles::MoveCamera;
use feathrise_editor_core::viewport::ViewportMode;
use std::{collections::VecDeque, sync::{Arc, Weak, atomic::AtomicBool}};

pub struct SelectionGeometry {
    mesh: Weak<WorldMesh>,
    pub kind: MeshElementKind,
    pub elements: MeshSelection,
    pub uv_edges: bool,
    pub vertices: MeshSelection,
    pub origin: Option<Vec3>,
}

/// 三维与 UV 的替换选择可以覆盖旧请求，Shift 增减必须按输入顺序消费，重复点选也不能合并。
/// 三维取出下一笔接续当前选区，UV 保留队首供预览绘制。都只保存输入，不复制网格或启动并发任务。
pub struct PickSequence<T>(VecDeque<T>);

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
pub enum SelectionInput {
    Elements(MeshElementKind),
    Box(MoveCamera),
}

/// 选区换代前继续显示原画面。等待期间最多保留一个后续动作和它的原始指针起点。
pub struct PendingSelection {
    before: MeshSelection,
    kind: MeshElementKind,
    input: SelectionInput,
    pick: Option<(MoveCamera, ViewportMode)>,
    clicks: PickSequence<Vec2>,
    pub action: Option<MeshEditAction>,
    pub transform: Option<SelectionTransform>,
}

impl PendingSelection {
    pub fn new(before: MeshSelection, kind: MeshElementKind, input: SelectionInput, pick: Option<(MoveCamera, ViewportMode)>) -> Self {
        Self { before, kind, input, pick, clicks: PickSequence::default(), action: None, transform: None }
    }

    pub fn accepts(&self, result: &SelectionGeometry, mesh: &WorldMesh, kind: MeshElementKind, selected: &MeshSelection) -> bool {
        std::ptr::eq(result.mesh.as_ptr(), mesh) && self.kind == kind && selected.same_snapshot(&self.before)
    }

    pub fn pick_camera(&self) -> Option<MoveCamera> { self.pick.map(|(camera, _)| camera) }

    pub fn next_click(&mut self) -> Option<Vec2> { self.clicks.pop() }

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

impl SelectionGeometry {
    /// 边界直接采用已经量化的预览网格。纯变换保留顶点编号，复用手势的顶点集和实际落点。
    pub fn from_transform(mesh: &Arc<WorldMesh>, kind: MeshElementKind, gesture: &Gesture, origin: Option<Vec3>) -> Option<Self> {
        if gesture.topology.is_some() { return None; }
        let origin = origin?;
        Some(Self {
            mesh: Arc::downgrade(mesh), kind, elements: gesture.selected_elements.clone(),
            vertices: gesture.selected_vertices.clone(), origin: Some(origin), uv_edges: false,
        })
    }

    pub fn matches(&self, mesh: &WorldMesh, kind: MeshElementKind, selected: &MeshSelection) -> bool {
        std::ptr::eq(self.mesh.as_ptr(), mesh) && self.kind == kind && self.elements.same_snapshot(selected)
    }

    pub fn build(mesh: &Arc<WorldMesh>, kind: MeshElementKind, elements: MeshSelection, uv_edges: bool,
        cancel: &AtomicBool) -> Result<Self, String> {
        // 标缝只改 UV 视图的几何边集，不能替换三维选面，也无需计算变换支点。
        let vertices = if uv_edges { MeshSelection::default() } else {
            mesh.selected_vertices_checked(kind, &elements, cancel)?
        };
        let origin = selection_center_checked(&mesh.vertices, &vertices, cancel)?;
        Ok(Self { mesh: Arc::downgrade(mesh), kind, elements, vertices, origin, uv_edges })
    }
}

pub fn selection_center_checked(vertices: &[Vec3], selected: &MeshSelection, cancel: &AtomicBool)
    -> Result<Option<Vec3>, String> {
    let mut sum = bevy::math::DVec3::ZERO;
    for index in selected.iter() {
        crate::check_cancel(cancel)?;
        let Some(vertex) = vertices.get(index) else { return Ok(None); };
        sum += vertex.as_dvec3();
    }
    Ok((!selected.is_empty()).then(|| (sum / selected.len() as f64).as_vec3()))
}
