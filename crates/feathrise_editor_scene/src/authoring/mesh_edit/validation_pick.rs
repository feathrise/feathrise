//! 大网格验收的有界目标发现；最终选择仍由真实窗口交给公共拾取器。

use super::{mesh_geometry::WorldMesh, resources::MeshEditState, selection::MeshSelection, types::MeshElementKind};
use bevy::{prelude::*, tasks::{AsyncComputeTaskPool, Task, TaskPool, futures::check_ready}};
use crate::viewport::{modes::ViewportMode, placement_move::MoveCamera};
use std::{ops::Range, sync::Arc};

const CANDIDATES_PER_FRAME: usize = 4;

/// 源角到工作顶点的反向关系只在后台构建，避免每个候选都扫描整份源顶点。
struct ReverseVertices {
    offsets: Vec<usize>,
    sources: Vec<usize>,
    step: usize,
}

impl ReverseVertices {
    fn build(mesh: &WorldMesh, kind: MeshElementKind) -> Result<Self, String> {
        let source = mesh.source_vertices();
        let slots = mesh.vertices.len().checked_add(1).ok_or("验收顶点数量溢出")?;
        let mut offsets = Vec::new();
        offsets.try_reserve_exact(slots).map_err(|error| error.to_string())?;
        offsets.resize(slots, 0_usize);
        for &vertex in source {
            let count = offsets.get_mut(vertex.checked_add(1).ok_or("工作顶点索引溢出")?)
                .ok_or("源角引用了不存在的工作顶点")?;
            *count = count.checked_add(1).ok_or("源角数量溢出")?;
        }
        for index in 1..offsets.len() {
            offsets[index] = offsets[index].checked_add(offsets[index - 1]).ok_or("源角数量溢出")?;
        }
        let mut cursor = Vec::new();
        cursor.try_reserve_exact(offsets.len()).map_err(|error| error.to_string())?;
        cursor.extend_from_slice(&offsets);
        let mut sources = Vec::new();
        sources.try_reserve_exact(source.len()).map_err(|error| error.to_string())?;
        sources.resize(source.len(), 0);
        for (index, &vertex) in source.iter().enumerate() {
            sources[cursor[vertex]] = index;
            cursor[vertex] += 1;
        }
        // 互质步长在后台确定；分帧搜索会遍历全部元素，但先分散探查可见区域。
        let count = mesh.count(kind);
        let mut step = ((count as u128 * 61_803_398) / 100_000_000) as usize;
        step = step.max(1);
        let gcd = |mut a: usize, mut b: usize| {
            while b != 0 { (a, b) = (b, a % b); }
            a
        };
        while count > 1 && gcd(count, step) != 1 { step += 1; }
        Ok(Self { offsets, sources, step })
    }

    fn sources(&self, vertex: usize) -> Option<&[usize]> {
        self.sources.get(*self.offsets.get(vertex)?..*self.offsets.get(vertex.checked_add(1)?)?)
    }
}

enum Stage {
    Index(Task<Result<ReverseVertices, String>>),
    Search(ReverseVertices),
    Gather { index: usize, cursor: Vec2, task: Task<Result<Vec<usize>, String>> },
    Done,
}

pub(crate) enum PickProgress {
    Waiting,
    Found { index: usize, cursor: Vec2, affected: Vec<usize> },
}

/// 输入身份和几何快照在每次推进时都须仍属于同一工作台。
pub(crate) struct ValidationPickScan {
    pick: feathrise_editor_mesh_model::gesture::PickElement,
    mesh: Arc<WorldMesh>,
    camera: MoveCamera,
    viewport_center: Vec2,
    viewport_size: Vec2,
    kind: MeshElementKind,
    tool: ViewportMode,
    selection: MeshSelection,
    range: Option<Range<usize>>,
    unsampled: bool,
    next: usize,
    checked: usize,
    stage: Stage,
}

impl ValidationPickScan {
    pub(crate) fn new(pick: feathrise_editor_mesh_model::gesture::PickElement, state: &MeshEditState, camera: MoveCamera, viewport_center: Vec2, viewport_size: Vec2,
        range: Option<Range<usize>>, unsampled: bool) -> Option<Self> {
        if !viewport_center.is_finite() || !viewport_size.is_finite() || viewport_size.min_element() <= 0.0 {
            return None;
        }
        let mesh = Arc::clone(state.world_mesh.as_ref()?);
        let source_len = mesh.source_vertices().len();
        if range.as_ref().is_some_and(|range| range.is_empty() || range.end > source_len) { return None; }
        let frozen = Arc::clone(&mesh);
        let kind = state.kind;
        let task = AsyncComputeTaskPool::get_or_init(TaskPool::new)
            .spawn(async move { ReverseVertices::build(&frozen, kind) });
        Some(Self { pick, mesh, camera, viewport_center, viewport_size, kind: state.kind, tool: state.tool, selection: state.selected.clone(),
            range, unsampled, next: 0, checked: 0, stage: Stage::Index(task) })
    }

    pub(crate) fn advance(&mut self, state: &MeshEditState, camera: MoveCamera, viewport_center: Vec2,
        viewport_size: Vec2) -> Result<PickProgress, String> {
        if state.kind != self.kind || state.tool != self.tool || !state.selected.same_snapshot(&self.selection)
            || camera != self.camera || viewport_center != self.viewport_center || viewport_size != self.viewport_size
            || state.world_mesh.as_ref().is_none_or(|mesh| !Arc::ptr_eq(mesh, &self.mesh)) {
            return Err("验收目标、网格或相机已变化".into());
        }
        if let Stage::Index(task) = &mut self.stage {
            let Some(result) = check_ready(task) else { return Ok(PickProgress::Waiting); };
            self.stage = Stage::Search(result?);
        }
        if let Stage::Gather { index, cursor, task } = &mut self.stage {
            let Some(result) = check_ready(task) else { return Ok(PickProgress::Waiting); };
            let result = PickProgress::Found { index: *index, cursor: *cursor, affected: result? };
            self.stage = Stage::Done;
            return Ok(result);
        }
        let Stage::Search(reverse) = &self.stage else { return Err("验收目标扫描已经结束".into()); };
        let count = self.mesh.count(self.kind);
        let stride = match self.kind {
            MeshElementKind::Vertex => count.div_ceil(512).max(1),
            MeshElementKind::Edge => count.div_ceil(1024).max(1),
            MeshElementKind::Face => 1,
        };
        if self.unsampled && stride == 1 { return Err("当前拓扑没有未抽样的目标元素".into()); }
        let mut chosen = None;
        for _ in 0..CANDIDATES_PER_FRAME {
            let index = self.next;
            if self.checked >= count { return Err("没有找到可被视口拾取的目标元素".into()); }
            self.checked += 1;
            self.next = if index >= count - reverse.step { index - (count - reverse.step) } else { index + reverse.step };
            let Some(point) = self.mesh.visible_representative(self.kind, index, *camera) else { continue; };
            let Some(projected) = camera.project(point).filter(|screen| screen.abs().max_element() < 0.48) else { continue; };
            // 真窗口把光标取整到物理像素；密集网格必须验证取整后的实际命中。
            let pixel = (viewport_center + projected * viewport_size).round();
            let screen = (pixel - viewport_center) / viewport_size;
            let Some(actual) = (self.pick)(&self.mesh, self.kind, *camera, screen, None) else { continue; };
            if (self.unsampled && actual % stride == 0)
                || (self.unsampled || self.kind == MeshElementKind::Vertex) && self.selection.contains(actual) { continue; }
            let vertices: Vec<usize> = match self.kind {
                MeshElementKind::Vertex => vec![actual],
                MeshElementKind::Edge => self.mesh.edges()[actual].to_vec(),
                // 验收按实际工作面追踪所有源角，含跨图元分配过材质的四边面。
                MeshElementKind::Face => self.mesh.faces()[actual].indices().iter().map(|&index| index as usize).collect(),
            };
            let mut total = 0_usize;
            let mut valid = true;
            for vertex in &vertices {
                let Some(sources) = reverse.sources(*vertex) else { valid = false; break; };
                if self.range.as_ref().is_some_and(|range| sources.first().is_some_and(|first| *first < range.start)
                    || sources.last().is_some_and(|last| *last >= range.end)) { valid = false; break; }
                total = total.checked_add(sources.len()).ok_or("验收选区大小溢出")?;
            }
            if valid && total > 0 && total < reverse.sources.len() {
                chosen = Some((actual, screen, vertices, total));
                break;
            }
        }
        let Some((index, cursor, vertices, total)) = chosen else { return Ok(PickProgress::Waiting); };
        let Stage::Search(reverse) = std::mem::replace(&mut self.stage, Stage::Done) else { unreachable!() };
        let task = AsyncComputeTaskPool::get_or_init(TaskPool::new).spawn(async move {
            let mut affected = Vec::new();
            affected.try_reserve_exact(total).map_err(|error| error.to_string())?;
            for vertex in vertices { affected.extend_from_slice(reverse.sources(vertex).ok_or("工作顶点已失效")?); }
            affected.sort_unstable();
            Ok(affected)
        }); // 反向索引及其大缓冲随任务在后台释放。
        self.stage = Stage::Gather { index, cursor, task };
        Ok(PickProgress::Waiting)
    }

    /// 扫描取消或完成后把大索引和任务交给现有后台回收器。
    pub(crate) fn retire(self, retirement: &mut crate::authoring::AuthoringRetirement) {
        retirement.push(self);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::authoring::mesh_edit::mesh_geometry::native_world_mesh;
    use crate::resources::{SceneEditorState, SceneEditorViewportState};

    fn fixture() -> (MeshEditState, MoveCamera) {
        let points = vec![Vec3::new(-1.0, -1.0, 0.0), Vec3::new(1.0, -1.0, 0.0),
            Vec3::new(1.0, 1.0, 0.0), Vec3::new(-1.0, 1.0, 0.0)];
        let mesh = native_world_mesh(&[(points, vec![0, 1, 2, 0, 2, 3])], Mat4::IDENTITY).unwrap();
        let mut state = MeshEditState::default();
        state.world_mesh = Some(Arc::new(mesh));
        let viewport = SceneEditorViewportState { _image: default(), camera: Entity::PLACEHOLDER,
            center: Vec3::ZERO, scene_center: Vec3::ZERO, scene_half_extents: Vec3::splat(10.0),
            extent: 8.0, yaw: 0.0, pitch: 0.0, framed_scene_id: None, render_size: UVec2::new(800, 600) };
        let camera = crate::viewport::placement_move::scene_move_camera(&SceneEditorState { orthographic: true, ..default() }, &viewport, 1.0).unwrap();
        (state, camera)
    }

    #[test]
    fn reverse_source_vertices_keep_welded_corners_and_unreferenced_points() {
        let points = vec![Vec3::ZERO, Vec3::X, Vec3::Y, Vec3::X, Vec3::ONE,
            Vec3::Y, Vec3::splat(3.0)];
        let mesh = native_world_mesh(&[(points, vec![0, 1, 2, 3, 4, 5])], Mat4::IDENTITY).unwrap();
        let reverse = ReverseVertices::build(&mesh, MeshElementKind::Vertex).unwrap();
        let source = mesh.source_vertices();
        assert_eq!(source[1], source[3]);
        assert_eq!(source[2], source[5]);
        assert_eq!(reverse.sources(source[1]), Some(&[1, 3][..]));
        assert_eq!(reverse.sources(source[2]), Some(&[2, 5][..]));
        assert_eq!(reverse.sources(source[6]), Some(&[6][..]));
        assert_eq!(reverse.sources(mesh.vertices.len()), None);
    }

    #[test]
    fn target_scan_keeps_actual_pixel_pick_and_rejects_changed_selection() {
        use feathrise_editor_mesh::OPERATIONS;
        let (mut state, camera) = fixture();
        let (center, size) = (Vec2::new(400.0, 300.0), Vec2::new(800.0, 600.0));
        let mut cancelled = ValidationPickScan::new(OPERATIONS.input.pick, &state, camera, center, size, None, false).unwrap();
        state.selected.insert(0);
        assert!(cancelled.advance(&state, camera, center, size).is_err());
        state.selected = MeshSelection::default();
        let mut scan = ValidationPickScan::new(OPERATIONS.input.pick, &state, camera, center, size, None, false).unwrap();
        let until = std::time::Instant::now() + std::time::Duration::from_secs(5);
        loop {
            match scan.advance(&state, camera, center, size).unwrap() {
                PickProgress::Waiting if std::time::Instant::now() < until => std::thread::yield_now(),
                PickProgress::Waiting => panic!("验收拾取任务未完成"),
                PickProgress::Found { index, cursor, affected } => {
                    let mesh = state.world_mesh.as_ref().unwrap();
                    assert_eq!((OPERATIONS.input.pick)(&mesh, state.kind, *camera, cursor, None), Some(index));
                    let pixel = center + cursor * size;
                    assert!(pixel.distance(pixel.round()) < 0.0001);
                    let expected: Vec<_> = mesh.source_vertices().iter().enumerate()
                        .filter_map(|(source, &vertex)| (vertex == index).then_some(source)).collect();
                    assert_eq!(affected, expected);
                    break;
                }
            }
        }
    }
}
