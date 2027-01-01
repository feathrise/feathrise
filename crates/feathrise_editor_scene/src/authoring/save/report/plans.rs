//! 查看、工程队列和保存前拒绝共用原帧预算捕获摆放。只读核对不占保存票据或文件许可。
use super::*;
use super::super::{PlacementSaveCapture, batch, start, terrain_documents, write_helpers};
use crate::authoring::{
    AuthoringRetirement, EditorAuthoringSession, GlobalEnvironmentAuthoringState, water_handoff::needs_scene_retry,
    source_glbs::{MainPlacementBasis, SourceGlbIdentity}, volume_sculpt::VolumeAuthoringState,
};
use bevy::tasks::{IoTaskPool, Task, TaskPool, futures::check_ready};
use feathrise_editor_scene_model::io::SceneIo;
use feathrise_editor_scene_queries::terrain::TerrainTools;
use feathrise_scene_content::{SCENE_CATALOG_ASSET_PATH, SCENE_MANIFEST_FILE_NAME, SCENE_PORTALS_FILE_NAME};
use std::collections::{BTreeMap, BTreeSet, VecDeque};

#[derive(Clone, PartialEq)]
struct Identity {
    document: SaveDocument,
    root: PathBuf,
    sources: SourceGlbIdentity,
    structure: u64,
    pose: u64,
    saved: u64,
    global: Option<u64>,
    sparse: bool,
    retry: bool,
}

impl Identity {
    fn only_sparse(&self, session: &EditorAuthoringSession) -> bool {
        self.sparse && !self.retry && !session.has_non_sparse_scene_changes()
    }
}

struct Plan {
    scene: SceneId,
    identity: Identity,
    files: Files,
    request: u64,
}

// 预检已经拒绝。只允许同一笔、同一修订继续补清单，不能借后续解锁重新进入写盘。
struct Rejection {
    generation: u64,
    identity: Identity,
    frozen: Option<(Files, usize)>,
    sparse: Option<SaveFile>,
    blocked: Option<PathBuf>,
    detail: String,
}

#[derive(PartialEq)]
enum GlobalReceipt {
    Running(SaveKind, u64),
    Adopted(u64),
}

#[derive(Default)]
pub(super) struct Plans {
    request: u64,
    global: Option<Files>,
    receipt: Option<GlobalReceipt>,
    queue: VecDeque<SceneId>,
    capture: PlacementSaveCapture,
    capturing: Option<Identity>,
    task: Option<Task<Plan>>,
    ready: BTreeMap<SceneId, Plan>,
    rejection: Option<Rejection>,
}

impl Plans {
    /// 场景联合保存与独立全局保存各有本地票据。只有在本轮冻结后启动并实际采用的同修订才可签收。
    pub(super) fn observe_global(&mut self, kind: SaveKind, revision: u64, ticket: u64, state: SaveState) {
        if self.global.as_ref().is_none_or(|files| files[0].document.revision != revision) { return; }
        let running = Some(GlobalReceipt::Running(kind, ticket));
        if state == SaveState::Running {
            self.receipt = running;
        } else if self.receipt == running {
            self.receipt = (state == SaveState::Written).then_some(GlobalReceipt::Adopted(revision));
        }
    }

    fn frozen(&self, scene: &SceneId, current: &Identity, global: Option<&GlobalEnvironmentAuthoringState>)
        -> Option<(&Files, usize)>
    {
        let plan = self.ready.get(scene)?;
        if plan.identity == *current { return Some((&plan.files, 0)); }
        let revision = plan.identity.global?;
        if self.receipt != Some(GlobalReceipt::Adopted(revision))
            || global.is_none_or(|value| value.dirty || value.revision != revision) { return None; }
        // 只允许全局脏位因前项成功而清除。与冻结时同一场景、会话、源草稿及摆放身份仍须逐一匹配。
        let before = Identity { global: Some(revision), ..current.clone() };
        (plan.identity == before).then_some((&plan.files, 1))
    }

}

#[derive(Default)]
pub(in crate::authoring::save) struct PlanInputs<'a> {
    pub io: Option<SceneIo>,
    pub tools: Option<TerrainTools>,
    pub volume: Option<&'a VolumeAuthoringState>,
}

impl PlanInputs<'_> {
    /// 正常清单和预检拒绝只在后台核对主件、关联来源和画布。启动帧只接走分帧捕获的摆放。
    fn expand(self, draft: &EditorSceneDraft, capture: &mut PlacementSaveCapture,
        identity: &Identity, only_sparse: bool) -> impl Future<Output = Vec<SaveFile>> + use<> {
        let mut files = initial(draft, identity, only_sparse);
        let placements = capture.take(&draft.placements);
        let snapshot = start::snapshot(draft, None, placements.0);
        let volumes = self.volume.map_or_else(Vec::new, |state| state.save_files());
        let (io, tools) = (self.io, self.tools);
        let (doc, root) = (identity.document.clone(), identity.root.clone());
        async move {
            drop(placements.1);
            if !only_sparse {
                let main = main_changed(&root, &snapshot);
                append_models(&mut files, &snapshot, &doc, &root, main);
                for file in volumes {
                    files.push(SaveFile::planned(doc.clone(), root.join(file.path), "场景关联资源"));
                }
                if let Some(io) = io && let Err(error) = canvases(io, tools, &root, &snapshot, &doc, &mut files).await
                    && let Some(row) = files.iter_mut().find(|row| row.document.kind == SaveKind::Scene) {
                    row.detail = Some(error.to_string());
                }
            }
            files
        }
    }
}

impl SceneSaveReport {
    /// 没有 IO 票据的拒绝也要保留原会话和受理顺序。先交付固定项和真正命中的删除项，
    /// 再由同一诊断槽补齐全部未执行文件。不会在拒绝帧复制整个冻结清单或重算主 GLB。
    pub(in crate::authoring::save) fn reject(&mut self, session: &EditorAuthoringSession,
        docs: Option<&SceneDocuments>, global: &GlobalEnvironmentAuthoringState, retry: bool,
        detail: &str, blocked: Option<PathBuf>) {
        let Some(draft) = session.draft.as_ref() else { return; };
        if self.active.is_some() { return; }
        let id = identity(session, draft, docs, global.dirty.then_some(global.revision), retry);
        let frozen = self.plans.frozen(&draft.scene_id, &id, Some(global))
            .map(|(files, offset)| (files.clone(), offset));
        let sparse = self.begin_scene(&id.document);
        let mut files = fixed(draft, &id.document, id.global, false);
        if let Some(path) = &blocked { files.push(delete_file(&id.document, path.clone())); }
        self.latest = Some(rejected(files, sparse.as_ref(), blocked.as_deref(), detail));
        self.waiting = None;
        // 关闭清单会释放冻结计划。即使没有源模型草稿，摆放和画布也可能需要写入，仍走原分帧核对。
        self.plans.rejection = Some(Rejection {
            generation: self.scene_generation, identity: id, frozen, sparse, blocked, detail: detail.to_owned(),
        });
    }

    pub(in crate::authoring::save) fn rejection_pending(&self) -> bool {
        self.plans.rejection.is_some()
    }

    pub(in crate::authoring::save) fn complete_rejection(&mut self, session: &EditorAuthoringSession,
        docs: Option<&SceneDocuments>, global: &GlobalEnvironmentAuthoringState, retry: bool,
        capture: &mut PlacementSaveCapture, inputs: PlanInputs) {
        if self.diagnostic.is_some() { return; }
        let Some(pending) = self.plans.rejection.take() else { return; };
        if pending.generation != self.scene_generation { return; }
        let fresh = if pending.frozen.is_none() {
            let Some(draft) = session.draft.as_ref() else { return; };
            if pending.identity != identity(session, draft, docs, global.dirty.then_some(global.revision), retry) { return; }
            if capture.step_records(session).is_none() {
                self.plans.rejection = Some(pending);
                return;
            }
            Some(inputs.expand(draft, capture, &pending.identity, false))
        } else { None };
        self.diagnostic = Some(IoTaskPool::get_or_init(TaskPool::new).spawn(async move {
            let files = match pending.frozen {
                Some((files, offset)) => files[offset..].to_vec(),
                None => fresh.expect("无冻结计划时已捕获本次摆放").await,
            };
            (pending.generation, rejected(files, pending.sparse.as_ref(), pending.blocked.as_deref(), &pending.detail))
        }));
    }
}

fn rejected(mut files: Vec<SaveFile>, sparse: Option<&SaveFile>, blocked: Option<&Path>, detail: &str) -> Files {
    let target = blocked.map(key);
    let mut reported = false;
    for file in &mut files {
        file.state = SaveState::Skipped;
        if !reported && file.document.kind == SaveKind::Scene && target.as_ref().is_none_or(|path|
            file.operation == SaveOperation::Delete && key(&file.path) == *path) {
            file.detail = Some(detail.to_owned());
            reported = true;
        }
    }
    if let Some(written) = sparse {
        files.retain(|row| row.path != written.path);
        files.insert(0, written.clone());
    }
    files.into()
}

fn global_revision(world: &World) -> Option<u64> {
    world.get_resource::<GlobalEnvironmentAuthoringState>().filter(|global| global.dirty).map(|global| global.revision)
}

fn global_files(cached: Option<&Files>, root: &Path, revision: u64) -> Files {
    cached.filter(|files| files[0].document.revision == revision
        && files[0].path == root.join(WORLD_ENVIRONMENT_ASSET_PATH))
        .cloned().unwrap_or_else(|| Arc::from([global_file(root, revision, 0)]))
}

// 与 start_global_environment_save 共用场景变更判定。仅天体操作也会点亮当前标签的脏标记。
fn only_global(session: &EditorAuthoringSession, identity: &Identity, cached: Option<&Files>) -> Option<Files> {
    let revision = identity.global?;
    (!identity.retry && !session.has_scene_changes()).then(|| global_files(cached, &identity.root, revision))
}

fn source<'a>(world: &'a World, scene: &SceneId) -> Option<(&'a EditorAuthoringSession, &'a EditorSceneDraft, Identity)> {
    let docs = world.get_resource::<SceneDocuments>();
    let session = world.get_resource::<EditorAuthoringSession>()
        .filter(|session| session.draft.as_ref().is_some_and(|draft| &draft.scene_id == scene))
        .or_else(|| docs?.parked.get(scene).map(|parked| &parked.session))?;
    let draft = session.draft.as_ref().filter(|draft| &draft.scene_id == scene)?;
    let retry = needs_scene_retry(session, world.get_resource::<WaterFileHandoff>());
    Some((session, draft, identity(session, draft, docs, global_revision(world), retry)))
}

fn identity(session: &EditorAuthoringSession, draft: &EditorSceneDraft, docs: Option<&SceneDocuments>,
    global: Option<u64>, retry: bool) -> Identity {
    Identity {
        document: scene_document(&draft.scene_id, docs, session.revision, 0),
        root: workspace_asset_root(),
        sources: draft.source_glb_edits.identity(),
        structure: session.placement_structure_revision,
        pose: session.placement_derived_pose_revision,
        saved: session.successful_save_sequence,
        global,
        sparse: session.sparse_terrain_dirty,
        retry,
    }
}

pub(crate) fn request_plans(world: &mut World, maps: &[SceneId]) {
    let global = global_revision(world);
    let Some(mut report) = world.get_resource_mut::<SceneSaveReport>() else { return; };
    report.plans.global = global.map(|revision| Files::from([global_file(&workspace_asset_root(), revision, 0)]));
    report.plans.receipt = None;
    report.plans.request = report.plans.request.wrapping_add(1);
    report.plans.queue = maps.iter().cloned().collect();
    // 已占槽的旧任务等归还时再验身。同名重开和修订换代不能沿用缓存。
    let old = std::mem::take(&mut report.plans.ready);
    let capture = std::mem::take(&mut report.plans.capture);
    report.plans.capturing = None;
    if let Some(mut retirement) = world.get_resource_mut::<AuthoringRetirement>() {
        retirement.push((capture, old));
    }
}

pub(crate) fn poll_plans(world: &mut World) -> bool {
    if !world.contains_resource::<SceneSaveReport>() { return false; }
    world.resource_scope(|world, mut report: Mut<SceneSaveReport>| {
        let plans = &mut report.plans;
        if let Some(task) = plans.task.as_mut() {
            let Some(result) = check_ready(task) else { return true; };
            plans.task = None;
            if result.request == plans.request && plans.queue.front() == Some(&result.scene)
                && source(world, &result.scene).is_some_and(|(_, _, current)| current == result.identity) {
                plans.queue.pop_front();
                plans.ready.insert(result.scene.clone(), result);
            } else if let Some(mut retirement) = world.get_resource_mut::<AuthoringRetirement>() {
                retirement.push(result);
            }
            return !plans.queue.is_empty();
        }
        let Some(scene) = plans.queue.front().cloned() else { return false; };
        let current = source(world, &scene);
        if plans.capturing.as_ref().is_some_and(|expected|
            current.as_ref().is_none_or(|(_, _, id)| id != expected)) {
            let old = std::mem::take(&mut plans.capture);
            plans.capturing = None;
            if let Some(mut retirement) = world.get_resource_mut::<AuthoringRetirement>() { retirement.push(old); }
            return true;
        }
        let Some((session, draft, identity)) = current else {
            plans.queue.pop_front();
            return !plans.queue.is_empty();
        };
        if plans.capturing.is_none() && let Some(files) = only_global(session, &identity, plans.global.as_ref()) {
            // 原队列只会写一个全局文件，无须冻结或检查整图摆放。
            plans.queue.pop_front();
            plans.ready.insert(scene.clone(), Plan { scene, identity, files, request: plans.request });
            return !plans.queue.is_empty();
        }
        if plans.capture.step_records(session).is_none() {
            plans.capturing = Some(identity);
            return true;
        }
        plans.capturing = None;
        let only_sparse = identity.only_sparse(session);
        let request = plans.request;
        let expansion = PlanInputs {
            io: world.get_resource::<SceneIo>().copied(),
            tools: world.get_resource::<TerrainTools>().copied(),
            volume: world.get_resource::<VolumeAuthoringState>()
                .filter(|_| world.get_resource::<EditorAuthoringSession>().is_some_and(|active| std::ptr::eq(active, session))),
        }.expand(draft, &mut plans.capture, &identity, only_sparse);
        plans.task = Some(IoTaskPool::get_or_init(TaskPool::new).spawn(async move {
            Plan { scene, identity, files: expansion.await.into(), request }
        }));
        true
    })
}

/// 清单和队列共享原冻结 Arc。联合计划中即使全局项已由前一个场景签收，仍保留原首行；
/// 读取方 SaveTargets 以全局已干净或已计入为准跳过它，不能在主帧拷贝剩余全部路径。
pub(crate) fn planned_files(world: &World, map: Option<&SceneId>) -> Arc<[SaveFile]> {
    let report = world.get_resource::<SceneSaveReport>();
    let global = report.and_then(|report| report.plans.global.as_ref());
    let Some(scene) = map else {
        let Some(revision) = global_revision(world) else { return Arc::default(); };
        return global_files(global, &workspace_asset_root(), revision);
    };
    let Some((session, draft, identity)) = source(world, scene) else { return Arc::default(); };
    if let Some((files, _)) = report.and_then(|report| report.plans.frozen(scene, &identity,
        world.get_resource::<GlobalEnvironmentAuthoringState>())) {
        return files.clone();
    }
    only_global(session, &identity, global).unwrap_or_else(||
        initial(draft, &identity, identity.only_sparse(session)).into())
}

fn initial(draft: &EditorSceneDraft, identity: &Identity, only_sparse: bool) -> Vec<SaveFile> {
    let mut files = fixed(draft, &identity.document, identity.global, only_sparse);
    if identity.sparse && let Some(row) = sparse_file(draft, identity.document.clone()) {
        files.insert(usize::from(identity.global.is_some()), row);
    }
    files
}

pub(super) fn fixed(draft: &EditorSceneDraft, doc: &SaveDocument, global: Option<u64>, only_sparse: bool) -> Vec<SaveFile> {
    let root = workspace_asset_root();
    let mut files = Vec::new();
    if let Some(revision) = global { files.push(global_file(&root, revision, doc.ticket)); }
    if only_sparse { return files; }
    let folder = root.join(&draft.folder);
    files.push(SaveFile::planned(doc.clone(), folder.join(SCENE_MANIFEST_FILE_NAME), "场景清单"));
    files.push(SaveFile::planned(doc.clone(), folder.join(SCENE_PORTALS_FILE_NAME), "场景传送点"));
    if draft.boundaries.is_some() {
        files.push(SaveFile::planned(doc.clone(), root.join(draft.boundary_asset_path()), "场景关联资源"));
    }
    if let Some(domain) = draft.domain.as_ref().filter(|domain| domain.dirty()) {
        files.push(SaveFile::planned(doc.clone(), root.join(domain.asset_path()), "场景关联文档"));
    }
    if write_helpers::needs_catalog(draft) {
        files.push(SaveFile::planned(doc.clone(), root.join(SCENE_CATALOG_ASSET_PATH), "场景目录登记"));
    }
    files
}

pub(super) fn append_models(files: &mut Vec<SaveFile>, draft: &EditorSceneDraft, doc: &SaveDocument,
    root: &Path, main: bool) {
    let relative = draft.placements_path();
    if main { files.push(SaveFile::planned(doc.clone(), root.join(&relative), "场景摆放与动画")); }
    for path in draft.source_glb_edits.paths().filter(|path| *path != &relative) {
        files.push(SaveFile::planned(doc.clone(), root.join(path), "场景修改的源模型"));
    }
    let mut seen = BTreeSet::new();
    for deletion in draft.glb_deletions.values() {
        // 两个摆放可同时登记同一源，删除事务按路径合并，清单同样只列一次。
        if seen.insert(key(Path::new(deletion.relative()))) {
            files.push(delete_file(doc, root.join(deletion.relative())));
        }
    }
}

fn delete_file(doc: &SaveDocument, path: PathBuf) -> SaveFile {
    let mut row = SaveFile::planned(doc.clone(), path, "删除已确认的源模型");
    row.operation = SaveOperation::Delete;
    row
}

pub(super) fn main_changed(root: &Path, draft: &EditorSceneDraft) -> bool {
    let relative = draft.placements_path();
    if draft.placement_glb_hash.is_none() {
        let Ok(path) = crate::authoring::files::safe_asset_path(root, &relative) else { return false; };
        let previous = std::fs::read(path).ok();
        // 计划中保留损坏的目标，正式准备时展示具体解析错误。
        return !matches!(batch::json_changes(previous.as_deref(), draft), Ok((false, false)));
    }
    if draft.motion.dirty || draft.source_glb_edits.scene_version(&relative).is_some() { return true; }
    let Some(basis) = draft.source_glb_edits.placement_basis(&relative) else { return true; };
    basis.needs_binding_repair || !MainPlacementBasis::capture(&draft.placements, &draft.object_folders)
        .is_ok_and(|snapshot| basis.matches(&snapshot))
}

async fn canvases(io: SceneIo, tools: Option<TerrainTools>, root: &Path, draft: &EditorSceneDraft,
    doc: &SaveDocument, files: &mut Vec<SaveFile>) -> Result<(), DraftSaveError> {
    let mut append = |view: &EditorSceneDraft| -> Result<(), DraftSaveError> {
        let mut writes = Vec::new();
        batch::prepare_canvas_writes(io, root, view, &mut writes)?;
        files.extend(writes.into_iter().map(|write| SaveFile::planned(doc.clone(), write.path, "场景关联资源")));
        Ok(())
    };
    append(draft)?;
    if let Some(tools) = tools && draft.manifest.terrains.is_some() {
        let (_, views, _) = terrain_documents::prepare(draft, tools).await?;
        for view in &views { append(view)?; }
    }
    Ok(())
}
