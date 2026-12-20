//! 标记缓存只借用实际采用的网格和选区。显示和输入分槽，互不抢占。
use crate::{MeshElementKind, MeshOperations, geometry::WorldMesh, jobs::{JobKind, MeshJobs},
    selection::{MeshSelection, WeakSelection}};
use std::sync::{Arc, Weak, atomic::AtomicBool};

use bevy::prelude::{Color, FromWorld, Gizmos, Resource, Vec2, Vec3, World};
use feathrise_editor_animation_model::gizmo::{handles::MoveCamera, presentation::AuthorToolGizmos, resources::Foreground};

pub type DrawOverlay = fn(Overlay<'_>, Gizmos<AuthorToolGizmos>, &mut Foreground);
pub type DrawBrushCursor = fn(&mut Foreground, Vec2, Vec2, f32, Color, Option<Vec2>);

/// 宿主只传入已通过显示回执核验的当帧借用。画笔或几何整批绘制，不逐个元素跨库调用。
pub struct Overlay<'a> {
    pub camera: MoveCamera,
    pub vertices: &'a [Vec3],
    pub visible: &'a Markers,
    pub selected: Color,
    pub selected_elements: &'a MeshSelection,
    pub element_hover: Option<usize>,
    pub morph_offset: Option<Vec3>,
    pub wire: Option<&'a mut VertexWireSample>,
}

/// 仅由实窗拖动夹具挂载。验收逐帧取走真实线段和本次手柄绘制的条目，不能复用上帧结果。
#[derive(Resource, Default)]
pub struct VertexWireSample {
    pub vertex: usize,
    pub endpoint: Option<Vec3>,
    pub lines: usize,
    pub work_mesh: bool,
}

impl VertexWireSample {
    pub const ENABLED: bool = cfg!(feature = "validation");

    #[inline]
    pub fn edge(&mut self, vertices: &[Vec3], endpoints: [usize; 2]) {
        if endpoints.contains(&self.vertex) {
            self.endpoint = Some(vertices[self.vertex]);
            self.lines += 1;
        }
    }
}

pub type BuildMarkers = fn(&MarkerRequest, &AtomicBool) -> Result<Markers, String>;

#[derive(Default)]
pub struct Markers {
    pub edges: Vec<([usize; 2], bool, bool)>,
    pub points: Vec<usize>,
}

#[derive(Clone)]
pub struct MarkerRequest {
    pub mesh: Weak<WorldMesh>,
    pub camera: MoveCamera,
    pub kind: MeshElementKind,
    pub hover: Option<usize>,
    pub selected: WeakSelection,
}

/// 显示不抢占点击和建模的工作槽。沿用同一单飞调度，旧任务退出后只启动最后一次请求。
pub struct MarkerCache {
    build: BuildMarkers,
    jobs: MeshJobs<Markers>,
    request: Option<MarkerRequest>,
    visible: Markers,
}

impl FromWorld for MarkerCache {
    fn from_world(world: &mut World) -> Self {
        Self::new(world.resource::<MeshOperations>().markers)
    }
}

impl MarkerCache {
    pub fn new(build: BuildMarkers) -> Self {
        Self { build, jobs: MeshJobs::default(), request: None, visible: Markers::default() }
    }

    #[cfg(feature = "test-support")]
    pub fn ticket(&self) -> u64 { self.jobs.ticket() }

    #[cfg(feature = "test-support")]
    pub fn visible(&self) -> &Markers { &self.visible }

    pub fn pause(&mut self) {
        if self.request.take().is_some() {
            self.visible = Markers::default();
            self.jobs.cancel();
        }
        let _ = self.jobs.poll();
    }

    pub fn frame(&mut self, mesh: &Arc<WorldMesh>, camera: MoveCamera, kind: MeshElementKind,
        hover: Option<usize>, selected: &MeshSelection) -> &Markers {
        if self.request.as_ref().is_some_and(|r| std::ptr::eq(r.mesh.as_ptr(), mesh.as_ref())
            && r.camera == camera && r.kind == kind && r.hover == hover && r.selected.matches(selected)) {
            if let Some((_, Ok(visible))) = self.jobs.poll() {
                self.visible = visible;
            }
            return &self.visible;
        }
        self.pause();
        let request = MarkerRequest { mesh: Arc::downgrade(mesh), camera, kind, hover, selected: selected.downgrade() };
        self.request = Some(request.clone());
        // 顶点少的网格也可能含大量重叠三角和非流形邻面。边界、邻接和遮挡查询一起转入后台。
        if mesh.immediate_pick(kind) && mesh.immediate_pick(MeshElementKind::Edge) {
            self.visible = (self.build)(&request, &AtomicBool::new(false)).expect("即时标记持有当前网格和选区");
        } else {
            let build = self.build;
            self.jobs.submit(JobKind::Markers, move |cancel| build(&request, cancel));
        }
        &self.visible
    }
}
