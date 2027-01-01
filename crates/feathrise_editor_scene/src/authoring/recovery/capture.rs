//! 活动和停放文档共享一次分帧预算。快照换代后将旧记录交给原作者退役队列。

use super::{Sources, active_ready, busy};
use crate::{
    authoring::{AuthoringRetirement, EditorAuthoringSession, EditorCommand, EditorSceneDraft,
        placement_append::CAPTURE_BUDGET, placement_deletion::PlacementDeletionIdentity,
        placement_folders::{self, PlacementFolders}, save::PlacementSaveCapture},
    resources::SceneEditorState, ui::scene_documents::SceneDocuments,
};
use bevy::prelude::*;
use feathrise_editor_core::recovery::{DraftCapture, DraftPayload};
use feathrise_editor_scene_model::{io::publish::placement_documents_equal, source_glbs::SourceGlbIdentity};
use feathrise_scene_content::{SceneEnvironmentDescriptor, SceneId, ScenePlacementsAsset};
use std::{collections::{BTreeMap, BTreeSet, VecDeque}, sync::Arc};

const OTHER_EDITS: &str = "场景含尚不能完整恢复的编辑（地形、水域、植被、传送点、场景动画或源文件），请先手动保存";

struct Frozen {
    placements: ScenePlacementsAsset,
    folders: Arc<PlacementFolders>,
    environment: Option<SceneEnvironmentDescriptor>,
}

impl Frozen {
    fn encode(&self, sources: &Sources) -> Result<DraftPayload, String> {
        let paths = sources.files()?;
        let mut json = placement_folders::write_json(&self.placements, &self.folders)?;
        json["path"] = sources.path.clone().into();
        if let Some(environment) = &self.environment {
            environment.validate()?;
            json["environment"] = serde_json::to_value(environment).map_err(|e| e.to_string())?;
        }
        let bytes = serde_json::to_vec(&json).map_err(|e| e.to_string())?;
        // SDK 对部分字段有缺省与省略规则，写入恢复区前必须证实原作者记录可无损往返。
        let roundtrip = serde_json::from_slice(&bytes).map_err(|e| e.to_string())?;
        if !placement_documents_equal(&self.placements, &roundtrip) {
            return Err("场景摆放含不能无损恢复的字段，请先手动保存".into());
        }
        Ok(DraftPayload { bytes, sources: paths })
    }
}

enum Snapshot {
    Pending,
    // 本次接管的副本已经落盘。只保留身份，未编辑时不再分帧复制全部摆放。
    Adopted,
    Ready(Result<Arc<Frozen>, String>),
}

struct Capture {
    revision: u64,
    document: PlacementDeletionIdentity,
    author: (u64, u64, u64, u64),
    glbs: SourceGlbIdentity,
    sources: Sources,
    history: Arc<()>,
    checked: usize,
    records: PlacementSaveCapture,
    snapshot: Snapshot,
}

fn version(session: &EditorAuthoringSession) -> (u64, u64, u64, u64) {
    (session.revision, session.placement_structure_revision, session.placement_derived_pose_revision,
        session.successful_save_sequence)
}

impl Capture {
    fn matches(&self, session: &EditorAuthoringSession, draft: &EditorSceneDraft) -> bool {
        // 接管时撤销、重做均为空。切签拆分全局历史会重建空栈，不改变原稿；
        // 一旦有命令或发生冷载换代，仍须重新采集。未完成的快照始终严格比较历史身份。
        let same_history = Arc::ptr_eq(&self.history, session.undo.revision())
            || matches!(self.snapshot, Snapshot::Adopted) && session.undo.is_empty()
                && session.redo.is_empty() && !session.undo.saved_start();
        self.author == version(session) && self.document.matches(&session.placement_deletions)
            && self.glbs == draft.source_glb_edits.identity() && same_history
            && self.sources == Sources::current(draft)
    }

    fn complete_for(&self, session: &EditorAuthoringSession, draft: &EditorSceneDraft) -> bool {
        matches!(self.snapshot, Snapshot::Adopted | Snapshot::Ready(Ok(_))) && self.matches(session, draft)
    }

    fn step(&mut self, session: &EditorAuthoringSession, draft: &EditorSceneDraft) {
        // 不持久化命令。只判定当前草稿是否还承担其他文档的保存责任，防止把半笔操作报成成功。
        let end = (self.checked + CAPTURE_BUDGET).min(session.undo.len());
        if draft.pruned_unrecoverable || draft.motion.dirty || !draft.source_glb_edits.is_empty() || !draft.glb_deletions.is_empty()
            || draft.domain_dirty() || session.sparse_terrain_dirty || draft.stored_terrain_edits()
            || draft.terrain_dirty || draft.surface_dirty || draft.puddles_dirty || draft.boundaries_dirty
            || !draft.vegetation_dirty_layers.is_empty() || !draft.vegetation_author_dirty_layers.is_empty()
            // 初次登记水域会把旧画布全层标脏。真实水编辑仍由当前命令或已退役前缀拦截。
            || !draft.water_catalog_registration_required && !draft.water_dirty_layers.is_empty()
            || session.undo.entries()[self.checked..end].iter().any(|entry| !supported(entry))
        {
            self.snapshot = Snapshot::Ready(Err(OTHER_EDITS.into()));
            return;
        }
        self.checked = end;
        if end < session.undo.len() || self.records.step_records(session).is_none() { return; }
        let (placements, _) = self.records.take(&draft.placements);
        self.snapshot = Snapshot::Ready(Ok(Arc::new(Frozen {
            placements, folders: draft.object_folders.clone(),
            environment: draft.environment_dirty.then(|| draft.manifest.environment.clone()),
        })));
    }
}

pub(in crate::authoring) fn supported(entry: &EditorCommand) -> bool {
    use EditorCommand::*;
    match entry.unscoped() {
        PlacementAdded(_) | PlacementRemoved { .. } | PlacementChanged { .. } | SceneObjectsChanged(_)
            | PlacementFolderAdded(_) | PlacementFolderRemoved(_) | PlacementFolderMoved(_) | EnvironmentChanged { .. } => true,
        BuildingTerrainChanged(change) => change.heights.is_empty(),
        BuildingSparseTerrainChanged(change) => change.heights.is_empty(),
        CourtyardBatch(change) => change.glb_delete.is_none(),
        _ => false,
    }
}

#[derive(Resource, Default)]
pub(crate) struct Captures {
    serial: u64,
    scenes: BTreeMap<SceneId, Capture>,
    waiting: VecDeque<SceneId>,
    /// 正式保存后可能在下一次采样前关闭标签。此时仍要通知公共层退役本次持有的旧稿。
    pub(in crate::authoring) saved: BTreeSet<SceneId>,
}

impl Captures {
    fn begin(&mut self, session: &EditorAuthoringSession, draft: &EditorSceneDraft, snapshot: Snapshot) -> Capture {
        self.serial = self.serial.wrapping_add(1);
        Capture {
            revision: self.serial, document: session.placement_deletions.identity(),
            author: version(session), glbs: draft.source_glb_edits.identity(), sources: Sources::current(draft),
            history: session.undo.revision().clone(), checked: 0, records: default(), snapshot,
        }
    }
}

/// 在同一次独占采用内记下完整身份。场景视图可能仍在更新，不能等下一次可采时才认领。
pub(super) fn adopted(world: &mut World) -> u64 {
    world.init_resource::<Captures>();
    world.resource_scope(|world, mut state: Mut<Captures>| {
        let session = world.resource::<EditorAuthoringSession>();
        let draft = session.draft.as_ref().expect("已接管场景");
        let capture = state.begin(session, draft, Snapshot::Adopted);
        let revision = capture.revision;
        if let Some(old) = state.scenes.insert(draft.scene_id.clone(), capture) {
            world.get_resource_or_init::<AuthoringRetirement>().push(old);
        }
        revision
    })
}

#[cfg(feature = "validation")]
pub(crate) fn current_capture(world: &World) -> Option<u64> {
    let session = world.get_resource::<EditorAuthoringSession>()?;
    let draft = session.draft.as_ref()?;
    let capture = world.get_resource::<Captures>()?.scenes.get(&draft.scene_id)?;
    capture.complete_for(session, draft).then_some(capture.revision)
}

/// 公共层周期性取证，尚未完成的场景不报为干净。同一修订重试只复制快照句柄。
pub(super) fn collect(world: &mut World, out: &mut Vec<DraftCapture>) {
    // 历史交接会临时移出停放文档或它的撤销栈。此刻既不能判断已关签，也不能产生半份快照。
    if world.get_resource::<SceneDocuments>().is_some_and(super::transferring) { return; }
    let active = active_ready(world);
    world.init_resource::<Captures>();
    world.resource_scope(|world, mut state: Mut<Captures>| {
        let mut previous = std::mem::take(&mut state.scenes);
        let mut saved = std::mem::take(&mut state.saved);
        state.waiting.clear();
        let current = world.get_resource::<EditorAuthoringSession>()
            .map(|session| (session, active.then(|| world.resource::<SceneEditorState>().dirty)));
        let parked = world.get_resource::<SceneDocuments>().into_iter()
            .flat_map(|docs| docs.parked.values()).map(|doc| (&doc.session, Some(doc.dirty)));
        let mut stepped = false;
        for (session, dirty) in current.into_iter().chain(parked) {
            let Some(draft) = session.draft.as_ref() else { continue; };
            let id = &draft.scene_id;
            let receipt = saved.remove(id);
            let Some(dirty) = dirty.filter(|_| !busy(session)) else {
                // 同图尚在但忙，等可读取当前状态或确实关签后再判断旧回执。
                if receipt { state.saved.insert(id.clone()); }
                // 忙态不发布。保留同一版本的完整快照，避免恢复可读后再次编码整份场景。
                if previous.get(id).is_some_and(|old| old.complete_for(session, draft)) {
                    state.scenes.insert(id.clone(), previous.remove(id).unwrap());
                }
                continue;
            };
            let key = id.as_str().to_owned();
            if (!dirty && !session.has_scene_data_changes()) || session.current_draft_is_unedited_load_migration() {
                out.push(DraftCapture { key, revision: session.revision, encode: None });
                continue;
            }
            let mut capture = if previous.get(id).is_some_and(|old| old.matches(session, draft)) {
                previous.remove(id).unwrap()
            } else {
                state.begin(session, draft, Snapshot::Pending)
            };
            if !stepped && matches!(capture.snapshot, Snapshot::Pending) {
                capture.step(session, draft);
                stepped = true;
            }
            match &capture.snapshot {
                Snapshot::Ready(result) => {
                    let result = result.clone();
                    let sources = capture.sources.clone();
                    out.push(DraftCapture { key, revision: capture.revision,
                        encode: Some(Box::new(move || result?.encode(&sources))) });
                }
                Snapshot::Pending => state.waiting.push_back(id.clone()),
                Snapshot::Adopted => {}
            }
            state.scenes.insert(id.clone(), capture);
        }
        out.extend(saved.into_iter().map(|id| DraftCapture {
            key: id.as_str().to_owned(), revision: 0, encode: None,
        }));
        if !previous.is_empty() { world.get_resource_or_init::<AuthoringRetirement>().push(previous); }
    });
}

/// 场景再大也只为一份文档推进一段原保存快照。换代的半成品不能沿用已复制的前缀。
pub(crate) fn advance(state: Option<ResMut<Captures>>, active: Option<Res<EditorAuthoringSession>>,
    docs: Option<Res<SceneDocuments>>, mut retire: ResMut<AuthoringRetirement>) {
    let Some(mut state) = state.filter(|s| !s.waiting.is_empty()) else { return; };
    let id = state.waiting.pop_front().unwrap();
    let session = active.as_deref().filter(|s| s.draft.as_ref().is_some_and(|d| d.scene_id == id))
        .or_else(|| docs.as_ref()?.parked.get(&id).map(|doc| &doc.session));
    let Some(capture) = state.scenes.get_mut(&id) else { return; };
    if !matches!(capture.snapshot, Snapshot::Pending) { return; }
    let Some((session, draft)) = session.and_then(|s| Some((s, s.draft.as_ref()?)))
        .filter(|(s, d)| !busy(s) && d.scene_id == id && capture.matches(s, d))
    else {
        retire.push(state.scenes.remove(&id));
        return;
    };
    capture.step(session, draft);
    if matches!(capture.snapshot, Snapshot::Pending) { state.waiting.push_back(id); }
}
