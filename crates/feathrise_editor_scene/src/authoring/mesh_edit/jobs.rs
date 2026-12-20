//! 网格编辑后台只保留一项在途工作和最新请求。取消后旧任务结清前仍占用席位。

use super::{geometry::WorldMesh, native_source::NativeSource, selection::MeshSelection, types::MeshDraft};
use crate::viewport::placement_move::MoveCamera;
use bevy::{prelude::*, tasks::{AsyncComputeTaskPool, Task, TaskPool, futures::check_ready}};
use feathrise_scene_content::ScenePlacementRecord;
use std::{future::Future, pin::Pin, sync::{Arc, atomic::{AtomicBool, Ordering}}};

/// 原有 64 点路径经过定向测量，沿用该同步小预算；作者网格的容量由几何数据契约决定。
pub(super) const IMMEDIATE_VERTICES: usize = 64;

/// 取消只中断计算，结果能否采用仍由任务票据和文档版本决定。
pub(super) use crate::authoring::source_glbs::check_edit_cancel as check_cancel;

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum JobKind {
    Enter,
    Commit,
    Texture,
    Subdivide,
    Motion,
    BoxSelection,
    SelectionGeometry,
    Analyze,
}

/// 后台已完成的同一笔修改，仅历史所属者和实例投影策略不同。
pub(super) enum DocumentCommit {
    File {
        after: Arc<feathrise_editor_animation_model::data::AnimationDocument>,
        kind: feathrise_editor_animation_model::resources::MeshCommitKind,
    },
    Scene(Box<crate::authoring::source_glbs::PreparedSceneMeshEdit>),
}

pub(super) enum Prepared {
    Checked(super::modeling::Inspection),
    LoopSelection(Arc<WorldMesh>, MeshSelection),
    Commit(Option<(DocumentCommit, super::selection::SelectionTransfer)>),
    PaintSample(Arc<NativeSource>, [u8; 3]),
    MaterialNodes(Arc<NativeSource>, super::material_nodes::NodePanel),
    Texture(Arc<[u8]>),
    NativeSource { source: Arc<NativeSource>, mesh: Arc<WorldMesh>, selected: MeshSelection,
        kind: Option<super::types::MeshElementKind>, scene: Option<Arc<crate::authoring::source_glbs::surface::SurfaceDraft>> },
    AuthorSource { record: ScenePlacementRecord, source: Arc<NativeSource>, mesh: Arc<WorldMesh>, selected: MeshSelection },
    Topology {
        join: Option<super::types::JoinCounts>,
        draft: MeshDraft,
        selected: MeshSelection,
        mesh: Arc<WorldMesh>,
        visual: Option<Mesh>,
    },
    Motion {
        draft: MeshDraft,
        mesh: Arc<WorldMesh>,
        visual: Option<Mesh>,
        origin: Option<Vec3>,
        selected: Option<MeshSelection>,
    },
    SelectionGeometry(super::selection_geometry::SelectionGeometry),
    Selection {
        selected: MeshSelection,
        camera: MoveCamera,
    },
}

impl Prepared {
    /// 选区映射和模式一起随已核验的后台结果交接，不在编辑帧扫描几何。
    pub(super) fn native_source(source: NativeSource, mesh: Arc<WorldMesh>,
        scene: Option<Arc<crate::authoring::source_glbs::surface::SurfaceDraft>>,
        previous: Option<super::selection::SelectionTransfer>, cancel: &AtomicBool) -> Result<Self, String> {
        let kind = match &previous {
            Some(super::selection::SelectionTransfer::Elements(kind, _)) => Some(*kind),
            _ => None,
        };
        let selected = previous.map(|transfer| transfer.restore(&mesh, cancel)).transpose()?.unwrap_or_default();
        Ok(Self::NativeSource { source: Arc::new(source), mesh, selected, kind, scene })
    }
}

type Work = Box<dyn FnOnce(Arc<AtomicBool>) -> Pin<Box<dyn Future<Output = Result<Prepared, String>> + Send>> + Send + Sync>;
type Output = (u64, JobKind, Result<Prepared, String>);

/// 候选交给历史之前仍有两类可撤回的计算。标记随任务票据换代。
#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum CommitGuard {
    Modifier,
    SurfaceProjection,
}

#[derive(Default)]
pub(super) struct MeshEditJobs {
    ticket: u64,
    waiting: Option<JobKind>,
    guard: Option<CommitGuard>,
    next: Option<(u64, JobKind, Work)>,
    running: Option<Task<Output>>,
    running_cancel: Option<Arc<AtomicBool>>,
    retiring: Option<Task<()>>,
}

impl MeshEditJobs {
    pub(super) fn ticket(&self) -> u64 { self.ticket }

    /// 只读验收诊断，区分尚未派发、在途以及旧结果退休期间的等待。
    #[cfg(feature = "validation")]
    pub(super) fn validation_status(&self) -> String {
        let waiting = self.waiting.map(|kind| match kind {
            JobKind::Enter => "进入", JobKind::Subdivide => "细分",
            JobKind::Commit => "确认网格修改", JobKind::Texture => "准备材质和贴图",
            JobKind::Motion => "手势", JobKind::BoxSelection => "框选", JobKind::Analyze => "网格分析",
            JobKind::SelectionGeometry => "选区与支点",
        });
        format!("票据 {}，等待 {:?}，排队 {}，运行 {}，退休 {}", self.ticket, waiting,
            self.next.is_some(), self.running.is_some(), self.retiring.is_some())
    }

    pub(super) fn waiting(&self) -> Option<JobKind> {
        self.waiting
    }

    pub(super) fn guard_commit(&mut self, guard: Option<CommitGuard>) {
        debug_assert!(self.waiting == Some(JobKind::Commit));
        self.guard = guard;
    }

    pub(super) fn commit_guard(&self) -> Option<CommitGuard> {
        self.guard.filter(|_| self.waiting == Some(JobKind::Commit))
    }

    pub(super) fn cancel(&mut self) {
        self.ticket = self.ticket.wrapping_add(1);
        if let Some(cancel) = &self.running_cancel { cancel.store(true, Ordering::Release); }
        self.waiting = None;
        self.next = None;
    }

    pub(super) fn submit(
        &mut self,
        kind: JobKind,
        work: impl FnOnce(&AtomicBool) -> Result<Prepared, String> + Send + Sync + 'static,
    ) {
        self.submit_async_cancellable(kind, move |cancel| async move { work(&cancel) });
    }

    /// 旧任务仍占用单飞席位直至结清；支持取消的来源读取可提前停止大形态解码。
    pub(super) fn submit_async_cancellable<F>(
        &mut self,
        kind: JobKind,
        work: impl FnOnce(Arc<AtomicBool>) -> F + Send + Sync + 'static,
    ) where F: Future<Output = Result<Prepared, String>> + Send + 'static {
        self.ticket = self.ticket.wrapping_add(1);
        if let Some(cancel) = &self.running_cancel { cancel.store(true, Ordering::Release); }
        self.waiting = Some(kind);
        self.guard = None;
        self.next = Some((self.ticket, kind, Box::new(move |cancel| Box::pin(async move {
            check_cancel(&cancel)?;
            work(cancel).await
        }))));
        self.start();
    }

    pub(super) fn poll(&mut self) -> Option<(JobKind, Result<Prepared, String>)> {
        if let Some(retiring) = self.retiring.as_mut() {
            check_ready(retiring)?;
            self.retiring = None;
            self.start();
        }
        let (ticket, kind, result) = check_ready(self.running.as_mut()?)?;
        self.running = None;
        self.running_cancel = None;
        if ticket != self.ticket {
            // 迟到的大型空间索引与 Mesh 也在后台释放，归还内存后再启动下一笔。
            self.retiring = Some(AsyncComputeTaskPool::get().spawn(async move { drop(result) }));
            return None;
        }
        self.waiting = None;
        Some((kind, result))
    }

    fn start(&mut self) {
        if self.running.is_none() && self.retiring.is_none()
            && let Some((ticket, kind, work)) = self.next.take()
        {
            let cancel = Arc::new(AtomicBool::new(false));
            self.running_cancel = Some(cancel.clone());
            self.running = Some(AsyncComputeTaskPool::get_or_init(TaskPool::new)
                .spawn(async move { (ticket, kind, work(cancel).await) }));
        }
    }
}


#[cfg(test)]
mod tests {
    use super::*;
    use std::time::{Duration, Instant};

    #[test]
    fn replacing_modifier_keeps_an_ordinary_commit_protected() {
        let mut jobs = MeshEditJobs::default();
        jobs.submit(JobKind::Commit, |_| Ok(Prepared::Commit(None)));
        jobs.guard_commit(Some(CommitGuard::Modifier));
        assert!(jobs.commit_guard() == Some(CommitGuard::Modifier));
        jobs.submit(JobKind::Commit, |_| Ok(Prepared::Commit(None)));
        assert!(jobs.commit_guard().is_none());
    }

    #[test]
    fn replacing_work_stops_the_old_task_before_starting_the_latest_request() {
        for kind in [JobKind::Enter, JobKind::Subdivide, JobKind::BoxSelection, JobKind::SelectionGeometry, JobKind::Texture] {
            assert_replaced(kind);
        }
    }

    fn assert_replaced(kind: JobKind) {
        let started = Arc::new(AtomicBool::new(false));
        let observed = Arc::new(AtomicBool::new(false));
        let mut jobs = MeshEditJobs::default();
        let (task_started, task_observed) = (started.clone(), observed.clone());
        let work = move |cancel: &AtomicBool| {
            task_started.store(true, Ordering::Release);
            let deadline = Instant::now() + Duration::from_secs(5);
            while !cancel.load(Ordering::Acquire) && Instant::now() < deadline { std::thread::yield_now(); }
            task_observed.store(cancel.load(Ordering::Acquire), Ordering::Release);
            Err("旧来源".into())
        };
        if kind == JobKind::Enter {
            jobs.submit_async_cancellable(kind, move |cancel| async move { work(&cancel) });
        } else {
            jobs.submit(kind, work);
        }
        let deadline = Instant::now() + Duration::from_secs(10);
        while !started.load(Ordering::Acquire) && Instant::now() < deadline { std::thread::yield_now(); }
        assert!(started.load(Ordering::Acquire));
        jobs.submit(JobKind::Motion, |_| Err("最新请求".into()));
        let result = loop {
            if let Some(result) = jobs.poll() { break result; }
            assert!(Instant::now() < deadline, "最新请求等待旧任务和退休超时");
            std::thread::yield_now();
        };
        assert!(observed.load(Ordering::Acquire));
        assert!(matches!(result, (JobKind::Motion, Err(message)) if message == "最新请求"));
    }
}
