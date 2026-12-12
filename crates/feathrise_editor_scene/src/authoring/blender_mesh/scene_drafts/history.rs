//! 冻结单文件交接涉及的作者历史，在唯一后台任务中重建两条完整撤销链。

use std::sync::{Arc, Weak};

use bevy::{prelude::*, tasks::{AsyncComputeTaskPool, Task, futures::check_ready}};

use crate::{
    authoring::{EditorAuthoringSession, EditorCommand, HistoryStack, load::MainSceneGlb, source_glbs::SourceGlbEdits},
    ui::scene_documents::{SceneDocuments, SceneHistoryOrder},
};

use super::{Owner, Slot, retire, same_identity};

// 每帧只复制这一批指针，模型字节和命令载荷继续共享。没有历史数量上限。
const HANDLES_PER_FRAME: usize = 1024;

#[derive(Resource, Default)]
struct HistoryWorker(Weak<()>);

#[derive(Default)]
pub(in crate::authoring::blender_mesh) struct HistoryPreparation {
    capture: Option<(Arc<()>, Vec<Capture>)>,
    task: Option<Task<(Arc<()>, Vec<PreparedHistory>)>>,
    ready: Option<Vec<PreparedHistory>>,
}

struct Version {
    slot: Slot,
    document: Option<Arc<()>>,
    undo: Arc<()>,
    redo: Arc<()>,
    edits: SourceGlbEdits,
    order: Option<Arc<SceneHistoryOrder>>,
}

impl Version {
    fn read(world: &World, slot: &Slot, session: &EditorAuthoringSession) -> Self {
        let docs = world.get_resource::<SceneDocuments>();
        Self {
            slot: slot.clone(),
            document: docs.and_then(|docs| docs.session_identity(&slot.scene)).cloned(),
            undo: session.undo.revision().clone(),
            redo: session.redo.revision().clone(),
            edits: session.draft.as_ref().unwrap().source_glb_edits.clone(),
            order: docs.and_then(|docs| docs.parked.get(&slot.scene))
                .filter(|_| slot.parked).map(|snapshot| snapshot.history_order.clone()),
        }
    }

    fn current(&self, world: &World, owner: &Owner) -> bool {
        let Some(session) = owner.slot.session(world) else { return false; };
        if self.slot != owner.slot { return false; }
        let docs = world.get_resource::<SceneDocuments>();
        same_identity(self.document.as_ref(), docs.and_then(|docs| docs.session_identity(&owner.slot.scene)))
            && Arc::ptr_eq(&self.undo, session.undo.revision())
            && Arc::ptr_eq(&self.redo, session.redo.revision())
            && self.edits.same_working_copy(&session.draft.as_ref().unwrap().source_glb_edits)
            && same_identity(self.order.as_ref(), docs.and_then(|docs| docs.parked.get(&owner.slot.scene))
                .filter(|_| owner.slot.parked).map(|snapshot| &snapshot.history_order))
    }
}

struct Capture {
    version: Version,
    path: String,
    main: bool,
    baseline: Option<SourceGlbEdits>,
    undo: Vec<Arc<EditorCommand>>,
    redo: Vec<Arc<EditorCommand>>,
}

impl Capture {
    fn new(world: &World, owner: &Owner, file: Option<&MainSceneGlb>) -> Result<Self, String> {
        let session = owner.slot.session(world).ok_or("原场景文档已关闭或更换")?;
        super::main_file::verify_history(session, &owner.path, owner.main_file)?;
        let baseline = file.filter(|_| owner.main_file).map(|file| {
            SourceGlbEdits::for_scene(owner.path.clone(), file.digest.clone(), file.external.clone())
                .with_placement_basis(file.placement_basis.clone())
        });
        Ok(Self {
            version: Version::read(world, &owner.slot, session), path: owner.path.clone(), main: owner.main_file, baseline,
            undo: Vec::with_capacity(session.undo.len()), redo: Vec::with_capacity(session.redo.len()),
        })
    }

    fn step(&mut self, session: &EditorAuthoringSession, budget: &mut usize) -> bool {
        for (history, entries) in [(&mut self.undo, session.undo.entries()), (&mut self.redo, session.redo.entries())] {
            let end = history.len() + (*budget).min(entries.len() - history.len());
            *budget -= end - history.len();
            history.extend_from_slice(&entries[history.len()..end]);
            if end != entries.len() { return false; }
        }
        true
    }

    fn prepare(self) -> PreparedHistory {
        let Self { version, path, main, baseline, undo, redo } = self;
        let edits = version.edits.resolve_path(&path, baseline.as_ref());
        let (undo, undo_removed) = project(undo, &path, main, baseline.as_ref(), &edits, true);
        let (redo, redo_removed) = project(redo, &path, main, baseline.as_ref(), &edits, false);
        let local_edits = undo.iter().any(|command| !command.is_global_environment());
        let order = version.order.as_ref().map(|old| {
            if undo_removed.is_empty() && redo_removed.is_empty() { return old.clone(); }
            let mut next = (**old).clone();
            next.rebase(&undo_removed, &redo_removed);
            Arc::new(next)
        });
        PreparedHistory { version, edits, undo, redo, undo_removed, local_edits, order }
    }
}

impl HistoryPreparation {
    #[cfg(test)]
    pub(super) fn computing(&self) -> bool { self.task.is_some() }

    pub(super) fn poll(
        &mut self, world: &mut World, owners: &[Owner], main: Option<&MainSceneGlb>,
    ) -> Option<Result<(), String>> {
        if owners.is_empty() { return Some(Ok(())); }
        if owners.iter().any(|owner| owner.slot.session(world).is_some_and(|session| session.source_glb_busy)) {
            // 已确认的另一份源编辑先进入历史，交接不能抢先换掉它凭据里的作者版本。
            return None;
        }
        let current = |world: &World, plans: &[PreparedHistory]| plans.len() == owners.len()
            && plans.iter().zip(owners).all(|(plan, owner)| plan.version.current(world, owner));
        if let Some(prepared) = self.ready.take() {
            if current(world, &prepared) {
                self.ready = Some(prepared);
                return Some(Ok(()));
            }
            retire(world, prepared);
        }
        if let Some(task) = self.task.as_mut() {
            let (permit, prepared) = check_ready(task)?;
            self.task = None;
            if current(world, &prepared) {
                self.ready = Some(prepared);
                return Some(Ok(()));
            }
            retire(world, (permit, prepared));
        }
        if self.capture.as_ref().is_some_and(|(_, captures)| captures.len() != owners.len()
            || captures.iter().zip(owners).any(|(capture, owner)| !capture.version.current(world, owner)))
        {
            // 另一份 GLB 仍可正常写入历史。结果过期时重建，始终保留完整的活动撤销栈。
            retire(world, self.capture.take().unwrap());
        }
        let (permit, captures) = self.capture.take().or_else(|| {
            world.init_resource::<HistoryWorker>();
            let mut worker = world.resource_mut::<HistoryWorker>();
            if worker.0.upgrade().is_some() { return None; }
            let permit = Arc::new(());
            worker.0 = Arc::downgrade(&permit);
            Some((permit, Vec::new()))
        })?;
        let mut captures = if captures.is_empty() {
            match owners.iter().map(|owner| Capture::new(world, owner, main)).collect::<Result<Vec<_>, _>>() {
                Ok(captures) => captures,
                Err(error) => return Some(Err(error)),
            }
        } else { captures };
        let mut budget = HANDLES_PER_FRAME;
        if captures.iter_mut().zip(owners).all(|(capture, owner)|
            capture.step(owner.slot.session(world).expect("已冻结作者文档"), &mut budget))
        {
            self.task = Some(AsyncComputeTaskPool::get().spawn(async move {
                // 取消后后台计算仍占用同一许可，直到完整结果结束，避免叠加整栈快照。
                (permit, captures.into_iter().map(Capture::prepare).collect())
            }));
        } else { self.capture = Some((permit, captures)); }
        None
    }

    pub(super) fn take(&mut self) -> Vec<PreparedHistory> { self.ready.take().unwrap_or_default() }
}

pub(super) struct PreparedHistory {
    version: Version,
    pub(super) edits: SourceGlbEdits,
    pub(super) undo: HistoryStack,
    pub(super) redo: HistoryStack,
    pub(super) undo_removed: Vec<usize>,
    pub(super) local_edits: bool,
    pub(super) order: Option<Arc<SceneHistoryOrder>>,
}

fn project(
    history: Vec<Arc<EditorCommand>>, path: &str, main: bool, baseline: Option<&SourceGlbEdits>,
    current: &SourceGlbEdits, undoing: bool,
) -> (HistoryStack, Vec<usize>) {
    let mut cursor = current.clone();
    let mut removed = Vec::new();
    let mut kept = Vec::with_capacity(history.len());
    // 从当前状态沿历史向外投影。相邻前后版本共用同一身份，继续复用原撤销入口的精确校验。
    for (index, command) in history.into_iter().enumerate().rev() {
        if let EditorCommand::SourceGlbsChanged { before, after, bytes, coupled, weight_origin } = command.as_ref() {
            let next = if undoing { before } else { after }.resolve_path(path, baseline);
            if !cursor.same_staged_versions(&next) {
                let (before, after) = if undoing { (next.clone(), cursor) } else { (cursor, next.clone()) };
                kept.push(Arc::new(EditorCommand::SourceGlbsChanged { before, after, bytes: *bytes, coupled: coupled.clone(),
                    weight_origin: weight_origin.as_ref().filter(|(origin, _, _)| origin != path).cloned() }));
                cursor = next;
            } else { removed.push(index); }
        } else if main && command.edits_main_glb() { removed.push(index); }
        else { kept.push(command); }
    }
    kept.reverse();
    removed.reverse();
    (kept.into(), removed)
}
