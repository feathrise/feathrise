//! 文件清单是保存事务的单向投影。仅原任务和正式交接门能确认发布或采用。
use super::{DraftSaveError, DraftSaveSuccess};
use crate::authoring::{EditorSceneDraft, water_handoff::WaterFileHandoff};
use crate::ui::scene_documents::SceneDocuments;
use bevy::prelude::*;
use bevy::tasks::{AsyncComputeTaskPool, Task, TaskPool, futures::check_ready};
use feathrise_editor_core::save_report::{SaveDocument, SaveFile, SaveKind, SaveOperation, SaveOwner, SaveState};
use feathrise_editor_core::workspace_asset_root;
use feathrise_editor_scene_model::io::save::SaveBatch;
use feathrise_scene_content::{SceneId, WORLD_ENVIRONMENT_ASSET_PATH};
use feathrise_scene_content::authoring_io::asset_path_collision_key as key;
use feathrise_editor_assets::save_report::FailureReport;
use std::{path::{Path, PathBuf}, sync::{Arc, OnceLock}};

mod plans;
pub(super) use plans::PlanInputs;
pub(crate) use plans::{planned_files, poll_plans, request_plans};
#[cfg(test)]
mod tests;

type Files = Arc<[SaveFile]>;
const STALE_SCENE: &str = "场景保存结果已过期，文件已写入但当前草稿未采用，请确认后重新保存";

#[derive(Resource, Default)]
pub(crate) struct SceneSaveReport {
    generation: u64,
    scene_generation: u64,
    global: Option<(u64, Files)>,
    plans: plans::Plans,
    latest: Option<Files>,
    active: Option<Arc<SceneBatchReport>>,
    waiting: Option<(SceneId, Files)>,
    diagnostic: Option<Task<(u64, Files)>>,
    sparse: Option<SaveFile>,
}

/// 保存前、发布中、正式交接完成只交换不可变结果。稳定帧读者可按 Arc 身份跳过整表。
#[cfg(test)]
pub(super) fn latest_files(world: &World) -> Option<&Files> {
    let report = world.get_resource::<SceneSaveReport>()?;
    if report.scene_generation == report.generation {
        report.scene_files().map(|(_, files)| files)
    } else {
        report.global_files().map(|(_, files)| files)
    }
}

fn scene_document(scene: &SceneId, docs: Option<&SceneDocuments>, revision: u64, ticket: u64) -> SaveDocument {
    let owner = docs.and_then(|docs| docs.sessions.identity(scene))
        .map_or(SaveOwner::Project, |id| SaveOwner::Session(Arc::downgrade(id)));
    SaveDocument { kind: SaveKind::Scene, key: scene.as_str().into(), owner, revision, ticket }
}

fn global_file(root: &Path, revision: u64, ticket: u64) -> SaveFile {
    let key = PathBuf::from(WORLD_ENVIRONMENT_ASSET_PATH);
    let path = root.join(&key);
    let doc = SaveDocument { kind: SaveKind::Global, key, owner: SaveOwner::Project, revision, ticket };
    SaveFile::planned(doc, path, "全局环境")
}

fn sparse_file(draft: &EditorSceneDraft, document: SaveDocument) -> Option<SaveFile> {
    let path = draft.terrain_manifest().terrain.height_path.as_ref()?;
    Some(SaveFile::planned(document, workspace_asset_root().join(path), "稀疏地形高度"))
}

impl SceneSaveReport {
    /// 场景可以仍在等待摆放采用，同时独立全局已经写完。两侧沿用同一受理序列，
    /// 但相互不覆盖，迟到的场景采用或诊断仍交给原场景观察者。
    pub(crate) fn scene_files(&self) -> Option<(u64, &Files)> {
        let files = self.active.as_ref().and_then(|batch| batch.running.get()).or(self.latest.as_ref())?;
        Some((self.scene_generation, files))
    }

    pub(crate) fn global_files(&self) -> Option<(u64, &Files)> {
        self.global.as_ref().map(|(generation, files)| (*generation, files))
    }

    /// 场景、全局和高度任务各有本地票据，甚至可能同号。只有一笔新的作者请求才换代。
    #[cfg(test)]
    pub(crate) fn request_generation(&self) -> u64 { self.generation }

    fn begin_scene(&mut self, document: &SaveDocument) -> Option<SaveFile> {
        let sparse = self.sparse.take().filter(|row| row.document.owner == document.owner
            && row.document.key == document.key && row.document.revision == document.revision);
        if sparse.is_none() { self.generation = self.generation.wrapping_add(1); }
        self.scene_generation = self.generation;
        sparse
    }

    pub(super) fn begin(&mut self, draft: &EditorSceneDraft, docs: Option<&SceneDocuments>,
        revision: u64, global: Option<u64>, ticket: u64) -> Arc<SceneBatchReport> {
        let document = scene_document(&draft.scene_id, docs, revision, ticket);
        let sparse = self.begin_scene(&document);
        if let Some(revision) = global {
            self.plans.observe_global(SaveKind::Scene, revision, ticket, SaveState::Running);
        }
        let batch = Arc::new(SceneBatchReport {
            document, global, sparse, main: OnceLock::new(), running: OnceLock::new(), finished: OnceLock::new(),
        });
        self.waiting = None;
        self.latest = None;
        self.active = Some(batch.clone());
        batch
    }

    /// 取原事务冻结的资产根和相对路径。允许同会话的新修订，拒绝同名场景关闭重开前的旧票。
    pub(super) fn main_glb(&self, ticket: u64, scene: &SceneId, docs: Option<&SceneDocuments>) -> Option<&super::SceneGlbWritten> {
        let batch = self.active.as_ref()?;
        if batch.document != scene_document(scene, docs, batch.document.revision, ticket) { return None; }
        batch.main.get()
    }

    /// 已过期的批次仍可能完成磁盘替换，但不能把本次正式交接或新会话的成功授予它。
    pub(super) fn finish(&mut self, ticket: u64, adopted: bool, handoff: Option<&SceneId>) {
        let Some(batch) = self.active.as_ref().filter(|batch| batch.document.ticket == ticket) else { return; };
        let Some(outcome) = batch.finished.get() else { return; };
        if let Some(revision) = batch.global {
            self.plans.observe_global(SaveKind::Scene, revision, ticket,
                if adopted { SaveState::Written } else { SaveState::Skipped });
        }
        self.latest = Some(if !adopted {
            outcome.stale.clone()
        } else if let Some(scene) = handoff {
            self.waiting = Some((scene.clone(), outcome.written.clone()));
            outcome.handoff.clone()
        } else {
            outcome.written.clone()
        });
        self.active = None;
    }

    pub(super) fn settle(&mut self, gate: &WaterFileHandoff) {
        if let Some(task) = &mut self.diagnostic && let Some((generation, files)) = check_ready(task) {
            self.diagnostic = None;
            if self.scene_generation == generation { self.latest = Some(files); }
        }
        let Some((scene, _)) = &self.waiting else { return; };
        if !gate.pending_for(scene, 0, 0) {
            self.latest = self.waiting.take().map(|(_, files)| files);
        } else if self.diagnostic.is_none() && let Some(reason) = gate.unresolved_reason_for(scene)
            && let Some(pending) = self.latest.clone()
        {
            // 建门失败和后续运行时失败都由同一个正式门给出原因。只在失败时后台补齐详情，
            // 已采用的全局项和高度首段保持原结果。重试换代后不再接收这份诊断。
            let reason = reason.to_owned();
            let generation = self.scene_generation;
            let retired = self.waiting.take();
            self.diagnostic = Some(AsyncComputeTaskPool::get_or_init(TaskPool::new).spawn(async move {
                drop(retired);
                let mut files = pending.to_vec();
                for row in &mut files {
                    if row.state == SaveState::PendingAdoption { row.detail = Some(reason.clone()); }
                }
                (generation, files.into())
            }));
        }
    }

    pub(super) fn global(&mut self, revision: u64, ticket: u64, state: SaveState, error: Option<&DraftSaveError>) {
        // 未受理的预检也有独立回执。稀疏高度写完后续存全局，仍属于原始这一笔。
        if self.sparse.is_none() && (state == SaveState::Running || (ticket == 0 && state == SaveState::Failed)) {
            self.generation = self.generation.wrapping_add(1);
        }
        let root = workspace_asset_root();
        let mut row = global_file(&root, revision, ticket);
        row.state = if error.is_some() { SaveState::Failed } else { state };
        self.plans.observe_global(SaveKind::Global, revision, ticket, row.state);
        if row.state == SaveState::PendingAdoption { row.detail = Some(super::global::STALE_GLOBAL.into()); }
        let mut files = self.sparse.clone().into_iter().chain([row]).collect::<Vec<_>>();
        if let Some(error) = error { failed(&mut files, error); }
        if self.sparse.is_some() {
            // 稀疏首段已经通过场景槽观察。后续全局写入只更新这一笔，不另计一次。
            self.latest = Some(files.into());
            if state != SaveState::Running { self.sparse = None; }
        } else {
            self.global = Some((self.generation, files.into()));
        }
    }

    pub(in crate::authoring) fn start_sparse(&mut self, draft: &EditorSceneDraft, docs: Option<&SceneDocuments>,
        revision: u64, ticket: u64) {
        let Some(mut row) = sparse_file(draft, scene_document(&draft.scene_id, docs, revision, ticket)) else { return; };
        self.generation = self.generation.wrapping_add(1);
        self.scene_generation = self.generation;
        row.state = SaveState::Running;
        self.latest = Some(Arc::from([row]));
        self.waiting = None;
        self.sparse = None;
    }

    pub(in crate::authoring) fn finish_sparse(&mut self, ticket: u64, state: SaveState, detail: String, continuing: bool) {
        let Some([file]) = self.latest.as_deref() else { return; };
        if file.document.ticket != ticket || file.state != SaveState::Running || file.document.kind != SaveKind::Scene { return; }
        let mut file = file.clone();
        file.state = state;
        file.detail = Some(detail);
        self.sparse = continuing.then(|| file.clone());
        self.latest = Some(Arc::from([file]));
    }
}

pub(super) struct SceneBatchReport {
    document: SaveDocument,
    global: Option<u64>,
    sparse: Option<SaveFile>,
    main: OnceLock<super::SceneGlbWritten>,
    running: OnceLock<Files>,
    finished: OnceLock<Outcome>,
}

struct Outcome {
    written: Files,
    handoff: Files,
    stale: Files,
}

impl SceneBatchReport {
    // 预检中断才补算待写主件。正常保存直接以事务的实际写项为准，不额外读取摆放或计算摘要。
    fn targets(&self, draft: &EditorSceneDraft, batch: Option<&SaveBatch<'_, '_>>) -> Vec<SaveFile> {
        let root = workspace_asset_root();
        let main = batch.map_or_else(|| plans::main_changed(&root, draft), |batch| {
            let path = batch.root.join(draft.placements_path());
            batch.writes.iter().any(|write| write.path == path)
        });
        let mut files = plans::fixed(draft, &self.document, self.global, false);
        plans::append_models(&mut files, draft, &self.document, &root, main);
        files
    }

    pub(super) fn running(&self, draft: &EditorSceneDraft, batch: &SaveBatch<'_, '_>) {
        let mut planned: std::collections::BTreeMap<_, _> = self.targets(draft, Some(batch)).into_iter()
            .map(|row| (key(&row.path), row)).collect();
        let mut files = self.sparse.clone().into_iter().collect::<Vec<_>>();
        let paths = batch.writes.iter().map(|w| (w.path.clone(), SaveOperation::Write))
            .chain(batch.deletions.iter().map(|d| (batch.root.join(d.relative()), SaveOperation::Delete)));
        for (path, operation) in paths {
            let mut row = planned.remove(&key(&path))
                .unwrap_or_else(|| SaveFile::planned(self.document.clone(), path.clone(), "场景关联资源"));
            row.path = path;
            row.operation = operation;
            row.state = SaveState::Running;
            files.push(row);
        }
        let _ = self.main.set(super::SceneGlbWritten { root: batch.root.to_owned(), source: draft.placements_path() });
        let _ = self.running.set(files.into());
    }

    pub(super) fn complete(&self, draft: &EditorSceneDraft, result: &Result<DraftSaveSuccess, DraftSaveError>) {
        let mut files = self.running.get().map_or_else(|| {
            let mut files = self.sparse.clone().into_iter().collect::<Vec<_>>();
            files.extend(self.targets(draft, None));
            files
        }, |files| files.to_vec());
        let outcome = match result {
            Ok(success) => {
                for file in &mut files {
                    if file.state != SaveState::Running { continue; }
                    file.state = SaveState::Written;
                    if file.operation == SaveOperation::Delete && !success.glb_deletions.removed_source(&file.path) {
                        file.state = SaveState::Failed;
                        file.detail = Some(success.glb_deletions.failures.join("、"));
                    }
                }
                // 正式场景交接晚于天体快照采用。只有整批身份失效时，全局项才也处于待采用。
                let written = Files::from(files);
                let mut pending = written.to_vec();
                let mut stale = written.to_vec();
                for (row, expired) in pending.iter_mut().zip(&mut stale).skip(usize::from(self.sparse.is_some())) {
                    if row.operation == SaveOperation::Delete { continue; }
                    if row.document.kind != SaveKind::Global { row.state = SaveState::PendingAdoption; }
                    expired.state = SaveState::PendingAdoption;
                    expired.detail = Some(STALE_SCENE.into());
                }
                Outcome { written, handoff: pending.into(), stale: stale.into() }
            }
            Err(error) => {
                failed(&mut files, error);
                let written = Files::from(files);
                Outcome { handoff: written.clone(), stale: written.clone(), written }
            }
        };
        let _ = self.finished.set(outcome);
    }
}

fn failed(files: &mut Vec<SaveFile>, error: &DraftSaveError) {
    let transaction = error.transaction();
    // 目录、外部作者文档或未改动的主 GLB 也可作为依赖阻止另一个写项。应指向实际冲突来源。
    if let Some(path) = error.conflict_path().or(error.read_failure_path())
        && !files.iter().any(|file| key(&file.path) == key(path))
        && let Some(row) = files.iter().find(|row| row.document.kind == SaveKind::Scene && row.state != SaveState::Written) {
        files.push(SaveFile::planned(row.document.clone(), path.to_owned(), "场景关联文档"));
    }
    let single = files.iter().filter(|row| row.state != SaveState::Written).count() == 1;
    let evidence = FailureReport::new(transaction, error.conflict_path(), error.read_failure_path(), single);
    for row in files.iter_mut() {
        if row.state == SaveState::Written { continue; } // 先完成的稀疏高度事务不参加后续场景回滚。
        row.state = evidence.state(&row.path);
        row.detail = match row.state {
            SaveState::Failed if error.read_failure_path().is_some() => Some(error.to_string()),
            SaveState::Failed => Some(evidence.describe(&error.to_string())),
            SaveState::Uncertain | SaveState::Conflict => Some(error.to_string()),
            _ => None,
        };
    }
    if !evidence.has_target() && let Some(row) = files.iter_mut().find(|file| file.state == SaveState::Skipped) {
        row.detail = Some(error.to_string()); // 整批预检失败时没有单项故障证据，所有写入都未执行。
    }
}
