//! 场景 GLB 交接只处理目标作者版本，覆盖实际写盘、停放草稿、主摆放和过期确认。

use feathrise_editor_scene_glb::motion::SceneMotionGlb;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use bevy::tasks::{TaskPool, block_on};
use feathrise_editor_scene_io::SCENE_IO;
use feathrise_scene_glb::{read_scene_placements, write_scene_placements_glb};

use crate::{
    authoring::{
        BuildingPlacementChange, BuildingTerrainChange, EditorCommand, HeightChange, placement_deletion,
        source_glbs::{self, SourceGlbOperation, SourceGlbTarget},
        test_heightfield_draft,
    },
    ui::scene_documents::SceneDocumentSnapshot,
};

use super::*;

#[path = "entry_tests.rs"]
mod entries;

struct Fixture(PathBuf);

impl Fixture {
    fn new() -> Self {
        AsyncComputeTaskPool::get_or_init(TaskPool::new);
        IoTaskPool::get_or_init(TaskPool::new);
        let stamp = SystemTime::now().duration_since(UNIX_EPOCH).unwrap().as_nanos();
        let path = std::env::temp_dir().canonicalize().unwrap()
            .join(format!("feathrise-scene-blender-{}-{stamp}", std::process::id()));
        std::fs::create_dir(&path).unwrap();
        Self(path)
    }

    fn model(&self, relative: &str) -> Vec<u8> {
        let mut json = br#"{"asset":{"version":"2.0"},"scene":0,"scenes":[{"nodes":[]}]}"#.to_vec();
        json.resize(json.len().next_multiple_of(4), b' ');
        let mut bytes = b"glTF".to_vec();
        bytes.extend(2_u32.to_le_bytes());
        bytes.extend(((20 + json.len()) as u32).to_le_bytes());
        bytes.extend((json.len() as u32).to_le_bytes());
        bytes.extend(b"JSON");
        bytes.extend(json);
        std::fs::write(self.0.join(relative), &bytes).unwrap();
        bytes
    }

    fn stage(&self, before: &SourceGlbEdits, path: &str, name: &str) -> SourceGlbEdits {
        let (after, _) = source_glbs::edit(&self.0, before, SourceGlbTarget {
            path: path.into(), node: None, world: Mat4::IDENTITY,
        }, SourceGlbOperation::Folder(name.into())).unwrap().unwrap();
        after
    }

    fn main_scene(&self, records: Vec<feathrise_scene_content::ScenePlacementRecord>) -> (EditorSceneDraft, Vec<u8>) {
        let mut draft = test_heightfield_draft(Arc::new(vec![0; 121]));
        draft.folder = "main-scene".into();
        draft.placement_glb_hash = Some(String::new());
        draft.placements.scene_id = draft.scene_id.clone();
        draft.placements.placements = records;
        let relative = draft.placements_path();
        let path = self.0.join(&relative);
        std::fs::create_dir(path.parent().unwrap()).unwrap();
        let original = write_scene_placements_glb(&draft.placements, &relative, None).unwrap();
        std::fs::write(&path, &original).unwrap();
        let disk = block_on((SCENE_IO.read_main_scene_glb)(path, relative.clone())).unwrap();
        draft.source_glb_edits = SourceGlbEdits::for_scene(relative, disk.digest.clone(), disk.external)
            .with_placement_basis(disk.placement_basis);
        draft.placement_glb_hash = Some(disk.digest);
        draft.placements = disk.placements;
        (draft, original)
    }
}

impl Drop for Fixture {
    fn drop(&mut self) { let _ = std::fs::remove_dir_all(&self.0); }
}

fn wait<T>(mut poll: impl FnMut() -> Option<Result<T, String>>) -> T {
    let deadline = Instant::now() + Duration::from_secs(10);
    loop {
        if let Some(result) = poll() { return result.unwrap(); }
        assert!(Instant::now() < deadline, "场景草稿交接超时");
        std::thread::sleep(Duration::from_millis(1));
    }
}

fn copy_result(inspection: &mut CopyInspection, world: &World) -> Result<(), String> {
    wait(|| match inspection.poll(world) {
        Ok(false) => None,
        result => Some(Ok(result.map(|_| ()))),
    })
}

fn source_command(before: SourceGlbEdits, after: SourceGlbEdits) -> EditorCommand {
    let sources = before.paths().chain(after.paths()).filter(|path| before.differs_at(&after, path))
        .collect::<std::collections::BTreeSet<_>>().into_iter().cloned().collect();
    EditorCommand::SourceGlbsChanged { before, after, bytes: 1024, sources }
}

#[test]
fn an_external_export_retires_only_its_redo_in_active_and_parked_tabs() {
    let fixture = Fixture::new();
    fixture.model("a.glb");
    fixture.model("b.glb");
    let original = SourceGlbEdits::default();
    let a = fixture.stage(&original, "a.glb", "旧来源");
    let ab = fixture.stage(&a, "b.glb", "另一份模型");
    // 已撤销两步，重做时会先恢复 A、再恢复 B；当前两份草稿都没有 A。
    let session = |id: &str| {
        let mut draft = test_heightfield_draft(Arc::new(vec![0; 121]));
        draft.scene_id = SceneId::parse(id).unwrap();
        draft.source_glb_edits = original.clone();
        let mut session = EditorAuthoringSession { draft: Some(draft), ..default() };
        session.redo.push(source_command(a.clone(), ab.clone()));
        session.redo.push(source_command(original.clone(), a.clone()));
        session
    };
    let parked = SceneId::parse("PARKED").unwrap();
    let mut documents = SceneDocuments::default();
    documents.upsert(parked.clone(), "停放场景".into(), false);
    let mut snapshot = SceneDocumentSnapshot::with_test_session(session("PARKED"));
    snapshot.dirty = false;
    documents.parked.insert(parked.clone(), snapshot);
    let mut world = World::new();
    world.insert_resource(documents);
    world.insert_resource(session("ACTIVE"));
    world.insert_resource(SceneEditorState { dirty: true, ..default() });
    let relative = if cfg!(windows) { "A.GLB" } else { "a.glb" };
    let path = fixture.0.join(relative);
    assert!(!inspect(&world, &fixture.0, &path).unwrap().has_drafts());
    assert_eq!(world.resource::<EditorAuthoringSession>().redo.len(), 2);
    let mut history = HistoryPreparation::default();
    wait(|| poll_external_history(&mut world, &fixture.0, &path, &mut history));
    let parked = world.resource::<SceneDocuments>().parked.get(&parked).unwrap();
    assert!(!parked.dirty && world.resource::<SceneEditorState>().dirty);
    for session in [&parked.session, world.resource::<EditorAuthoringSession>()] {
        assert_eq!(session.redo.len(), 1);
        assert!(!session.redo.touches_glb_source(relative) && session.redo.touches_glb_source("b.glb"));
        let Some(EditorCommand::SourceGlbsChanged { before, after, .. }) = session.redo.last() else {
            panic!("另一份模型仍可重做");
        };
        session.draft.as_ref().unwrap().source_glb_edits.verify_current(before).unwrap();
        assert!(after.version("a.glb").is_none() && !after.differs_at(&ab, "b.glb"));
    }
}

#[test]
fn a_fully_undone_cross_source_move_protects_both_files_before_launch() {
    let fixture = Fixture::new();
    fixture.model("a.glb");
    fixture.model("b.glb");
    let draft = test_heightfield_draft(Arc::new(vec![0; 121]));
    let original = draft.source_glb_edits.clone();
    let a = fixture.stage(&original, "a.glb", "跨来源甲");
    let ab = fixture.stage(&a, "b.glb", "跨来源乙");
    let mut session = EditorAuthoringSession { draft: Some(draft), ..default() };
    session.redo.push(source_command(original, ab));
    let mut world = World::new();
    world.insert_resource(session);
    for name in ["a.glb", "b.glb"] {
        assert!(inspect(&world, &fixture.0, &fixture.0.join(name)).err().unwrap().contains("跨文件"));
        // 整件只读复制不会保存、撤销或拆散联合历史。
        let mut copy = CopyInspection::new(&fixture.0, &fixture.0.join(name), &fixture.0.join("copy.glb"));
        copy_result(&mut copy, &world).unwrap();
    }
    world.resource_mut::<EditorAuthoringSession>().redo.pop();
    assert!(inspect(&world, &fixture.0, &fixture.0.join("a.glb")).is_ok());
}

#[test]
fn blender_history_keeps_live_undo_and_rejects_a_late_candidate_after_another_glb_edit() {
    let fixture = Fixture::new();
    fixture.model("a.glb");
    fixture.model("b.glb");
    let path = fixture.0.join("a.glb");
    let original = SourceGlbEdits::default();
    let a = fixture.stage(&original, "a.glb", "待放弃的草稿");
    let mut draft = test_heightfield_draft(Arc::new(vec![0; 121]));
    draft.source_glb_edits = a.clone();
    let mut session = EditorAuthoringSession { draft: Some(draft), ..default() };
    session.undo.push(source_command(original, a.clone()));
    for i in 0..5_000 {
        session.undo.push(EditorCommand::PlacementFolderAdded(format!("其他场景命令 {i}")));
    }
    let mut world = World::new();
    world.insert_resource(session);

    let mut copy = CopyInspection::new(&fixture.0, &path, &fixture.0.join("copy.glb"));
    assert!(copy_result(&mut copy, &world).unwrap_err().contains("草稿"));
    let mut inspection = inspect(&world, &fixture.0, &path).unwrap();
    wait(|| inspection.poll(&world));
    let mut cancelled = resolve(&mut world, inspection, false).unwrap();
    assert!(cancelled.poll(&mut world, |_| panic!("冻结期间不能采用")).is_none());
    assert!(cancelled.cancel_discard(&mut world));
    let session = world.resource::<EditorAuthoringSession>();
    assert_eq!(session.undo.len(), 5_001);
    session.draft.as_ref().unwrap().source_glb_edits.verify_current(&a).unwrap();

    let mut inspection = inspect(&world, &fixture.0, &path).unwrap();
    wait(|| inspection.poll(&world));
    let mut pending = resolve(&mut world, inspection, false).unwrap();
    assert!(pending.poll(&mut world, |_| panic!("长栈不能一帧内冻结并采用")).is_none());
    assert!(!pending.history.computing(), "超过分帧预算时留到后续帧捕获");
    wait(|| {
        assert!(pending.poll(&mut world, |_| panic!("未核对前不得采用")).is_none());
        pending.history.computing().then_some(Ok(()))
    });
    let (b, redo) = {
        let mut session = world.resource_mut::<EditorAuthoringSession>();
        let b = fixture.stage(&a, "b.glb", "同一场景另一份文件");
        let redo = fixture.stage(&b, "b.glb", "另一份文件的下一版");
        session.undo.push(source_command(a.clone(), b.clone()));
        session.redo.push(source_command(b.clone(), redo.clone()));
        session.draft.as_mut().unwrap().source_glb_edits = b.clone();
        session.revision += 1;
        (b, redo)
    };
    wait(|| pending.poll(&mut world, |_| Ok(())));
    let session = world.resource::<EditorAuthoringSession>();
    let current = &session.draft.as_ref().unwrap().source_glb_edits;
    assert!(current.version("a.glb").is_none());
    assert!(!current.differs_at(&b, "b.glb"));
    assert_eq!((session.undo.len(), session.redo.len()), (5_001, 1));
    let Some(EditorCommand::SourceGlbsChanged { before, after, .. }) = session.undo.last() else {
        panic!("应保留后台等待期间新增的撤销");
    };
    assert!(before.is_empty());
    current.verify_current(after).unwrap();
    let Some(EditorCommand::SourceGlbsChanged { before, after, .. }) = session.redo.last() else {
        panic!("应保留后台等待期间新增的重做");
    };
    current.verify_current(before).unwrap();
    assert!(after.version("a.glb").is_none() && !after.differs_at(&redo, "b.glb"));
}

#[test]
fn blender_final_main_export_waits_for_another_source_edit_and_keeps_its_history() {
    let fixture = Fixture::new();
    fixture.model("other.glb");
    let (mut draft, _) = fixture.main_scene(vec![crate::viewport::placement_move::interaction_tests::record()]);
    let scene = draft.scene_id.clone();
    let relative = draft.placements_path();
    let path = fixture.0.join(&relative);
    let before = draft.source_glb_edits.clone();
    let other = fixture.stage(&before, "other.glb", "独立模型");
    draft.source_glb_edits = other.clone();
    let mut saved = draft.placements.clone();
    saved.placements[0].translation[0] += 2.0;
    let bytes = write_scene_placements_glb(&saved, &relative, None).unwrap();
    std::fs::write(&path, &bytes).unwrap();
    let mut file = block_on((SCENE_IO.read_main_scene_glb)(path, relative.clone())).unwrap();
    block_on(file.prepare_adoption());
    let mut file = Some(file);
    let mut world = World::new();
    world.init_resource::<SceneEditorState>();
    world.init_resource::<Messages<feathrise_scene::ScenePlacementRebuildRequest>>();
    let mut session = EditorAuthoringSession { draft: Some(draft), source_glb_busy: true, ..default() };
    session.redo.push(EditorCommand::PlacementFolderAdded("旧主场景".into()));
    world.insert_resource(session);
    let mut history = HistoryPreparation::default();
    assert!(poll_main_file(&mut world, &scene, &relative, &mut file, &mut history, |_| Ok(())).is_none());
    assert!(file.is_some() && !history.computing());
    {
        let mut session = world.resource_mut::<EditorAuthoringSession>();
        session.undo.push(source_command(before, other.clone()));
        session.source_glb_busy = false;
    }
    wait(|| poll_main_file(&mut world, &scene, &relative, &mut file, &mut history, |_| Ok(())));
    let session = world.resource::<EditorAuthoringSession>();
    let draft = session.draft.as_ref().unwrap();
    assert!(file.is_none());
    assert_eq!(draft.placements.placements, saved.placements);
    assert_eq!(draft.placement_glb_hash, Some(bytes_hash(&bytes)));
    assert_eq!((session.undo.len(), session.redo.len()), (1, 0));
    assert!(!draft.source_glb_edits.differs_at(&other, "other.glb"));
    let Some(EditorCommand::SourceGlbsChanged { after, .. }) = session.undo.last() else {
        panic!("保留同一场景中独立模型的撤销");
    };
    draft.source_glb_edits.verify_current(after).unwrap();
}

#[test]
fn placement_copy_checks_both_paths_without_rescanning_on_a_pose_change() {
    let fixture = Fixture::new();
    for name in ["original.glb", "copy.glb", "other.glb"] { fixture.model(name); }
    let mut draft = test_heightfield_draft(Arc::new(vec![0; 121]));
    let original = fixture.stage(&draft.source_glb_edits, "original.glb", "原件草稿");
    let other = fixture.stage(&draft.source_glb_edits, "other.glb", "无关草稿");
    let destination = fixture.stage(&draft.source_glb_edits, "copy.glb", "副本草稿");
    draft.source_glb_edits = original;
    let mut world = World::new();
    world.insert_resource(EditorAuthoringSession { draft: Some(draft), ..default() });
    let source = fixture.0.join(if cfg!(windows) { "ORIGINAL.GLB" } else { "original.glb" });
    let path = fixture.0.join(if cfg!(windows) { "COPY.GLB" } else { "copy.glb" });
    let mut copy = CopyInspection::new(&fixture.0, &source, &path);
    assert!(!copy.poll(&world).unwrap(), "非空来源留给后台核对");
    // 旧快照中的冲突已经撤销，不能误用迟到的失败回执。
    world.resource_mut::<EditorAuthoringSession>().draft.as_mut().unwrap().source_glb_edits = other;
    copy_result(&mut copy, &world).unwrap();
    let mut session = world.resource_mut::<EditorAuthoringSession>();
    session.revision += 1;
    session.placement_derived_pose_revision += 1;
    assert!(copy.poll(&world).unwrap(), "无关修订不重扫来源集合");

    let mut docs = SceneDocuments::default();
    for i in 0..17 {
        let mut draft = test_heightfield_draft(Arc::new(vec![0; 121]));
        draft.scene_id = SceneId::parse(&format!("PARKED{i:02}")).unwrap();
        docs.parked.insert(draft.scene_id.clone(), SceneDocumentSnapshot::with_test_session(
            EditorAuthoringSession { draft: Some(draft), ..default() },
        ));
    }
    world.insert_resource(docs);
    assert!(!copy.poll(&world).unwrap());
    assert!(copy.next.is_some(), "停放文档分帧核对，不能漏掉下一批的来源");
    copy_result(&mut copy, &world).unwrap();
    let mut docs = world.resource_mut::<SceneDocuments>();
    let last = docs.parked.get_mut(&SceneId::parse("PARKED16").unwrap()).unwrap();
    last.session.draft.as_mut().unwrap().source_glb_edits = destination;
    assert!(copy_result(&mut copy, &world).unwrap_err().contains("草稿"));

    let deletion = feathrise_editor_scene_files::capture_deletion(&fixture.0, "removed".into(), "original.glb".into()).unwrap();
    world.remove_resource::<SceneDocuments>();
    copy_result(&mut copy, &world).unwrap();
    let mut session = world.resource_mut::<EditorAuthoringSession>();
    Arc::make_mut(&mut session.draft.as_mut().unwrap().glb_deletions).insert("removed".into(), deletion);
    assert!(copy_result(&mut copy, &world).unwrap_err().contains("删除"));
}

#[test]
fn inspection_remembers_unrelated_revisions_and_rejects_a_new_target_draft() {
    let fixture = Fixture::new();
    let relative = "target.glb";
    fixture.model(relative);
    let path = fixture.0.join(relative);
    let draft = test_heightfield_draft(Arc::new(vec![0; 121]));
    let edited = fixture.stage(&draft.source_glb_edits, relative, "新目标草稿");
    let mut world = World::new();
    world.insert_resource(EditorAuthoringSession { draft: Some(draft), ..default() });
    let mut inspection = inspect(&world, &fixture.0, &path).unwrap();

    world.resource_mut::<EditorAuthoringSession>().revision += 1;
    inspection.verify(&world).unwrap();
    assert_eq!(inspection.active.as_ref().unwrap().1, 1, "通过盘点的现场版本必须被记住");

    let mut session = world.resource_mut::<EditorAuthoringSession>();
    session.draft.as_mut().unwrap().source_glb_edits = edited;
    session.revision += 1;
    assert!(inspection.verify(&world).is_err(), "更新现场代次后仍要拒绝目标草稿换代");
}

#[test]
fn cancelled_parked_main_save_waits_for_the_receipt_and_unlocks_only_its_document() {
    for reopen in [false, true] {
        let fixture = Fixture::new();
        let (mut draft, original) = fixture.main_scene(Vec::new());
        let scene = draft.scene_id.clone();
        let path = fixture.0.join(draft.placements_path());
        draft.motion = crate::authoring::scene_motion::SceneMotionDocument::from_glb(&path, original.clone(), &draft.placements).unwrap();
        draft.motion.create("保存的动画").unwrap();

        let mut documents = SceneDocuments::default();
        documents.upsert(scene.clone(), "保存中的原标签".into(), true);
        documents.parked.insert(scene.clone(), SceneDocumentSnapshot::with_test_session(EditorAuthoringSession {
            draft: Some(draft), ..default()
        }));
        let mut world = World::new();
        world.insert_resource(SCENE_IO);
        world.insert_resource(documents);
        world.insert_resource(SceneEditorState { open: true, ..default() });
        world.insert_resource(EditorAuthoringSession::default());
        let mut inspection = inspect(&world, &fixture.0, &path).unwrap();
        wait(|| inspection.poll(&world));
        let mut pending = resolve(&mut world, inspection, true).unwrap();
        assert!(!pending.cancel_discard(&mut world), "取消打开不能中断已授权的写盘");
        assert!(!world.resource::<EditorAuthoringSession>().saving);
        assert!(world.resource::<SceneDocuments>().parked[&scene].session.saving);
        assert!(crate::standalone::project_close_snapshot(&world).pending.is_some());

        if reopen {
            let mut documents = world.resource_mut::<SceneDocuments>();
            documents.end_session(&scene);
            documents.upsert(scene.clone(), "另一份同名标签".into(), true);
        }
        let reply = wait(|| pending.poll(&mut world, |_| Ok(())).map(Ok));
        let documents = world.resource::<SceneDocuments>();
        let session = &documents.parked[&scene].session;
        assert_ne!(std::fs::read(path).unwrap(), original, "已确认的保存仍须真正写盘");
        assert_eq!(session.saving, reopen, "旧回执只能释放其原文档的写入门");
        if reopen {
            assert!(reply.is_err(), "盘点后的新标签不能采用原回执");
        } else {
            assert!(reply.unwrap().saved_sha256.is_some());
            assert!(!session.draft.as_ref().unwrap().motion.dirty);
            assert!(crate::standalone::project_close_snapshot(&world).pending.is_none());
        }
    }
}

#[test]
fn model_tab_save_refreshes_the_open_main_scene_from_its_exact_disk_receipt() {
    use feathrise_editor_animation_model::data::AnimationDocument;

    let fixture = Fixture::new();
    let (draft, original) = fixture.main_scene(vec![crate::viewport::placement_move::interaction_tests::record()]);
    let relative = draft.placements_path();
    let path = fixture.0.join(&relative);
    let mut world = World::new();
    world.insert_resource(SCENE_IO);
    world.insert_resource(EditorAuthoringSession { draft: Some(draft), ..default() });
    let mut scene = inspect(&world, &fixture.0, &path).unwrap();
    wait(|| scene.poll(&world));
    let stale = inspect(&world, &fixture.0, &path).unwrap();
    assert!(scene.has_main_file() && !scene.has_drafts());

    // 使用独立模型标签的正式 GLB 写入和回读，场景原文件仍在另一份打开的作者文档中。
    let mut model = AnimationDocument::load(&path).unwrap();
    let clip = model.create_clip().unwrap();
    model.clips.push(clip);
    let saved = model.save_rebased(&path).unwrap().disk_bytes().clone();
    let digest = bytes_hash(&saved);
    let previous = bytes_hash(&original);
    assert_ne!(digest, previous);

    let mut wrong = adopt_model_save(&mut world, stale, original.into()).unwrap();
    let deadline = Instant::now() + Duration::from_secs(10);
    loop {
        if let Some(result) = wrong.poll(&mut world, |_| Ok(())) {
            assert!(result.err().unwrap().contains("模型保存回执"));
            break;
        }
        assert!(Instant::now() < deadline);
        std::thread::yield_now();
    }
    assert_eq!(world.resource::<EditorAuthoringSession>().draft.as_ref().unwrap().placement_glb_hash.as_ref(), Some(&previous));
    let mut refresh = adopt_model_save(&mut world, scene, saved).unwrap();
    let receipt = wait(|| refresh.poll(&mut world, |_| Ok(())));
    let session = world.resource::<EditorAuthoringSession>();
    let draft = session.draft.as_ref().unwrap();
    assert!(!session.saving);
    assert_eq!(receipt.saved_sha256.as_ref(), Some(&digest));
    assert_eq!(draft.placement_glb_hash.as_ref(), Some(&digest));
    assert_eq!(draft.motion.foreign_clip_count() + draft.motion.clip_count(), 1);
    draft.source_glb_edits.verify_scene(&relative, Some(&digest)).unwrap();
}

#[test]
fn scene_tree_glb_tree_and_file_manager_reconcile_a_previously_saved_model_tab() {
    use crate::{authoring::blender_mesh::{handoff, systems}, ui::{
        asset_preview::DocumentState, file_manager::{ExtraAction, ExtraRequest, FileManagerContextRequest},
    }, workbench::WorkbenchModel};
    use bevy::ecs::system::RunSystemOnce;
    use feathrise_editor_animation_model::{data::AnimationDocument, host::{AnimationHost, AnimationProjectIdentity,
        SceneEditorNumericScrubMouseGuard}, media::{AssetPreviewState, AssetPreviewWorkspace},
        resources::{AnimationEditorState, PendingAction, Session}};

    let fixture = Fixture::new();
    let (mut original, _) = fixture.main_scene(vec![crate::viewport::placement_move::interaction_tests::record()]);
    fixture.model("other.glb");
    original.source_glb_edits = fixture.stage(&original.source_glb_edits, "other.glb", "独立草稿");
    let other = original.source_glb_edits.version("other.glb").unwrap().clone();
    let relative = original.placements_path();
    let path = fixture.0.join(&relative);
    let mut model = AnimationDocument::load(&path).unwrap();
    model.clips.push(model.create_clip().unwrap());
    let mut session = Session::new(model);
    session.saved_cursor = None;
    let mut animation = AnimationEditorState { active: Some(path.clone()), visible: true,
        pending: Some(PendingAction::Save), ..default() };
    animation.sessions.insert(path.clone(), session);
    let mut documents = DocumentState::default();
    documents.set_asset_root_for_tests(fixture.0.clone());
    let mut app = App::new();
    app.insert_resource(SCENE_IO);
    app.add_plugins(MinimalPlugins).init_resource::<SceneEditorNumericScrubMouseGuard>()
        .init_resource::<AssetPreviewWorkspace>().insert_resource(AssetPreviewState {
            selected_path: Some(relative.clone()), ..default()
        }).insert_resource(AnimationHost { open: true, asset_root: fixture.0.clone(),
            project_identity: Some(AnimationProjectIdentity { asset_root: fixture.0.clone(), context: Some(7) }),
            ..default()
        }).insert_resource(animation).insert_resource(documents)
        .insert_resource(WorkbenchModel { visible: true, context: 7, asset_root: Some(fixture.0.clone()), ..default() })
        .insert_resource(SceneEditorState { open: true, dirty: true, ..default() })
        .add_message::<systems::BlenderMainSceneAction>().add_message::<systems::BlenderMeshAction>().add_message::<ExtraRequest>()
        .init_resource::<systems::BlenderMeshSession>();
    feathrise_editor_animation::test_support::install_document_drive(&mut app);
    wait(|| {
        app.update();
        let state = app.world().resource::<AnimationEditorState>();
        (!state.busy()).then(|| state.project_save_receipt.as_ref()
            .ok_or_else(|| format!("缺少模型保存回执：{}", state.status))?.1.clone())
    });
    let saved = bytes_hash(&std::fs::read(&path).unwrap());
    assert_ne!(original.placement_glb_hash.as_ref(), Some(&saved));
    let world = app.world_mut();
    // 只验到作者采用边界。如果错误绕过旧基线，原关闭门也会挡住测试中的外部进程。
    world.resource_mut::<systems::BlenderMeshSession>().prepare_close();
    for entry in ["场景树", "GLB 树", "文件管理器"] {
        world.insert_resource(handoff::Handoffs::default());
        world.insert_resource(EditorAuthoringSession { draft: Some(original.clone()), ..default() });
        if entry == "GLB 树" {
            use crate::ui::{asset_preview::gltf_tree::TreeItemBinding, scene_context_menu::{SceneContextMenuState, SceneMenuAction}};
            let binding = TreeItemBinding {
                path: relative.clone(), asset_root: fixture.0.clone(), tab: 9, revision: 11, generation: 3,
            };
            world.init_resource::<SceneContextMenuState>();
            world.resource_mut::<SceneContextMenuState>().asset_ready = Some((binding, SceneMenuAction::EditInBlender));
            world.run_system_once(systems::collect_file_requests).unwrap();
            world.resource_mut::<SceneContextMenuState>().asset_ready = None;
        } else if entry == "文件管理器" {
            world.write_message(ExtraRequest { action: ExtraAction::Blender, target: FileManagerContextRequest {
                position: Vec2::ZERO, directory: fixture.0.clone(), open_directory: fixture.0.clone(),
                sources: vec![path.clone()].into(), is_directory: Some(false),
            } });
            world.run_system_once(systems::collect_file_requests).unwrap();
        } else {
            world.write_message(systems::BlenderMainSceneAction { scene_id: original.scene_id.clone() });
            world.run_system_once(systems::collect_scene_requests).unwrap();
        }
        wait(|| {
            handoff::advance(world);
            let editor = world.resource::<SceneEditorState>();
            assert!(editor.blender_prompt.is_none(), "已保存的主文件无需再次选择草稿");
            let draft = world.resource::<EditorAuthoringSession>().draft.as_ref().unwrap();
            (draft.placement_glb_hash.as_ref() == Some(&saved)).then_some(Ok(()))
        });
        let draft = world.resource::<EditorAuthoringSession>().draft.as_ref().unwrap();
        assert_eq!(draft.motion.foreign_clip_count() + draft.motion.clip_count(), 1);
        assert!(world.resource::<SceneEditorState>().dirty);
        assert!(draft.source_glb_edits.version("other.glb").unwrap().same_revision(&other));
        assert!(!world.resource::<systems::BlenderMeshSession>().has_open_session());
    }
}

#[test]
fn standalone_handoff_reports_exact_repaired_bytes_and_keeps_the_original_on_conflict() {
    use feathrise_editor_animation_model::data::{AnimationDocument, tests::copied_objects};
    let fixture = Fixture::new();
    let path = fixture.0.join("model.glb");
    let document = AnimationDocument::from_glb_bytes(&path, copied_objects::weapons()).unwrap();
    let original = document.encode_scene_clips([], |json, _, _| {
        json["scenes"][0]["nodes"] = serde_json::json!([0]);
        Ok(())
    }).unwrap();
    std::fs::write(&path, &original).unwrap();
    let first = fixture.stage(&SourceGlbEdits::default(), "model.glb", "文件夹甲");
    let other = fixture.stage(&SourceGlbEdits::default(), "model.glb", "文件夹乙");
    assert!(save_sources(&fixture.0, vec![first.clone(), other]).is_err());
    assert_eq!(std::fs::read(&path).unwrap(), original);
    let uncorrected = first.version("model.glb").unwrap().encoded_bytes().unwrap();
    let hash = save_sources(&fixture.0, vec![first.clone(), first]).unwrap();
    let saved = std::fs::read(&path).unwrap();
    assert_ne!(hash, bytes_hash(&uncorrected));
    assert_eq!(hash, bytes_hash(&saved));
    feathrise_scene_glb::references::validate_glb_references(&saved).unwrap();
}

#[test]
fn saves_only_the_target_source_from_a_parked_document() {
    let fixture = Fixture::new();
    let original_a = fixture.model("a.glb");
    let original_b = fixture.model("b.glb");
    let before = SourceGlbEdits::default();
    let edited_a = fixture.stage(&before, "a.glb", "模型甲");
    let edited_ab = fixture.stage(&edited_a, "b.glb", "模型乙");
    let expected = edited_ab.version("a.glb").unwrap().encoded_bytes().unwrap();
    let mut draft = test_heightfield_draft(Arc::new(vec![0; 121]));
    draft.source_glb_edits = edited_ab.clone();
    let scene = draft.scene_id.clone();
    let mut documents = SceneDocuments::default();
    documents.upsert(scene.clone(), "停放原场景".into(), true);
    documents.parked.insert(scene.clone(), SceneDocumentSnapshot::with_test_session(EditorAuthoringSession {
        draft: Some(draft), undo: vec![source_command(before, edited_a), source_command(
            edited_ab.resolve_path("b.glb", None), edited_ab,
        )].into(), ..default()
    }));
    let mut world = World::new();
    world.insert_resource(documents);
    let mut other_scene = test_heightfield_draft(Arc::new(vec![0; 121]));
    other_scene.scene_id = SceneId::parse("OTHER").unwrap();
    world.insert_resource(EditorAuthoringSession { draft: Some(other_scene), saving: true, ..default() });
    let path = fixture.0.join("a.glb");
    let mut inspection = inspect(&world, &fixture.0, &path).unwrap();
    wait(|| inspection.poll(&world));
    assert!(inspection.has_drafts());
    let mut pending = resolve(&mut world, inspection, true).unwrap();
    // 另一张活动场景保有自己的保存门和作者修订，不能使已写入的停放草稿错过回执。
    world.resource_mut::<EditorAuthoringSession>().revision += 1;
    let keep = {
        let mut documents = world.resource_mut::<SceneDocuments>();
        let session = &mut documents.parked.get_mut(&scene).unwrap().session;
        let draft = session.draft.as_mut().unwrap();
        let before = draft.source_glb_edits.clone();
        let after = fixture.stage(&before, "b.glb", "模型乙又一次编辑");
        let keep = after.version("b.glb").unwrap().clone();
        draft.source_glb_edits = after.clone();
        session.undo.push(source_command(before, after));
        session.revision += 1;
        keep
    };
    let receipt = wait(|| pending.poll(&mut world, |_| Ok(())));
    assert!(world.resource::<EditorAuthoringSession>().saving);
    assert_eq!(receipt.saved_sha256, Some(bytes_hash(&expected)));
    assert_ne!(std::fs::read(&path).unwrap(), original_a);
    assert_eq!(std::fs::read(&path).unwrap(), *expected);
    assert_eq!(std::fs::read(fixture.0.join("b.glb")).unwrap(), original_b);
    let parked = world.resource::<SceneDocuments>().parked.get(&scene).unwrap();
    assert!(parked.dirty);
    let edits = &parked.session.draft.as_ref().unwrap().source_glb_edits;
    assert!(edits.version("a.glb").is_none());
    assert!(edits.version("b.glb").unwrap().same_revision(&keep));
    let [EditorCommand::SourceGlbsChanged { before, after, .. },
        EditorCommand::SourceGlbsChanged { before: second_before, after: second_after, .. }] = parked.session.undo.commands_for_test() else {
        panic!("另一份来源在写盘前后的两次编辑均应保留");
    };
    assert!(before.version("a.glb").is_none() && before.version("b.glb").is_none());
    after.verify_current(second_before).unwrap();
    edits.verify_current(second_after).unwrap();
}

#[test]
fn a_written_receipt_keeps_a_newer_draft_of_the_same_file() {
    let fixture = Fixture::new();
    fixture.model("a.glb");
    let path = fixture.0.join("a.glb");
    let submitted = fixture.stage(&SourceGlbEdits::default(), "a.glb", "写盘版本");
    let replacement = fixture.stage(&submitted, "a.glb", "随后版本");
    let mut draft = test_heightfield_draft(Arc::new(vec![0; 121]));
    draft.source_glb_edits = submitted.clone();
    let mut world = World::new();
    world.insert_resource(EditorAuthoringSession { draft: Some(draft), ..default() });
    let mut inspection = inspect(&world, &fixture.0, &path).unwrap();
    wait(|| inspection.poll(&world));
    let mut pending = resolve(&mut world, inspection, true).unwrap();
    world.resource_mut::<EditorAuthoringSession>().draft.as_mut().unwrap().source_glb_edits = replacement.clone();
    let error = wait(|| pending.poll(&mut world, |_| Ok(())).map(|result| Ok(result.err().unwrap())));
    assert!(error.contains("目标 GLB 草稿已变化"));
    let current = &world.resource::<EditorAuthoringSession>().draft.as_ref().unwrap().source_glb_edits;
    current.verify_current(&replacement).unwrap();
    assert_eq!(std::fs::read(&path).unwrap(), *submitted.version("a.glb").unwrap().encoded_bytes().unwrap());
}

#[test]
fn failed_injected_main_read_keeps_the_scene_draft_and_file() {
    let fixture = Fixture::new();
    let (draft, original) = fixture.main_scene(Vec::new());
    let path = fixture.0.join(draft.placements_path());
    let digest = draft.placement_glb_hash.clone();
    let mut world = World::new();
    let mut io = SCENE_IO;
    io.read_main_scene_glb = |_, _| Box::pin(async { Err("主场景读取注入失败".into()) });
    world.insert_resource(io);
    world.insert_resource(SceneEditorState { dirty: true, ..default() });
    world.insert_resource(EditorAuthoringSession { draft: Some(draft), ..default() });

    let mut inspection = inspect(&world, &fixture.0, &path).unwrap();
    let error = wait(|| inspection.poll(&world).map(Ok)).unwrap_err();
    assert_eq!(error, "主场景读取注入失败");
    let session = world.resource::<EditorAuthoringSession>();
    assert!(!session.saving && world.resource::<SceneEditorState>().dirty);
    assert_eq!(session.draft.as_ref().unwrap().placement_glb_hash, digest);
    assert_eq!(std::fs::read(path).unwrap(), original);
}

#[test]
fn a_saved_model_receipt_distinguishes_scene_edits_even_after_history_was_trimmed() {
    let fixture = Fixture::new();
    let (mut draft, _) = fixture.main_scene(vec![crate::viewport::placement_move::interaction_tests::record()]);
    let relative = draft.placements_path();
    let path = fixture.0.join(&relative);
    let mut model = draft.placements.clone();
    model.placements[0].translation[0] += 5.0;
    let saved: Arc<[u8]> = write_scene_placements_glb(&model, &relative, None).unwrap().into();
    std::fs::write(&path, &saved).unwrap();
    draft.environment_dirty = true;
    let mut world = World::new();
    world.insert_resource(SCENE_IO);
    world.insert_resource(SceneEditorState { dirty: true, ..default() });
    world.insert_resource(EditorAuthoringSession { draft: Some(draft), ..default() });
    let inspect_saved = |world: &World| {
        let mut inspection = inspect(world, &fixture.0, &path).unwrap();
        inspection.model_receipt = Some(saved.clone());
        wait(|| inspection.poll(world));
        inspection.has_drafts()
    };
    assert!(!inspect_saved(&world), "模型自己保存的摆放不能算作场景修改");
    let mut session = world.resource_mut::<EditorAuthoringSession>();
    session.draft.as_mut().unwrap().placements.placements[0].translation[0] += 2.0;
    session.revision += 1;
    assert!(inspect_saved(&world), "没有保留撤销项的真实场景修改也须走草稿确认");
}

#[test]
fn main_placement_discard_preserves_other_gltf_and_rejects_a_stale_confirmation() {
    let fixture = Fixture::new();
    let original_other = fixture.model("other.glb");
    let record = crate::viewport::placement_move::interaction_tests::record();
    let restore = feathrise_scene_content::ScenePlacementRecord { id: "restore".into(), ..record.clone() };
    let (mut draft, original) = fixture.main_scene(vec![record, restore]);
    let relative = draft.placements_path();
    let path = fixture.0.join(&relative);
    let source = draft.source_glb_edits.clone();
    let other = fixture.stage(&source, "other.glb", "未保存的另一模型");
    draft.source_glb_edits = other.clone();
    let original_removed = fixture.model("removed.glb");
    let deletion = feathrise_editor_scene_files::capture_deletion(&fixture.0, "removed".into(), "removed.glb".into()).unwrap();
    Arc::make_mut(&mut draft.glb_deletions).insert("removed".into(), deletion);
    let pending_files = draft.glb_deletions.clone();
    let mut world = World::new();
    world.insert_resource(SCENE_IO);
    world.insert_resource(SceneEditorState { dirty: true, ..default() });
    world.insert_resource(EditorAuthoringSession {
        draft: Some(draft), undo: vec![source_command(source, other.clone())].into(), ..default()
    });
    let mut clean = inspect(&world, &fixture.0, &path).unwrap();
    wait(|| clean.poll(&world));
    assert!(!clean.has_drafts(), "另一模型的草稿不能触发主 GLB 草稿弹框");

    let original_record = world.resource_scope(|world, mut session: Mut<EditorAuthoringSession>| {
        let draft = session.draft.as_mut().unwrap();
        let before = draft.placements.placements[0].clone();
        let after = &mut draft.placements.placements[0];
        after.translation[0] += 4.0;
        let after = after.clone();
        let removed = draft.placements.placements.pop().unwrap();
        let scene = draft.scene_id.clone();
        placement_deletion::mark_deleted(&mut world.commands(), &mut session, &scene, &removed.id);
        placement_deletion::mark_deleted(&mut world.commands(), &mut session, &scene, "removed");
        session.undo.push(EditorCommand::PlacementRemoved { index: 1, record: removed, had_author_preview: false });
        session.undo.push(EditorCommand::PlacementChanged { record_index: 0, before: before.clone(), after });
        session.revision += 1;
        before
    });
    assert!(clean.verify(&world).is_err());
    // 确认窗打开后等长改写磁盘，放弃不能用盘点时的旧版清掉当前草稿。
    let mut stale = inspect(&world, &fixture.0, &path).unwrap();
    wait(|| stale.poll(&world));
    let mut changed = original.clone();
    *changed.last_mut().unwrap() ^= 1;
    std::fs::write(&path, &changed).unwrap();
    let mut failed = resolve(&mut world, stale, false).unwrap();
    let reply = wait(|| failed.poll(&mut world, |_| Ok(())).map(Ok));
    assert!(reply.is_err_and(|error| error.contains("等待确认时已变化")));
    assert_eq!(std::fs::read(&path).unwrap(), changed);
    let session = world.resource::<EditorAuthoringSession>();
    assert!(!session.saving && session.undo.len() == 3);
    assert_ne!(session.draft.as_ref().unwrap().placements.placements[0], original_record);
    std::fs::write(&path, &original).unwrap();
    let mut dirty = inspect(&world, &fixture.0, &path).unwrap();
    wait(|| dirty.poll(&world));
    assert!(dirty.has_drafts(), "同一个主 GLB 内的摆放变更必须进入交接确认");
    let mut pending = resolve(&mut world, dirty, false).unwrap();
    assert!(wait(|| pending.poll(&mut world, |_| Ok(()))).saved_sha256.is_none());
    let session = world.resource::<EditorAuthoringSession>();
    let draft = session.draft.as_ref().unwrap();
    let official = read_scene_placements(&original, &relative).unwrap();
    assert_eq!(draft.placements.placements[0], original_record);
    assert_eq!(draft.placements.placements, official.placements);
    assert!(!draft.source_glb_edits.differs_at(&other, "other.glb"));
    assert_eq!(session.undo.len(), 1);
    assert!(Arc::ptr_eq(&draft.glb_deletions, &pending_files));
    let remaining = session.placement_deletions.snapshots();
    assert_eq!(remaining.iter().map(|intent| intent.id.as_str()).collect::<Vec<_>>(), ["removed"]);
    assert_eq!(std::fs::read(fixture.0.join("removed.glb")).unwrap(), original_removed);
    assert_eq!(std::fs::read(&path).unwrap(), original);
    assert_eq!(std::fs::read(fixture.0.join("other.glb")).unwrap(), original_other);
    assert!(world.resource::<SceneEditorState>().dirty);
}

#[test]
fn joint_edits_require_the_scene_transaction_before_any_file_or_history_changes() {
    let fixture = Fixture::new();
    let original_a = fixture.model("a.glb");
    fixture.model("b.glb");
    let mut draft = test_heightfield_draft(Arc::new(vec![0; 121]));
    draft.placement_glb_hash = Some("original".into());
    let main = fixture.0.join(draft.placements_path());
    let a = fixture.stage(&SourceGlbEdits::default(), "a.glb", "甲");
    let both = fixture.stage(&a, "b.glb", "乙");
    draft.source_glb_edits = both.clone();
    let building = EditorCommand::BuildingTerrainChanged(Box::new(BuildingTerrainChange {
        placement: BuildingPlacementChange::Added {
            record_index: 0, record: crate::viewport::placement_move::interaction_tests::record(),
        },
        heights: vec![HeightChange { index: 0, before: 0.0, after: 3.0 }],
    }));
    // 同一笔历史改了两份源文件，另一笔历史把摆放与地形高度绑定；两侧都须保持可撤销。
    let mut world = World::new();
    world.insert_resource(EditorAuthoringSession { draft: Some(draft), undo: vec![source_command(
        SourceGlbEdits::default(), both.clone())].into(), redo: vec![building].into(), ..default() });
    for target in [main, fixture.0.join("a.glb")] {
        assert!(inspect(&world, &fixture.0, &target).err().unwrap().contains("联合编辑"));
    }
    let session = world.resource::<EditorAuthoringSession>();
    session.draft.as_ref().unwrap().source_glb_edits.verify_current(&both).unwrap();
    assert_eq!((session.undo.len(), session.redo.len()), (1, 1));
    assert_eq!(std::fs::read(fixture.0.join("a.glb")).unwrap(), original_a);
}

#[test]
fn cancelling_or_rejecting_the_other_workbench_keeps_the_scene_draft() {
    let fixture = Fixture::new();
    let original = fixture.model("a.glb");
    let path = fixture.0.join("a.glb");
    let edit = fixture.stage(&SourceGlbEdits::default(), "a.glb", "未保存");
    let mut draft = test_heightfield_draft(Arc::new(vec![0; 121]));
    draft.source_glb_edits = edit.clone();
    let mut world = World::new();
    world.insert_resource(EditorAuthoringSession { draft: Some(draft), ..default() });
    for cancel in [true, false] {
        let mut inspection = inspect(&world, &fixture.0, &path).unwrap();
        wait(|| inspection.poll(&world));
        let mut pending = resolve(&mut world, inspection, false).unwrap();
        if cancel {
            assert!(pending.cancel_discard(&mut world));
        } else {
            let result = wait(|| pending.poll(&mut world, |_| Err("模型版本已变化".into())).map(Ok));
            assert_eq!(result.err().unwrap(), "模型版本已变化");
        }
        let session = world.resource::<EditorAuthoringSession>();
        session.draft.as_ref().unwrap().source_glb_edits.verify_current(&edit).unwrap();
        assert!(!session.saving);
    }
    assert_eq!(std::fs::read(path).unwrap(), original);
}

#[test]
fn failed_runtime_candidate_restores_the_preview_asset_and_keeps_author_history() {
    use bevy::asset::{AssetEvent, AssetLoadFailedEvent, AssetPlugin};
    use feathrise_scene::{DynamicWaterStatus, ScenePlacementRuntimePhase, ScenePlacementRuntimeStatus, TerrainWaterRebuildRequest};
    use feathrise_scene_content::{ActiveDynamicScene, SceneAuthorPreview, SceneAuthorPreviewHandles, SceneManifestAsset, SceneWaterAsset, SceneWaterMaskAsset};
    let fixture = Fixture::new();
    let (mut draft, original) = fixture.main_scene(vec![crate::viewport::placement_move::interaction_tests::record()]);
    let scene = draft.scene_id.clone();
    let path = fixture.0.join(draft.placements_path());
    let official = draft.placements.placements[0].clone();
    draft.placements.placements[0].translation[0] += 2.0;
    let edited = draft.placements.placements[0].clone();

    let mut app = App::new();
    app.insert_resource(SCENE_IO);
    app.add_plugins((MinimalPlugins, AssetPlugin::default())).init_asset::<ScenePlacementsAsset>()
        .add_message::<AssetEvent<SceneManifestAsset>>().add_message::<AssetLoadFailedEvent<SceneManifestAsset>>()
        .add_message::<AssetEvent<SceneWaterAsset>>().add_message::<AssetLoadFailedEvent<SceneWaterAsset>>()
        .add_message::<AssetEvent<SceneWaterMaskAsset>>().add_message::<AssetLoadFailedEvent<SceneWaterMaskAsset>>()
        .add_message::<TerrainWaterRebuildRequest>().add_message::<feathrise_scene::ScenePlacementRebuildRequest>()
        .init_resource::<WaterFileHandoff>().init_resource::<DynamicWaterStatus>()
        .init_resource::<ScenePlacementRuntimeStatus>().init_resource::<bevy::diagnostic::FrameCount>()
        .insert_resource(SceneEditorState { open: true, dirty: true, ..default() })
        .insert_resource(ActiveDynamicScene { scene_id: Some(scene.clone()) })
        .add_systems(Update, crate::authoring::water_handoff::poll_water_file_handoff);
    let placements = app.world_mut().resource_mut::<Assets<ScenePlacementsAsset>>().add(draft.placements.clone());
    app.insert_resource(SceneAuthorPreview { active: Some(SceneAuthorPreviewHandles { scene_id: scene.clone(),
        placements: placements.clone(), portals: default(), boundaries: None }) });
    let preview = app.world_mut().spawn(crate::components::EditorPlacedAsset).id();
    let mut session = EditorAuthoringSession { draft: Some(draft), undo: vec![EditorCommand::PlacementChanged {
        record_index: 0, before: official.clone(), after: edited.clone(),
    }].into(), ..default() };
    session.placement_previews.insert(edited.id.clone(), preview);
    app.insert_resource(session);
    let mut inspection = inspect(app.world(), &fixture.0, &path).unwrap();
    wait(|| inspection.poll(app.world()));
    let mut pending = resolve(app.world_mut(), inspection, false).unwrap();
    let deadline = Instant::now() + Duration::from_secs(10);
    while pending.checking_preview.is_none() {
        assert!(pending.poll(app.world_mut(), |_| panic!("正式画面通过前不能清模型草稿")).is_none());
        assert!(Instant::now() < deadline);
        std::thread::yield_now();
    }
    assert_eq!(app.world().resource::<Assets<ScenePlacementsAsset>>().get(&placements).unwrap().placements[0], official);
    let mut runtime = app.world_mut().resource_mut::<ScenePlacementRuntimeStatus>();
    runtime.scene_id = Some(scene);
    runtime.phase = ScenePlacementRuntimePhase::Failed;
    runtime.attempt_revision += 1;
    runtime.detail = "场景交接故障夹具".into();
    app.update();
    let error = pending.poll(app.world_mut(), |_| panic!("失败不能清旧模型草稿")).unwrap().err().unwrap();
    assert!(error.contains("场景交接故障夹具"));
    let session = app.world().resource::<EditorAuthoringSession>();
    assert!(session.undo.len() == 1 && !session.saving && !pending.adopted());
    assert_eq!(session.draft.as_ref().unwrap().placements.placements[0], edited);
    assert_eq!(app.world().resource::<Assets<ScenePlacementsAsset>>().get(&placements).unwrap().placements[0], edited);
    assert!(app.world().get_entity(preview).is_ok());
    assert_eq!(std::fs::read(path).unwrap(), original);
}
