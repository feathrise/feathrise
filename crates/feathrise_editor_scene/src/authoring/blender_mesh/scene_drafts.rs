//! Blender 交接前只认领目标 GLB 的场景草稿，活跃和停放文档沿用同一个来源事务。

use std::{collections::BTreeMap, path::{Path, PathBuf}, sync::{Arc, Weak}};

use bevy::{prelude::*, tasks::{AsyncComputeTaskPool, IoTaskPool, Task, futures::check_ready}};
use feathrise_editor_file_access::receipt_relative_path;
use feathrise_editor_project_browser_model::file_operations::path_key;
use feathrise_editor_scene_model::{io::SceneIo, source_glbs::{SourceGlbIdentity, deletion::GlbDeletion}};
use feathrise_scene_content::{ContentAuthorLock, SceneId, ScenePlacementsAsset, authoring_io::bytes_hash};
use feathrise_scene_save::authoring_transaction::commit_prepared_writes_checked;

use crate::{authoring::{
    AuthoringRetirement, EditorAuthoringSession, EditorSceneDraft,
    load::MainSceneGlb,
    placement_deletion::PreparedPlacementDeletions,
    resources::PlacementPreviewHandoffSnapshot,
    save::PlacementSaveCapture,
    source_glbs::{SourceGlbEdits, SourceGlbSave},
    water_handoff::WaterFileHandoff,
}, resources::SceneEditorState, ui::scene_documents::SceneDocuments};

mod main_file;
mod history;
pub(super) use history::HistoryPreparation;
mod model_save;
pub(super) use model_save::adopt_model_save;

#[derive(Clone, PartialEq, Eq)]
struct Slot {
    scene: SceneId,
    parked: bool,
}

impl Slot {
    fn find(world: &World, scene: &SceneId) -> Option<Self> {
        if world.get_resource::<EditorAuthoringSession>().and_then(|session| session.draft.as_ref())
            .is_some_and(|draft| &draft.scene_id == scene)
        {
            Some(Self { scene: scene.clone(), parked: false })
        } else {
            world.get_resource::<SceneDocuments>()?.parked.get(scene)?;
            Some(Self { scene: scene.clone(), parked: true })
        }
    }

    fn session<'w>(&self, world: &'w World) -> Option<&'w EditorAuthoringSession> {
        let session = if self.parked {
            &world.get_resource::<SceneDocuments>()?.parked.get(&self.scene)?.session
        } else {
            world.get_resource::<EditorAuthoringSession>()?
        };
        (session.draft.as_ref()?.scene_id == self.scene).then_some(session)
    }

    fn set_saving(&self, world: &mut World, saving: bool) {
        if self.parked {
            world.resource_mut::<SceneDocuments>().parked.get_mut(&self.scene).unwrap().session.saving = saving;
        } else {
            world.resource_mut::<EditorAuthoringSession>().saving = saving;
        }
    }
}

struct Owner {
    slot: Slot,
    path: String,
    main_file: bool,
}

struct FileVersion {
    scene: SceneId,
    document: Option<Arc<()>>,
    data: Option<feathrise_editor_scene_model::source_glbs::SourceGlbVersion>,
    // 主文件还承载摆放、文件夹和场景动画，需要防止采用分帧捕获之后的旧版本。
    main: Option<(u64, u64, u64, String)>,
}

impl FileVersion {
    fn capture(world: &World, session: &EditorAuthoringSession, path: &str, main_file: bool) -> Self {
        let draft = session.draft.as_ref().unwrap();
        let document = world.get_resource::<SceneDocuments>().and_then(|docs| docs.sessions.identity(&draft.scene_id));
        Self {
            scene: draft.scene_id.clone(), document: document.cloned(),
            data: draft.source_glb_edits.version(path).cloned(),
            main: main_file.then(|| (session.revision, session.placement_structure_revision,
                session.placement_derived_pose_revision, draft.placement_glb_hash.clone().unwrap())),
        }
    }

    fn matches(&self, current: &Self) -> bool {
        self.scene == current.scene && self.main == current.main
            && same_identity(self.document.as_ref(), current.document.as_ref())
            && match (&self.data, &current.data) {
                (Some(a), Some(b)) => a.same_revision(b),
                (None, None) => true,
                _ => false,
            }
    }
}

// 一张正式主场景文件只有一个文档。普通源文件可同时被不同场景引用，各自持有已确认草稿。
fn open_drafts(world: &World) -> impl Iterator<Item = (Slot, &EditorAuthoringSession, bool)> {
    let active = world.get_resource::<EditorAuthoringSession>().and_then(|session| {
        let scene = session.draft.as_ref()?.scene_id.clone();
        let dirty = world.get_resource::<SceneEditorState>().is_some_and(|editor| editor.dirty);
        Some((Slot { scene, parked: false }, session, dirty))
    });
    let parked = world.get_resource::<SceneDocuments>().into_iter().flat_map(|documents| {
        documents.parked.iter().map(|(scene, snapshot)|
            (Slot { scene: scene.clone(), parked: true }, &snapshot.session, snapshot.dirty))
    });
    active.into_iter().chain(parked)
}

pub(crate) fn matches_path(actual: &str, wanted: &str) -> bool {
    actual == wanted || path_key(Path::new(actual)) == path_key(Path::new(wanted))
}

fn main_path(draft: &EditorSceneDraft, relative: &str) -> Option<String> {
    draft.placement_glb_hash.as_ref()?;
    let path = draft.placements_path();
    matches_path(&path, relative).then_some(path)
}

pub(super) fn source_scene(world: &World, root: &Path, path: &Path) -> Option<(SceneId, String)> {
    let relative = receipt_relative_path(root, path)?;
    open_drafts(world).find_map(|(slot, session, _)|
        Some((slot.scene, main_path(session.draft.as_ref()?, &relative)?)))
}

/// 主场景的 Blender 最终导出也经过同一个历史准备和采用边界。
pub(super) fn poll_main_file(
    world: &mut World, scene: &SceneId, path: &str, file: &mut Option<MainSceneGlb>, history: &mut HistoryPreparation,
    verify_target: impl FnOnce(&World) -> Result<(), String>,
) -> Option<Result<(), String>> {
    let slot = Slot::find(world, scene);
    let Some(slot) = slot else {
        if transitioning(world) { return None; }
        return Some(Err("原主场景文档已关闭或更换".into()));
    };
    if let Err(error) = verify_target(world) { return Some(Err(error)); }
    let owner = Owner { slot, path: path.to_owned(), main_file: true };
    let prepared = history.poll(world, std::slice::from_ref(&owner), file.as_ref())?;
    Some(prepared.and_then(|()| main_file::adopt_main(
        world, &owner.slot, path, file.take().expect("已准备 Blender 最终导出"),
        history.take().pop().expect("已准备一个主场景历史"), None, Vec::new(), false,
    )))
}

fn active_revision(world: &World) -> Option<(SceneId, u64, u64, u64, Option<Arc<()>>)> {
    let session = world.get_resource::<EditorAuthoringSession>()?;
    let scene = session.draft.as_ref()?.scene_id.clone();
    let document = world.get_resource::<SceneDocuments>().and_then(|docs| docs.sessions.identity(&scene)).cloned();
    Some((scene, session.revision, session.placement_structure_revision, session.placement_derived_pose_revision, document))
}

fn transitioning(world: &World) -> bool {
    world.get_resource::<SceneDocuments>().is_some_and(|docs|
        docs.history_task.is_some() || docs.pending_history.is_some() || docs.preparing_target.is_some()
            || docs.closing.is_some() || docs.close_requested.is_some())
        || world.get_resource::<SceneEditorState>().is_some_and(|editor|
            editor.close_requested || editor.pending_scene_transition.is_some() || editor.scene_transition_in_progress)
}

struct MainCapture {
    owner: Slot,
    path: String,
    placement: PlacementSaveCapture,
}

struct CheckedMain {
    owner: Slot,
    relative: String,
    basis: MainSceneGlb,
    desired: ScenePlacementsAsset,
    previews: Vec<PlacementPreviewHandoffSnapshot>,
}

pub(super) struct Inspection {
    root: PathBuf,
    pub(super) model_receipt: Option<Arc<[u8]>>,
    relative: Option<String>,
    active: Option<(SceneId, u64, u64, u64, Option<Arc<()>>)>,
    parked: Option<Arc<()>>,
    owners: Vec<Owner>,
    versions: Vec<FileVersion>,
    capture: Option<MainCapture>,
    checking_main: Option<Task<Result<Option<CheckedMain>, String>>>,
    main: Option<CheckedMain>,
}

pub(super) fn verify_source_access(world: &World, path: &Path) -> Result<(), String> {
    if transitioning(world) { return Err("请等待场景文档交接完成".into()); }
    if crate::ui::scene_source_glb::preparing_file_write(world, path) {
        return Err("请等待此 GLB 的源文件操作完成".into());
    }
    Ok(())
}

/// 只读复制不认领或改写作者历史。原件和副本共用一次盘点，两个地址都不能有未落盘的来源。
pub(super) struct CopyInspection {
    root: PathBuf,
    paths: [PathBuf; 2],
    active: Option<(SourceGlbIdentity, Weak<BTreeMap<String, GlbDeletion>>)>,
    parked: Option<Arc<()>>,
    next: Option<SceneId>,
    task: Option<Task<Result<(), String>>>,
}

impl CopyInspection {
    pub(super) fn new(root: &Path, source: &Path, destination: &Path) -> Self {
        Self {
            root: root.to_owned(), paths: [path_key(source), path_key(destination)],
            active: None, parked: None, next: None, task: None,
        }
    }

    pub(super) fn poll(&mut self, world: &World) -> Result<bool, String> {
        use std::ops::Bound::{Excluded, Unbounded};

        for path in &self.paths { verify_source_access(world, path)?; }
        let session = world.resource::<EditorAuthoringSession>();
        let draft = session.draft.as_ref().ok_or("原场景已关闭")?;
        let parked = world.get_resource::<SceneDocuments>().map(|docs| &docs.parked);
        let matches = |path: &str| self.paths.contains(&path_key(&self.root.join(path)));
        let check_scene = |session: &EditorAuthoringSession, draft: &EditorSceneDraft| -> Result<(), String> {
            if draft.placement_glb_hash.is_some() && matches(&draft.placements_path()) {
                return Err("主场景 GLB 不能作为独立摆放源复制".into());
            }
            if session.saving && draft.terrain_dirty && matches(&draft.manifest.terrain.glb_path) {
                return Err("请等待此 GLB 的场景保存完成".into());
            }
            Ok(())
        };
        check_scene(session, draft)?;
        // 至多一个后台任务。快照换代后忽略旧回执，普通摆放位姿和历史变化不触发重新盘点。
        let result = if let Some(task) = &mut self.task {
            let Some(result) = check_ready(task) else { return Ok(false); };
            self.task = None;
            result
        } else { Ok(()) };
        let active = (draft.source_glb_edits.identity(), Arc::downgrade(&draft.glb_deletions));
        let revision = parked.map(|p| p.revision());
        let mut batch = Vec::new();
        let mut capture = |draft: &EditorSceneDraft| {
            if !draft.source_glb_edits.is_empty() || !draft.glb_deletions.is_empty() {
                batch.push((draft.source_glb_edits.clone(), draft.glb_deletions.clone()));
            }
        };
        if !self.active.as_ref().is_some_and(|(edits, pending)| edits == &active.0 && pending.ptr_eq(&active.1))
            || !same_identity(self.parked.as_ref(), revision)
        {
            self.active = Some(active);
            self.parked = revision.cloned();
            self.next = parked.and_then(|p| p.first_key_value()).map(|(scene, _)| scene.clone());
            capture(draft);
        } else {
            result?;
        }
        // 和停放场景源文件删除检查一样按帧推进，只取共享快照，不在输入帧遍历路径。
        if let Some(parked) = parked {
            for _ in 0..16 {
                let Some(scene) = self.next.take() else { break; };
                let session = &parked[&scene].session;
                if let Some(draft) = &session.draft {
                    check_scene(session, draft)?;
                    capture(draft);
                }
                self.next = parked.range((Excluded(scene), Unbounded)).next().map(|(scene, _)| scene.clone());
            }
        }
        if batch.is_empty() { return Ok(self.next.is_none()); }
        let (root, paths) = (self.root.clone(), self.paths.clone());
        self.task = Some(AsyncComputeTaskPool::get().spawn(async move {
            let matches = |path: &str| paths.contains(&path_key(&root.join(path)));
            for (edits, pending) in batch {
                if pending.values().any(|deletion| matches(deletion.relative())) {
                    return Err("目标 GLB 有待执行的源文件删除，请先撤销删除".into());
                }
                if edits.paths().any(|path| matches(path)) {
                    return Err("请先保存或放弃场景中的源 GLB 草稿".into());
                }
            }
            Ok(())
        }));
        Ok(false)
    }
}

/// 盘点只按一次打开请求和一个目标路径展开。主场景摆放分帧捕获后在后台和磁盘比对。
pub(super) fn inspect(world: &World, root: &Path, path: &Path) -> Result<Inspection, String> {
    let relative = receipt_relative_path(root, path);
    let mut inspection = Inspection {
        root: root.to_owned(), model_receipt: None, relative: relative.clone(), active: active_revision(world),
        parked: world.get_resource::<SceneDocuments>().map(|documents| documents.parked.revision().clone()),
        owners: Vec::new(), versions: Vec::new(), capture: None, checking_main: None, main: None,
    };
    let Some(relative) = relative else { return Ok(inspection); };
    verify_source_access(world, path)?;
    for (slot, session, dirty) in open_drafts(world) {
        let Some(draft) = session.draft.as_ref() else { continue; };
        if session.saving && crate::ui::file_manager::scene_save_may_write(root, draft, path) {
            return Err("请等待此 GLB 的场景保存完成".into());
        }
        if draft.glb_deletions.values().any(|deletion| matches_path(deletion.relative(), &relative)) {
            return Err("目标 GLB 有待执行的源文件删除，请先撤销删除".into());
        }
        if let Some(path) = main_path(draft, &relative) {
            inspection.versions.push(FileVersion::capture(world, session, &path, true));
            main_file::verify_history(session, &path, true)?;
            if dirty || draft.motion.dirty || draft.source_glb_edits.version(&path).is_some() {
                if inspection.capture.is_some() { return Err("多个场景文档使用同一个主 GLB".into()); }
                inspection.capture = Some(MainCapture { owner: slot, path, placement: PlacementSaveCapture::default() });
            }
        } else {
            // 一笔联合变更全部撤销后，两份工作副本都可能为空，重做仍会同时写两个来源。
            main_file::verify_history(session, &relative, false)?;
            let mut staged = draft.source_glb_edits.paths().filter(|path| matches_path(path, &relative));
            let Some(path) = staged.next() else { continue; };
            if staged.next().is_some() { return Err("场景内有多个路径别名指向同一 GLB 草稿，不能分别写入".into()); }
            inspection.versions.push(FileVersion::capture(world, session, path, false));
            inspection.owners.push(Owner { slot, path: path.clone(), main_file: false });
        }
    }
    Ok(inspection)
}

/// 原地出件或保存确认已改写文件，才失效外链的旧重做版本。未写盘退出、取消、单件另存均不清历史。
pub(super) fn poll_external_history(
    world: &mut World, root: &Path, path: &Path, history: &mut HistoryPreparation,
) -> Option<Result<(), String>> {
    // 标签后台切换时历史暂时不在活动或停放槽；关闭请求本身不妨碍采用，不能与保存门互等。
    if world.get_resource::<SceneDocuments>().is_some_and(|docs| docs.history_task.is_some() || docs.pending_history.is_some()) {
        return None;
    }
    let Some(relative) = receipt_relative_path(root, path) else { return Some(Ok(())); };
    let mut owners = Vec::new();
    for (slot, session, _) in open_drafts(world) {
        let Some(draft) = &session.draft else { continue; };
        if main_path(draft, &relative).is_some() { continue; } // 主场景采用会连同摆放、目录和动画一起整理。
        if !session.undo.touches_glb_source(&relative) && !session.redo.touches_glb_source(&relative) { continue; }
        if session.saving { return None; }
        if draft.source_glb_edits.paths().any(|p| matches_path(p, &relative)) {
            return Some(Err("接收 Blender 导出时发现新源草稿，已保留当前版本".into()));
        }
        owners.push(Owner { slot, path: relative.clone(), main_file: false });
    }
    let prepared = history.poll(world, &owners, None)?;
    Some(prepared.and_then(|()| {
        for owner in &owners {
            main_file::verify_preview_source(world, &owner.slot, &owner.path)?;
        }
        for (owner, prepared) in owners.iter().zip(history.take()) {
            main_file::retire_source_draft(world, &owner.slot, &owner.path, prepared)?;
        }
        Ok(())
    }))
}

impl Inspection {
    pub(super) fn has_drafts(&self) -> bool {
        !self.owners.is_empty()
    }

    pub(super) fn verify(&mut self, world: &World) -> Result<(), String> {
        let Some(relative) = &self.relative else { return Ok(()); };
        verify_source_access(world, &self.root.join(relative))?;
        let current = active_revision(world);
        let active_matches = match (&self.active, &current) {
            (None, None) => true,
            (Some((scene, rev, structure, pose, document)), Some((s, r, st, p, d))) =>
                (scene, rev, structure, pose) == (s, r, st, p) && same_identity(document.as_ref(), d.as_ref()),
            _ => false,
        };
        let parked = world.get_resource::<SceneDocuments>().map(|documents| documents.parked.revision());
        if !active_matches || !same_identity(self.parked.as_ref(), parked) {
            // 文档列表或无关对象变化只重新盘点目标路径。确认不能漏掉另一场景新出现的同源草稿。
            let current = inspect(world, &self.root, &self.root.join(relative))?;
            if self.versions.len() != current.versions.len()
                || self.versions.iter().any(|version| !current.versions.iter().any(|now| version.matches(now)))
                || self.capture.as_ref().is_some_and(|c| c.owner.session(world).is_none()) {
                return Err("场景或 GLB 草稿在确认期间已变化，请重新打开".into());
            }
            // 无关修订核对一次后记下现场代次，分帧捕获和后台等待不重复盘点同一现场。
            self.active = current.active;
            self.parked = current.parked;
        }
        Ok(())
    }

    fn verify_owners(&mut self, world: &World) -> Result<(), String> {
        // 已写盘的回执只归提交时的作者文档和目标版本；另一标签的编辑、保存和停放不撤销本次写盘。
        for owner in &mut self.owners {
            let slot = Slot::find(world, &owner.slot.scene).ok_or("原场景文档已关闭或更换")?;
            let session = slot.session(world).ok_or("原场景文档已关闭或更换")?;
            let draft = session.draft.as_ref().unwrap();
            if main_path(draft, &owner.path).is_some() != owner.main_file
                || !self.versions.iter().any(|was| was.scene == owner.slot.scene
                    && was.matches(&FileVersion::capture(world, session, &owner.path, owner.main_file))) {
                return Err("目标 GLB 草稿已变化，已保留当前版本".into());
            }
            main_file::verify_history(session, &owner.path, owner.main_file)?;
            owner.slot = slot;
        }
        Ok(())
    }

    pub(super) fn poll(&mut self, world: &World) -> Option<Result<(), String>> {
        if let Err(error) = self.verify(world) { return Some(Err(error)); }
        if let Some(capture) = &mut self.capture {
            let session = capture.owner.session(world).expect("已核对盘点的文档身份");
            let draft = session.draft.as_ref().unwrap();
            if !capture.placement.step_with(session, |scene, id, root| {
                world.get::<crate::components::EditorPlacedAsset>(root)?;
                PlacementPreviewHandoffSnapshot::from_components(
                    scene, id, root, world.get(root), world.get(root), world.get(root),
                )
            }) {
                return None;
            }
            let mut capture = self.capture.take().unwrap();
            let (desired, previews) = capture.placement.take(&draft.placements);
            let path = self.root.join(&capture.path);
            let expected = draft.placement_glb_hash.clone().unwrap();
            let original = draft.source_glb_edits.placement_basis(&capture.path).cloned();
            let receipt = self.model_receipt.clone();
            let folders = draft.object_folders.clone();
            let edited = draft.motion.dirty || draft.source_glb_edits.version(&capture.path).is_some();
            let read_main_scene_glb = world.resource::<SceneIo>().read_main_scene_glb;
            self.checking_main = Some(IoTaskPool::get().spawn(async move {
                let mut basis = read_main_scene_glb(path, capture.path.clone()).await?;
                AsyncComputeTaskPool::get().spawn(async move {
                    let model_saved = basis.digest != expected;
                    if basis.placements.scene_id != capture.owner.scene
                        || model_saved && receipt.as_deref() != Some(basis.bytes.as_slice()) {
                        return Err("主场景 GLB 磁盘基线已变化，请重新打开场景".into());
                    }
                    // 普通 Ctrl+S 也可由模型标签改写主 GLB。只在成功回执逐字节匹配时用场景旧基线分辨双方修改。
                    let changed = if model_saved && let Some(original) = original {
                        edited || !original.matches(&crate::authoring::source_glbs::MainPlacementBasis::capture(&desired, &folders)?)
                    } else { edited || folders != basis.folders || desired.placements != basis.placements.placements };
                    if !changed { return Ok(None); }
                    basis.prepare_adoption().await;
                    Ok(Some(CheckedMain { owner: capture.owner, relative: capture.path, basis, desired, previews }))
                }).await
            }));
        }
        if let Some(task) = self.checking_main.as_mut() {
            let outcome = check_ready(task)?;
            self.checking_main = None;
            let main = match outcome { Ok(main) => main, Err(error) => return Some(Err(error)) };
            if let Some(main) = main {
                self.owners.push(Owner { slot: main.owner.clone(), path: main.relative.clone(), main_file: true });
                self.main = Some(main);
            }
        }
        Some(Ok(()))
    }

    pub(super) fn retire(self, world: &mut World) {
        retire(world, self);
    }
}

pub(crate) fn same_identity<T>(a: Option<&Arc<T>>, b: Option<&Arc<T>>) -> bool {
    match (a, b) {
        (Some(a), Some(b)) => Arc::ptr_eq(a, b),
        (None, None) => true,
        _ => false,
    }
}

pub(super) struct Receipt {
    pub(super) saved_sha256: Option<String>,
}

type Resolution = (Option<String>, Option<MainSceneGlb>, Option<PreparedPlacementDeletions>);

pub(super) struct Pending {
    inspection: Inspection,
    running: Option<Task<Result<Resolution, String>>>,
    ready: Option<Resolution>,
    checking_preview: Option<main_file::DiscardPreview>,
    history: HistoryPreparation,
    save: bool,
    adopted: bool,
    locked_main: Option<SceneId>,
    previews: Vec<PlacementPreviewHandoffSnapshot>,
    completing: Option<(SceneId, Receipt)>,
}

/// 仅持保存准备期间的作者写门。磁盘写盘失败或版本不再相同时，后续不会清除草稿。
pub(super) fn resolve(world: &mut World, mut inspection: Inspection, save: bool) -> Result<Pending, String> {
    inspection.verify(world)?;
    if inspection.capture.is_some() || inspection.checking_main.is_some() {
        return Err("场景草稿盘点尚未完成".into());
    }
    inspection.verify_owners(world)?;
    if inspection.owners.iter().any(|owner| owner.slot.session(world).is_none_or(|session| session.saving)) {
        return Err("当前场景仍在写入，请稍后重试".into());
    }
    for owner in &inspection.owners { main_file::verify_preview_source(world, &owner.slot, &owner.path)?; }
    let previews = if let Some(main) = &mut inspection.main {
        main.owner = inspection.owners.iter().find(|owner| owner.main_file).unwrap().slot.clone();
        if world.get_resource::<WaterFileHandoff>().is_some_and(|handoff| handoff.blocks_new_save_for(Some(&main.owner.scene))) {
            return Err("请等待上一笔场景保存和画面交接完成".into());
        }
        std::mem::take(&mut main.previews)
    } else { Vec::new() };
    let root = inspection.root.clone();
    let running = if save && !inspection.owners.is_empty() {
        if inspection.main.is_some() && inspection.owners.len() > 1 {
            return Err("主场景及其他场景含有同一个 GLB 的不同草稿，无法合并保存".into());
        }
        if let Some(main) = inspection.main.take() {
            let session = main.owner.session(world).unwrap();
            let draft = session.draft.as_ref().unwrap();
            let deletions = session.placement_deletions.source();
            let read_main_scene_glb = world.resource::<SceneIo>().read_main_scene_glb;
            let job = main_file::SaveMain {
                main, folders: draft.object_folders.clone(), edits: draft.source_glb_edits.clone(),
                motion: draft.motion.clone(), manifest: draft.manifest.clone(),
            };
            Some(IoTaskPool::get().spawn(async move {
                let deleted = deletions.deleted_ids();
                drop(deletions);
                let result = job.save(root, read_main_scene_glb, &deleted).await?;
                Ok((Some(result.digest.clone()), Some(result), None))
            }))
        } else {
            let sources = inspection.owners.iter().map(|owner| {
                let draft = owner.slot.session(world).and_then(|session| session.draft.as_ref()).unwrap();
                draft.source_glb_edits.only_path(&owner.path).expect("已核对目标草稿")
            }).collect();
            Some(IoTaskPool::get().spawn(async move { save_sources(&root, sources).map(|hash| (Some(hash), None, None)) }))
        }
    } else if let Some(main) = inspection.main.take() {
        let session = inspection.owners.iter().find(|owner| owner.main_file).unwrap().slot.session(world).unwrap();
        let pending_glbs = session.draft.as_ref().unwrap().glb_deletions.clone();
        let deletions = (!session.placement_deletions.is_empty()).then(|| session.placement_deletions.source());
        Some(IoTaskPool::get().spawn(async move {
            let path = root.join(&main.relative);
            let (basis, restored) = AsyncComputeTaskPool::get().spawn(async move {
                let records = &main.basis.placements.placements;
                if records.iter().any(|record| pending_glbs.contains_key(&record.id)) {
                    return Err("放弃主场景会恢复另一份待删除 GLB 的摆放，请先保存完整场景或撤销对应删除".to_owned());
                }
                // 只归还正式文件中重新出现的摆放，仍在别处等待删除的模型保留原票据和文档身份。
                let restored = deletions.map(|source| source.prepare(std::iter::empty(), records.iter().map(|record| record.id.as_str())));
                Ok((main.basis, restored))
            }).await?;
            // 放弃也会用盘点时的主文件替换草稿，等恢复计划和外链查完再核正文。
            basis.external.check_disk()?;
            if !feathrise_editor_animation_model::data::file_matches_bytes(&path, &basis.bytes)
                .map_err(|error| format!("校验主场景 GLB 失败：{error}"))? {
                return Err("主场景 GLB 在等待确认时已变化，请重新打开".into());
            }
            Ok((None, Some(basis), restored))
        }))
    } else { None };
    Ok(Pending::new(world, inspection, running, save, previews))
}

impl Pending {
    fn new(world: &mut World, inspection: Inspection, running: Option<Task<Result<Resolution, String>>>, save: bool,
        previews: Vec<PlacementPreviewHandoffSnapshot>) -> Self {
        let locked_main = inspection.owners.iter().find(|owner| owner.main_file).map(|owner| {
            // 文件窗口可保存停放主场景；该文档须经过同一个保存门，当前另一场景继续编辑。
            owner.slot.set_saving(world, true);
            owner.slot.scene.clone()
        });
        Self {
            inspection, running, ready: None, checking_preview: None, history: HistoryPreparation::default(),
            save, adopted: false, locked_main, previews, completing: None,
        }
    }

    fn unlock(&mut self, world: &mut World) {
        let Some(scene) = self.locked_main.take() else { return; };
        let version = self.inspection.versions.iter().find(|version| version.main.is_some() && version.scene == scene).unwrap();
        let document = world.get_resource::<SceneDocuments>().and_then(|docs| docs.sessions.identity(&scene));
        if !same_identity(version.document.as_ref(), document) { return; }
        let slot = Slot::find(world, &scene);
        if let Some(slot) = slot {
            slot.set_saving(world, false);
        }
    }

    pub(super) fn cancel_discard(&mut self, world: &mut World) -> bool {
        if self.save || self.adopted() || self.waiting_for_owner(world) { return false; }
        if let Some(preview) = self.checking_preview.take() { preview.restore(world); }
        self.unlock(world);
        // 只在当前帧撤回正式候选门；未采用的整图值与后台句柄统一由退役任务释放。
        retire(world, (self.ready.take(), self.running.take(), std::mem::take(&mut self.previews), std::mem::take(&mut self.history)));
        true
    }

    pub(super) fn adopted(&self) -> bool { self.adopted }

    fn waiting_for_owner(&self, world: &World) -> bool {
        // 标签切换会暂时将完整文档挪进后台任务。回到活动或停放槽后才能采用或解除原文档的写门。
        world.get_resource::<SceneDocuments>().is_some_and(|docs| docs.history_task.is_some() || docs.pending_history.is_some())
            && self.inspection.owners.iter().any(|owner| Slot::find(world, &owner.slot.scene).is_none())
    }

    pub(super) fn poll(&mut self, world: &mut World, before_adopt: impl FnOnce(&World) -> Result<(), String>) -> Option<Result<Receipt, String>> {
        if let Some((scene, _)) = &self.completing {
            if let Some(handoff) = world.get_resource::<WaterFileHandoff>() {
                if handoff.placement_handoff_in_flight_for(scene) { return None; }
                if self.save && let Some(error) = handoff.unresolved_reason_for(scene) { return Some(Err(error.to_owned())); }
            }
            return self.completing.take().map(|(_, receipt)| Ok(receipt));
        }
        if self.waiting_for_owner(world) { return None; }
        if let Some(preview) = &self.checking_preview {
            let handoff = world.resource::<WaterFileHandoff>();
            if handoff.placement_handoff_in_flight_for(&preview.scene) { return None; }
            if let Some(error) = handoff.unresolved_reason_for(&preview.scene).map(str::to_owned) {
                self.cancel_discard(world);
                return Some(Err(error));
            }
        }
        if self.ready.is_none() {
            let result = if let Some(task) = self.running.as_mut() {
                let result = check_ready(task)?;
                self.running = None;
                result
            } else { Ok((None, None, None)) };
            match result {
                Ok(ready) => self.ready = Some(ready),
                Err(error) => return self.finish(world, Err(error)),
            }
        }
        if let Err(error) = self.inspection.verify_owners(world) {
            return self.finish(world, Err(error));
        }
        let file = self.ready.as_ref().unwrap().1.as_ref();
        let owners = if file.is_none() && self.inspection.owners.iter().any(|owner| owner.main_file) {
            // 模型已保存且场景已经采用这份文件，回执只解除写门，保留原场景历史。
            debug_assert_eq!(self.inspection.owners.len(), 1);
            &[]
        } else { self.inspection.owners.as_slice() };
        if let Err(error) = self.history.poll(world, owners, file)? { return self.finish(world, Err(error)); }
        let checked = owners.iter().try_for_each(|owner| main_file::verify_preview_source(world, &owner.slot, &owner.path));
        if let Err(error) = checked { return self.finish(world, Err(error)); }
        if !self.save && self.checking_preview.is_none() && !self.previews.is_empty()
            && let Some(file) = self.ready.as_mut().unwrap().1.as_mut()
        {
            // 历史准备结束才让正式候选进入运行时，避免显示已换代时还要等整栈重建。
            let owner = owners.iter().find(|owner| owner.main_file).unwrap();
            match main_file::DiscardPreview::start(world, &owner.slot, &owner.path, file) {
                Ok(Some(check)) => { self.checking_preview = Some(check); return None; }
                Ok(None) => {}
                Err(error) => return self.finish(world, Err(error)),
            }
        }
        if let Err(error) = before_adopt(world) { return self.finish(world, Err(error)); }
        let mut histories = self.history.take();
        let adopted = (|| {
            let (hash, main, deletions) = self.ready.take().unwrap();
            if let Some(file) = main {
                let index = owners.iter().position(|owner| owner.main_file).unwrap();
                let owner = &owners[index];
                main_file::adopt_main(world, &owner.slot, &owner.path, file, histories.remove(index),
                    deletions, std::mem::take(&mut self.previews), self.checking_preview.is_some())?;
            }
            histories.reverse();
            for owner in owners.iter().filter(|owner| !owner.main_file) {
                let history = histories.pop().expect("已准备目标历史");
                main_file::retire_source_draft(world, &owner.slot, &owner.path, history)?;
                if hash.is_some() && let Some(server) = world.get_resource::<AssetServer>() {
                    server.reload(PathBuf::from(&owner.path));
                }
            }
            Ok(Receipt { saved_sha256: hash })
        })();
        if !histories.is_empty() { retire(world, histories); }
        self.finish(world, adopted)
    }

    fn finish(&mut self, world: &mut World, adopted: Result<Receipt, String>) -> Option<Result<Receipt, String>> {
        self.unlock(world);
        self.adopted = adopted.is_ok();
        if let Some(preview) = self.checking_preview.take() {
            if self.adopted { retire(world, preview); } else { preview.restore(world); }
        }
        retire(world, (self.ready.take(), self.running.take(), std::mem::take(&mut self.history)));
        if let Some(owner) = self.inspection.owners.iter().find(|owner| owner.main_file)
            && world.get_resource::<WaterFileHandoff>().is_some_and(|handoff|
                handoff.placement_handoff_in_flight_for(&owner.slot.scene))
            && let Ok(receipt) = adopted {
            self.completing = Some((owner.slot.scene.clone(), receipt));
            return None;
        }
        Some(adopted)
    }
}

fn save_sources(root: &Path, sources: Vec<SourceGlbEdits>) -> Result<String, String> {
    let _lock = ContentAuthorLock::acquire(root)?;
    let mut batches = sources.iter().map(|source| SourceGlbSave::prepare(root, source))
        .collect::<Result<Vec<_>, _>>()?;
    let chosen = batches.first().ok_or("Blender 交接缺少来源草稿")?.single_candidate()?;
    for batch in batches.iter().skip(1) {
        if batch.single_candidate()? != chosen { return Err("多个场景对该 GLB 有不同草稿，无法保存到同一个文件".into()); }
    }
    let digest = bytes_hash(chosen);
    let writes = std::mem::take(&mut batches[0].writes);
    commit_prepared_writes_checked(writes, |_, path| {
        for batch in &batches { batch.check_source(path)?; }
        Ok(())
    }).map_err(|error| error.message().to_owned())?;
    Ok(digest)
}

pub(super) fn retire(world: &mut World, value: impl Send + Sync + 'static) {
    if let Some(mut retirement) = world.get_resource_mut::<AuthoringRetirement>() { retirement.push(value); }
}

#[cfg(test)]
mod tests;
