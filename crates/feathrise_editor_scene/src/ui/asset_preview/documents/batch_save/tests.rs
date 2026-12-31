//! 真实临时文件验证批量范围、独立失败、保存点、代次隔离与单飞，不改正式资产。

use super::super::{io, resources::DocumentState, session, types::*};
use super::super::project_close::{latest_files, latest_is_batch, planned_files};
use feathrise_editor_core::save_report::{SaveState, SaveOwner};
use super::{control, resources::DocumentBatchSaveState, types::*};
use feathrise_editor_core::PresetWorkspaceState;
use crate::{
    asset_catalog::document_format,
};
use bevy::prelude::*;
use std::{
    path::PathBuf,
    sync::{
        Arc,
        atomic::{AtomicU64, Ordering},
    },
    time::Duration,
};

static NEXT: AtomicU64 = AtomicU64::new(0);
struct Fixture {
    root: PathBuf,
    parent: PathBuf,
    owner: String,
}
impl Fixture {
    fn new() -> Self {
        let parent = std::env::temp_dir().canonicalize().unwrap();
        let owner = format!(
            "rpg-batch-save-{}-{}-{}",
            std::process::id(),
            std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        );
        let root = parent.join(&owner);
        std::fs::create_dir(&root).unwrap(); // 独占创建本轮夹具，不接管同名旧目录。
        let root = root.canonicalize().unwrap();
        std::fs::write(root.join(".feathrise-test-owner"), &owner).unwrap();
        Self { root, parent, owner }
    }
    fn doc(&self, path: &str, original: &str, draft: &str) -> Document {
        std::fs::write(self.root.join(path), original).unwrap();
        let (disk, source) = io::load(&self.root, path).unwrap();
        let mut doc = Document {
            path: path.into(),
            format: document_format(path).unwrap(),
            generation: 1,
            disk,
            pages: source.pages,
            source: source.text,
            revision: 0,
            saved_revision: 0,
            history: default(),
            preview: Arc::new(Vec::new()),
            preview_revision: None,
            preview_clipped: false,
            mode: ViewMode::Edit,
            preview_scroll: Vec2::ZERO,
            confirm_reload: false,
            external: default(),
            status: String::new(),
        };
        doc.edit(draft);
        doc
    }
    fn app(&self, docs: Vec<Document>) -> App {
        let mut app = App::new();
    app.insert_resource(feathrise_editor_documents::content_operations());
        app.add_plugins(MinimalPlugins)
            .insert_resource(DocumentState {
                root: self.root.clone(),
                active: docs.first().map(|doc| doc.path.clone()),
                documents: docs,
                ..default()
            })
            .init_resource::<DocumentBatchSaveState>()
            .add_systems(Update, session::drive_tasks);
        app
    }
    fn read(&self, path: &str) -> String {
        std::fs::read_to_string(self.root.join(path)).unwrap()
    }
}
impl Drop for Fixture {
    fn drop(&mut self) {
        // 先核对临时父根、绝对路径和本轮归属，再修改只读权限或递归清理。
        if !self.root.is_absolute()
            || self.root.parent() != Some(self.parent.as_path())
            || self.root.canonicalize().ok().as_ref() != Some(&self.root)
            || std::fs::read_to_string(self.root.join(".feathrise-test-owner")).ok().as_deref() != Some(self.owner.as_str())
        {
            return;
        }
        for entry in std::fs::read_dir(&self.root).unwrap().flatten() {
            if let Ok(metadata) = entry.metadata() {
                let mut permissions = metadata.permissions();
                if permissions.readonly() {
                    permissions.set_readonly(false);
                    let _ = std::fs::set_permissions(entry.path(), permissions);
                }
            }
        }
        let _ = std::fs::remove_dir_all(&self.root);
    }
}
fn request(app: &mut App, scope: SaveScope) {
    app.world_mut()
        .resource_scope(|world, mut state: Mut<DocumentBatchSaveState>| {
            super::request(
                &mut state,
                &mut world.resource_mut::<DocumentState>(),
                scope,
                feathrise_editor_documents::content_operations(),
            );
        });
}
fn settle(app: &mut App) {
    for _ in 0..3000 {
        app.update();
        if app.world().resource::<DocumentState>().io.is_none() {
            return;
        }
        std::thread::sleep(Duration::from_millis(1));
    }
    panic!("批量文件任务未在3秒内完成");
}

#[test]
fn batch_save_all_includes_parked_and_closed_drafts_but_never_clean_files() {
    let f = Fixture::new();
    let docs = vec![
        f.doc("a.md", "旧甲", "新甲"),
        f.doc("b.rs", "old", "new"),
        f.doc("clean.toml", "key=1", "key=1"),
    ];
    let mut app = f.app(docs);
    let mut workspace = PresetWorkspaceState::default();
    {
        let mut docs = app.world_mut().resource_mut::<DocumentState>();
        docs.expand("a.md".into(), &mut workspace).unwrap();
        docs.expand("b.rs".into(), &mut workspace).unwrap();
        docs.close_all_tabs(); // 已关闭的文档页仍有草稿，保存全部不能遗漏。
    }
    request(&mut app, SaveScope::All);
    settle(&mut app);
    let docs = app.world().resource::<DocumentState>();
    assert_eq!(docs.active.as_deref(), Some("a.md"));
    assert!(docs.documents.iter().all(|doc| !doc.dirty()));
    assert!(docs.documents[0].history.can_undo());
    assert_eq!(f.read("a.md"), "新甲");
    assert_eq!(f.read("b.rs"), "new");
    assert_eq!(f.read("clean.toml"), "key=1");
    let report = app.world().resource::<DocumentBatchSaveState>();
    assert_eq!(report.files.len(), 2);
    assert!(
        report
            .files
            .iter()
            .all(|file| file.outcome == FileOutcome::Saved)
    );
    assert!(!report.running);
}

#[test]
fn batch_save_project_source_success_receipt_finishes_report() {
    check_project_source_receipt(false);
}

#[test]
fn batch_save_project_source_conflict_receipt_reports_failure() {
    check_project_source_receipt(true);
}

fn check_project_source_receipt(conflict: bool) {
    let f = Fixture::new();
    std::fs::create_dir(f.root.join("src")).unwrap();
    std::fs::create_dir(f.root.join("assets")).unwrap();
    let mut source = f.doc("src/main.rs", "// 原源码\n", "// 已提交的源码草稿\n");
    source.path = "project://src/main.rs".into();
    let mut asset = f.doc("assets/notes.md", "原资产\n", "已提交的资产草稿\n");
    asset.path = "notes.md".into();
    if conflict {
        std::fs::write(f.root.join("src/main.rs"), "// 外部修改\n").unwrap();
    }
    let mut app = f.app(vec![source, asset]);
    {
        let mut documents = app.world_mut().resource_mut::<DocumentState>();
        documents.root = f.root.join("assets");
        documents.project_root = Some(f.root.clone());
    }
    // 工程关闭走原保存桥，仍须等待同一份后台逐文件回执，失败不能放行退出。
    assert_eq!(super::super::project_close::request(app.world_mut()), Ok(()));
    assert_eq!(super::super::project_close::poll(app.world()), Ok(false));
    settle(&mut app);
    assert_eq!(f.read("src/main.rs"), if conflict { "// 外部修改\n" } else { "// 已提交的源码草稿\n" });
    assert_eq!(f.read("assets/notes.md"), "已提交的资产草稿\n");
    let documents = app.world().resource::<DocumentState>();
    assert_eq!(documents.documents[0].dirty(), conflict);
    assert!(!documents.documents[1].dirty());
    assert_eq!(documents.documents[0].source_text(), "// 已提交的源码草稿\n");
    let report = app.world().resource::<DocumentBatchSaveState>();
    assert!(!report.running);
    assert_eq!(report.files.len(), 2);
    assert_eq!((report.files[0].outcome.clone(), report.project_close_result().is_err()),
        (if conflict { FileOutcome::Failed } else { FileOutcome::Saved }, conflict),
        "源码回执必须结清报告行，真实冲突必须向工程关闭返回失败");
    assert_eq!(report.files[1].outcome, FileOutcome::Saved);
    if conflict {
        assert!(report.files[0].detail.contains("外部修改"));
        let error = super::super::project_close::poll(app.world()).unwrap_err();
        assert!(error.contains("src/main.rs") && error.contains("外部修改"));
        assert!(!error.contains("project://"), "内部文档命名空间不能出现在关闭错误文案中");
    } else {
        assert_eq!(super::super::project_close::poll(app.world()), Ok(true));
    }
}

#[test]
fn batch_save_project_and_asset_with_equal_display_paths_both_reach_disk() {
    let f = Fixture::new();
    std::fs::create_dir(f.root.join("src")).unwrap();
    std::fs::create_dir(f.root.join("assets")).unwrap();
    std::fs::create_dir(f.root.join("assets/src")).unwrap();
    let mut source = f.doc("src/main.rs", "// 原源码\n", "// 新源码\n");
    source.path = "project://src/main.rs".into();
    let mut asset = f.doc("assets/src/main.rs", "// 原资产\n", "// 新资产\n");
    asset.path = "src/main.rs".into();
    // 用户先打开源码再打开同显示路径资产，两份物理文件必须分别冻结并完成原保存事务。
    let mut app = f.app(vec![source, asset]);
    {
        let mut documents = app.world_mut().resource_mut::<DocumentState>();
        documents.root = f.root.join("assets");
        documents.project_root = Some(f.root.clone());
    }
    let plan = planned_files(app.world(), None);
    assert_eq!(plan.len(), 2);
    assert_eq!(plan[0].document.key.as_os_str(), "project://src/main.rs");
    assert_eq!(plan[0].path, f.root.join("src/main.rs"));
    assert_eq!(plan[1].path, f.root.join("assets/src/main.rs"));
    assert_eq!(planned_files(app.world(), Some(&plan[1].document.key)), &plan[1..]);
    request(&mut app, SaveScope::All);
    settle(&mut app);
    for (row, frozen) in latest_files(app.world()).unwrap().iter().zip(&plan) {
        assert_eq!(row.state, SaveState::Written);
        assert_eq!(row.path, frozen.path);
        assert_eq!(row.document.key, frozen.document.key);
    }
    assert_eq!(f.read("src/main.rs"), "// 新源码\n");
    assert_eq!(f.read("assets/src/main.rs"), "// 新资产\n",
        "同显示路径的资产不能被源码报告行当作重复文件跳过");
    assert!(app.world().resource::<DocumentState>().documents.iter().all(|doc| !doc.dirty()));
    let report = app.world().resource::<DocumentBatchSaveState>();
    assert_eq!(report.files.len(), 2);
    assert!(report.files.iter().all(|file| file.outcome == FileOutcome::Saved));
    assert!(!report.running);
    assert_eq!(report.project_close_result(), Ok(true));
}

#[test]
fn batch_save_only_saves_actual_batch_files_using_their_current_manual_edits() {
    let f = Fixture::new();
    let docs = vec![
        f.doc("a.txt", "old", "replaced"),
        f.doc("other.txt", "old", "unrelated"),
        f.doc("clean.txt", "clean", "clean"),
    ];
    let keys = vec![docs[0].source_key(), docs[2].source_key()];
    let mut app = f.app(docs);
    app.world_mut().resource_mut::<DocumentState>().documents[0].edit("手工修改替换结果");
    request(&mut app, SaveScope::Batch(keys));
    settle(&mut app);
    assert_eq!(f.read("a.txt"), "手工修改替换结果");
    assert_eq!(latest_files(app.world()).unwrap()[1].state, SaveState::Unchanged);
    assert_eq!(f.read("other.txt"), "old");
    let docs = app.world().resource::<DocumentState>();
    assert!(!docs.documents[0].dirty());
    assert!(docs.documents[1].dirty());
    assert_eq!(
        app.world().resource::<DocumentBatchSaveState>().files[1].outcome,
        FileOutcome::Unmodified
    );
}

#[test]
fn batch_save_invalid_json_external_changes_and_readonly_each_fail_without_stopping_later_files() {
    let f = Fixture::new();
    let docs = vec![
        f.doc("first.md", "old", "saved first"),
        f.doc("bad.JSON", "{\"值\":1}", "{\"值\":}"),
        f.doc("external.toml", "k=1", "k=2"),
        f.doc("readonly.wgsl", "old", "draft"),
        f.doc("last.rs", "old", "saved last"),
    ];
    std::fs::write(f.root.join("external.toml"), "external=3").unwrap();
    let mut permissions = std::fs::metadata(f.root.join("readonly.wgsl"))
        .unwrap()
        .permissions();
    permissions.set_readonly(true);
    std::fs::set_permissions(f.root.join("readonly.wgsl"), permissions).unwrap();
    let mut app = f.app(docs);
    request(&mut app, SaveScope::All);
    settle(&mut app);
    assert_eq!(f.read("first.md"), "saved first");
    assert_eq!(f.read("last.rs"), "saved last");
    assert_eq!(f.read("bad.JSON"), "{\"值\":1}");
    assert_eq!(f.read("external.toml"), "external=3");
    assert_eq!(f.read("readonly.wgsl"), "old");
    let report = app.world().resource::<DocumentBatchSaveState>();
    assert_eq!(
        report
            .files
            .iter()
            .filter(|file| file.outcome == FileOutcome::Saved)
            .count(),
        2
    );
    assert_eq!(
        report
            .files
            .iter()
            .filter(|file| file.outcome == FileOutcome::Failed)
            .count(),
        3
    );
    assert!(report.files[1].detail.contains("JSON第1行"));
    assert!(report.files[2].detail.contains("外部修改"));
    assert!(report.files[3].detail.contains("只读"));
    let rows = latest_files(app.world()).unwrap();
    assert_eq!(rows.iter().map(|row| row.state).collect::<Vec<_>>(), [
        SaveState::Written, SaveState::Failed, SaveState::Conflict, SaveState::Failed, SaveState::Written,
    ]);
    assert_eq!(rows[2].detail.as_ref(), Some(&report.files[2].detail));
    let docs = app.world().resource::<DocumentState>();
    assert!(docs.documents[1..4].iter().all(|doc| doc.dirty()));
    assert_eq!(docs.documents[1].history_save_point(), Some(0), "语法拒绝保留原正文保存点");
    assert_eq!(docs.documents[2].saved_revision, 0);
    assert_eq!(docs.documents[2].history_save_point(), None);
    assert_eq!(docs.documents[4].history_save_point(), Some(1));
    assert!(!docs.documents[4].dirty());
    assert!(std::fs::read_dir(&f.root).unwrap().all(|entry| {
        !entry
            .unwrap()
            .file_name()
            .to_string_lossy()
            .contains("stage")
    }));
}

#[test]
fn batch_save_keeps_bom_and_mixed_raw_line_endings() {
    let f = Fixture::new();
    let doc = f.doc("mixed.txt", "\u{feff}甲\r\n乙\n丙\r\n", "甲\n新乙\n丙\n");
    let mut app = f.app(vec![doc]);
    request(&mut app, SaveScope::All);
    settle(&mut app);
    assert_eq!(f.read("mixed.txt"), "\u{feff}甲\r\n新乙\n丙\r\n");
}

#[test]
fn batch_save_receipt_keeps_new_input_and_updates_disk_baseline_for_retry() {
    let f = Fixture::new();
    let doc = f.doc("a.txt", "old", "clicked draft");
    let mut app = f.app(vec![doc]);
    request(&mut app, SaveScope::All);
    let running = latest_files(app.world()).unwrap().clone();
    assert!(latest_is_batch(app.world()), "即使只有一个文件也应标明保存范围");
    assert!(Arc::ptr_eq(&running, latest_files(app.world()).unwrap()));
    assert_eq!(running[0].state, SaveState::Running);
    app.world_mut().resource_mut::<DocumentState>().documents[0].edit("later draft");
    settle(&mut app);
    let completed = latest_files(app.world()).unwrap();
    assert!(!Arc::ptr_eq(&running, completed));
    assert_eq!(completed[0].document, running[0].document);
    assert_eq!(completed[0].state, SaveState::Written);
    let doc = &app.world().resource::<DocumentState>().documents[0];
    assert_eq!(completed[0].document.revision, doc.saved_revision);
    assert_ne!(doc.content_revision(), doc.saved_revision);
    assert_eq!(f.read("a.txt"), "clicked draft");
    assert!(app.world().resource::<DocumentState>().documents[0].dirty());
    assert!(
        app.world().resource::<DocumentBatchSaveState>().files[0]
            .detail
            .contains("之后的修改")
    );
    request(&mut app, SaveScope::All);
    settle(&mut app);
    assert_eq!(f.read("a.txt"), "later draft");
    assert!(!app.world().resource::<DocumentState>().documents[0].dirty());
}

#[test]
fn batch_save_undo_content_identity_marks_only_saved_snapshot_clean() {
    let f = Fixture::new();
    let mut doc = f.doc("a.txt", "old", "first");
    doc.edit("second");
    doc.travel(false);
    assert_ne!(doc.content_revision(), doc.revision);
    let mut app = f.app(vec![doc]);
    request(&mut app, SaveScope::All);
    settle(&mut app);
    assert_eq!(f.read("a.txt"), "first");
    let mut docs = app.world_mut().resource_mut::<DocumentState>();
    assert!(!docs.documents[0].dirty());
    docs.documents[0].travel(true);
    assert!(docs.documents[0].dirty());
    docs.documents[0].travel(false);
    assert!(!docs.documents[0].dirty());
}

#[test]
fn batch_save_generation_mismatch_reports_failed_scope_and_never_saves_reloaded_file() {
    let f = Fixture::new();
    let mut doc = f.doc("a.txt", "old", "new generation draft");
    let old_key = doc.source_key();
    doc.generation = 2;
    let mut app = f.app(vec![doc]);
    request(&mut app, SaveScope::Batch(vec![old_key]));
    let stale = &latest_files(app.world()).unwrap()[0];
    assert_eq!(stale.state, SaveState::Skipped);
    assert_eq!(stale.document.owner, SaveOwner::Generation(1));
    assert!(app.world().resource::<DocumentState>().io.is_none());
    assert_eq!(f.read("a.txt"), "old");
    assert!(app.world().resource::<DocumentState>().documents[0].dirty());
    assert_eq!(
        app.world().resource::<DocumentBatchSaveState>().files[0].outcome,
        FileOutcome::Failed
    );
}

#[test]
fn project_close_waits_for_its_batch_and_rejects_a_replaced_receipt() {
    use super::super::project_close;
    let f = Fixture::new();
    let mut app = f.app(vec![f.doc("a.txt", "old", "clicked")]);
    project_close::request(app.world_mut()).unwrap();
    settle(&mut app);
    assert_eq!(project_close::poll(app.world()), Ok(true));
    app.world_mut().resource_mut::<DocumentBatchSaveState>().running = true;
    assert_eq!(project_close::poll(app.world()), Ok(false));
    app.world_mut().resource_mut::<DocumentBatchSaveState>().running = false;
    app.world_mut().resource_mut::<DocumentState>().documents[0].edit("manual");
    request(&mut app, SaveScope::All);
    settle(&mut app);
    assert_eq!(f.read("a.txt"), "manual");
    assert!(project_close::poll(app.world()).unwrap_err().contains("批次已变化"));
}

#[test]
fn project_close_requires_adoption_even_when_the_replacement_session_is_clean() {
    use feathrise_editor_animation_model::{
        data::{AnimationDocument, tests::test_document},
        resources::{AnimationEditorState, Session},
    };
    use feathrise_editor_project_save::{ProjectSavePlugin, ProjectSaveProgress, ProjectSaveReport,
        project_save_progress, request_save_all};

    for removed in [false, true] {
        let f = Fixture::new();
        let mut app = f.app(vec![f.doc("a.txt", "old", "clicked")]);
        let model = f.root.join("later.glb");
        let bytes = test_document().disk_bytes().clone();
        std::fs::write(&model, bytes.as_ref()).unwrap();
        let mut session = Session::new(AnimationDocument::load(&model).unwrap());
        session.saved_cursor = None;
        let mut animation = AnimationEditorState::default();
        animation.sessions.insert(model.clone(), session);
        crate::standalone::project_close::install(&mut app);
        app.add_plugins(ProjectSavePlugin).insert_resource(animation);
        app.update();
        request_save_all(app.world_mut()).unwrap();
        app.update();
        // 任务已受理，旧文件仍应写盘。移除文档和同名重开都不会留下脏位来代替采用检查。
        {
            let mut docs = app.world_mut().resource_mut::<DocumentState>();
            assert!(docs.io.is_some());
            if removed {
                docs.documents.clear();
            } else {
                let doc = &mut docs.documents[0];
                doc.generation += 1;
                doc.saved_revision = doc.content_revision();
                assert!(!doc.dirty());
            }
        }
        settle(&mut app);
        assert_eq!(f.read("a.txt"), "clicked");
        assert!(matches!(project_save_progress(app.world()), ProjectSaveProgress::Failed { .. }));
        let report = app.world().resource::<ProjectSaveReport>();
        assert_eq!(report.len(), 2);
        assert_eq!(report.get(0).unwrap().state, SaveState::PendingAdoption);
        assert_eq!(report.get(1).unwrap().state, SaveState::Skipped);
        assert_eq!(report.get(1).unwrap().path, model);
        assert_eq!(std::fs::read(&model).unwrap(), bytes.as_ref());
    }
}

#[test]
fn batch_save_late_reply_cannot_clear_new_generation_or_other_root_draft() {
    for root_changed in [false, true] {
        let f = Fixture::new();
        let doc = f.doc("a.txt", "old", "clicked");
        let mut app = f.app(vec![doc]);
        request(&mut app, SaveScope::All);
        {
            let mut docs = app.world_mut().resource_mut::<DocumentState>();
            if root_changed {
                docs.root = f.root.join("other-assets");
            } else {
                docs.documents[0].generation = 2;
            }
            docs.documents[0].edit("new session draft");
        }
        settle(&mut app);
        assert_eq!(f.read("a.txt"), "clicked");
        assert!(app.world().resource::<DocumentBatchSaveState>().project_close_result().is_err());
        if root_changed {
            assert!(latest_files(app.world()).is_none());
        } else {
            assert_eq!(latest_files(app.world()).unwrap()[0].state, SaveState::PendingAdoption);
        }
        assert!(app.world().resource::<DocumentState>().documents[0].dirty());
        assert_eq!(
            app.world().resource::<DocumentState>().documents[0].saved_revision,
            0
        );
    }
}

#[test]
fn batch_save_single_flight_and_pending_load_reject_without_replacing_report_ticket() {
    let f = Fixture::new();
    let doc = f.doc("a.txt", "old", "draft");
    let mut app = f.app(vec![doc]);
    request(&mut app, SaveScope::All);
    let ticket = app.world().resource::<DocumentBatchSaveState>().ticket;
    request(&mut app, SaveScope::All);
    assert_eq!(
        app.world().resource::<DocumentBatchSaveState>().ticket,
        ticket
    );
    assert_eq!(
        app.world().resource::<DocumentBatchSaveState>().files.len(),
        1
    );
    settle(&mut app);
    app.world_mut().resource_mut::<DocumentState>().pending_load = Some(LoadRequest {
        path: "a.txt".into(),
        ticket: 10,
        expected_document: None,
    });
    request(&mut app, SaveScope::All);
    assert_eq!(
        app.world().resource::<DocumentBatchSaveState>().ticket,
        ticket
    );
}

#[test]
fn batch_save_inflight_undone_sessions_are_not_evicted_or_closed_as_unmodified() {
    let f = Fixture::new();
    let docs = (0..8)
        .map(|i| f.doc(&format!("{i}.txt"), "old", "clicked"))
        .collect();
    let mut app = f.app(docs);
    let mut workspace = PresetWorkspaceState::default();
    for i in 0..8 {
        app.world_mut()
            .resource_mut::<DocumentState>()
            .expand(format!("{i}.txt"), &mut workspace)
            .unwrap();
    }
    request(&mut app, SaveScope::All);
    {
        let mut docs = app.world_mut().resource_mut::<DocumentState>();
        for doc in &mut docs.documents {
            doc.travel(false);
            assert!(!doc.dirty());
        }
        assert_eq!(docs.close_unmodified_tabs(), None);
        assert_eq!(docs.tab_count(), 8);
        docs.close_all_tabs();
        assert!(docs.expand("ninth.txt".into(), &mut workspace).is_err());
        assert_eq!(docs.documents.len(), 8);
    }
    settle(&mut app);
    let docs = app.world().resource::<DocumentState>();
    assert!(
        docs.documents.iter().all(|doc| doc.dirty()),
        "撤销后的内容与刚保存的提交快照不同"
    );
    assert!(docs.saving_batch.is_empty());
}

#[test]
fn batch_save_and_single_save_revoke_history_if_bound_asset_root_disappears() {
    for batch in [false, true] {
        let f = Fixture::new();
        let assets = f.root.join("assets");
        std::fs::create_dir(&assets).unwrap();
        let mut doc = f.doc("assets/notes.md", "old", "draft");
        doc.path = "notes.md".into();
        assert_eq!(doc.history_save_point(), Some(0));
        let mut app = f.app(vec![doc]);
        {
            let mut docs = app.world_mut().resource_mut::<DocumentState>();
            docs.root = assets.clone();
            docs.project_root = Some(f.root.clone());
        }
        std::fs::rename(&assets, f.root.join("moved")).unwrap();
        if batch { request(&mut app, SaveScope::All); }
        else { app.world_mut().resource_mut::<DocumentState>().request_save(); }
        settle(&mut app);
        let doc = &app.world().resource::<DocumentState>().documents[0];
        assert!(doc.status.contains("核验资产目录") && doc.dirty());
        assert_eq!(doc.history_save_point(), None);
        assert_eq!(doc.source_text(), "draft");
        assert_eq!(f.read("moved/notes.md"), "old");
        assert!(!assets.exists());
    }
}

#[test]
fn batch_save_over_byte_limit_fails_only_that_file() {
    let f = Fixture::new();
    let docs = vec![
        f.doc("big.txt", "old", &"中".repeat(100_000)),
        f.doc("later.txt", "old", "saved"),
    ];
    let mut app = f.app(docs);
    // 单项在共用写入层检查编码字节数，批量在写入前预检。两者都没核验或改写原文件。
    app.world_mut().resource_mut::<DocumentState>().request_save();
    settle(&mut app);
    let big = &app.world().resource::<DocumentState>().documents[0];
    assert!(big.dirty() && big.status.contains("256 KiB"));
    assert_eq!(big.history_save_point(), Some(0));
    assert_eq!(f.read("big.txt"), "old");
    request(&mut app, SaveScope::All);
    settle(&mut app);
    assert_eq!(app.world().resource::<DocumentState>().documents[0].history_save_point(), Some(0));
    assert_eq!(f.read("big.txt"), "old");
    assert_eq!(f.read("later.txt"), "saved");
    assert!(app.world().resource::<DocumentState>().documents[0].dirty());
    assert!(
        app.world().resource::<DocumentBatchSaveState>().files[0]
            .detail
            .contains("256 KiB")
    );
}

#[test]
fn batch_save_failed_json_can_be_fixed_and_retried_without_saving_clean_success_again() {
    let f = Fixture::new();
    let docs = vec![
        f.doc("bad.json", "{}", "{bad}"),
        f.doc("ok.txt", "old", "saved"),
    ];
    let mut app = f.app(docs);
    request(&mut app, SaveScope::All);
    settle(&mut app);
    app.world_mut().resource_mut::<DocumentState>().documents[0].edit("{\"好\":true}");
    request(&mut app, SaveScope::All);
    settle(&mut app);
    let report = app.world().resource::<DocumentBatchSaveState>();
    assert_eq!(report.files.len(), 1);
    assert_eq!(report.files[0].outcome, FileOutcome::Saved);
    assert_eq!(f.read("bad.json"), "{\"好\":true}");
    assert_eq!(app.world().resource::<DocumentState>().documents[0].history_save_point(), Some(2));
}

fn install_input(app: &mut App) {
    use crate::resources::{EditorTextInputGuard, SceneEditorNumericScrubMouseGuard, SceneEditorState};
    app.insert_resource(SceneEditorState {
        open: true,
        selected_asset: Some("a.txt".into()),
        ..default()
    })
    .init_resource::<EditorTextInputGuard>()
    .init_resource::<crate::ui::external_files::ExternalEditors>()
    .init_resource::<SceneEditorNumericScrubMouseGuard>()
    .init_resource::<PresetWorkspaceState>()
    .init_resource::<ButtonInput<KeyCode>>()
    .add_message::<super::SaveAllDocuments>()
    .add_systems(Update, control::input);
    app.world_mut().resource_mut::<DocumentState>().visible = true;
}

#[test]
fn batch_save_shortcut_consumes_shift_s_in_document_context_and_respects_input_and_modal_gates() {
    for gate in 0..4 {
        let f = Fixture::new();
        let docs = vec![f.doc("a.txt", "old", "new"), f.doc("b.txt", "old", "new")];
        let mut app = f.app(docs);
        install_input(&mut app);
        match gate {
            1 => {
                app.world_mut()
                    .resource_mut::<crate::resources::EditorTextInputGuard>()
                    .block_shortcuts = true
            }
            2 => app.world_mut().resource_mut::<DocumentState>().visible = false,
            3 => {
                let mut text = bevy::text::EditableText::default();
                text.queue_edit(bevy::text::TextEdit::Insert("待确认采用".into()));
                app.world_mut().spawn(text);
            }
            _ => (),
        }
        let mut keys = app.world_mut().resource_mut::<ButtonInput<KeyCode>>();
        keys.press(KeyCode::ControlRight);
        keys.press(KeyCode::ShiftRight);
        keys.press(KeyCode::KeyS);
        app.update();
        if gate == 0 {
            settle(&mut app);
            assert_eq!(f.read("a.txt"), "new");
            assert_eq!(f.read("b.txt"), "new");
        } else {
            assert!(app.world().resource::<DocumentState>().io.is_none());
            assert_eq!(f.read("a.txt"), "old");
            assert_eq!(f.read("b.txt"), "old");
        }
        if gate != 2 {
            assert!(
                !app.world()
                    .resource::<ButtonInput<KeyCode>>()
                    .just_pressed(KeyCode::KeyS)
            );
        }
    }
}

#[test]
fn batch_save_menu_validated_message_survives_the_same_frame_mouse_capture() {
    let f = Fixture::new();
    let doc = f.doc("a.txt", "old", "menu draft");
    let mut app = f.app(vec![doc]);
    install_input(&mut app);
    app.world_mut()
        .resource_mut::<crate::resources::SceneEditorNumericScrubMouseGuard>()
        .advance(true, true, false);
    app.world_mut().write_message(super::SaveAllDocuments);
    app.update();
    settle(&mut app);
    assert_eq!(f.read("a.txt"), "menu draft");
    assert_eq!(app.world().resource::<DocumentBatchSaveState>().ticket, 1);
}

#[test]
fn batch_save_does_not_steal_ctrl_s_from_the_current_file() {
    use crate::ui::sidebars::{EditorRightSidebarTab, SceneEditorSidebarState};
    let f = Fixture::new();
    let docs = vec![
        f.doc("a.txt", "old", "current"),
        f.doc("b.txt", "old", "background"),
    ];
    let mut app = f.app(docs);
    install_input(&mut app);
    let mut sidebar = SceneEditorSidebarState::default();
    sidebar.right = EditorRightSidebarTab::Assets;
    app.insert_resource(sidebar)
        .init_resource::<bevy::input_focus::InputFocus>()
        .add_systems(
            Update,
            super::super::interaction::actions.before(control::input),
        );
    let mut keys = app.world_mut().resource_mut::<ButtonInput<KeyCode>>();
    keys.press(KeyCode::ControlLeft);
    keys.press(KeyCode::KeyS);
    app.update();
    settle(&mut app);
    assert_eq!(f.read("a.txt"), "current");
    assert_eq!(f.read("b.txt"), "old");
    assert_eq!(app.world().resource::<DocumentBatchSaveState>().ticket, 0);
}

#[test]
fn batch_save_waits_for_existing_json_save_intent_instead_of_competing_for_io() {
    let f = Fixture::new();
    let doc = f.doc("a.json", "{}", "{\"value\":1}");
    let mut app = f.app(vec![doc]);
    app.world_mut()
        .resource_mut::<DocumentState>()
        .request_save();
    assert!(super::super::json::save_busy(
        app.world().resource::<DocumentState>()
    ));
    request(&mut app, SaveScope::All);
    assert!(app.world().resource::<DocumentState>().io.is_none());
    assert_eq!(app.world().resource::<DocumentBatchSaveState>().ticket, 0);
    assert_eq!(f.read("a.json"), "{}");
}

#[test]
fn batch_save_report_scroll_clamps_at_scaled_bounds_and_still_owns_wheel_at_the_end() {
    use bevy::{
        input::mouse::{MouseScrollUnit, MouseWheel},
        ui::RelativeCursorPosition,
    };
    let f = Fixture::new();
    let doc = f.doc("a.txt", "old", "old");
    let mut app = f.app(vec![doc]);
    install_input(&mut app);
    app.add_message::<MouseWheel>()
        .add_systems(Update, control::scroll);
    app.world_mut()
        .resource_mut::<DocumentBatchSaveState>()
        .shown = true;
    let view = app
        .world_mut()
        .spawn((
            super::components::SaveReportScroll,
            RelativeCursorPosition {
                cursor_over: true,
                normalized: Some(Vec2::ZERO),
            },
            ComputedNode {
                size: Vec2::new(600.0, 180.0),
                content_size: Vec2::new(600.0, 800.0),
                inverse_scale_factor: 0.5,
                ..default()
            },
            ScrollPosition::default(),
        ))
        .id();
    for _ in 0..2 {
        app.world_mut().write_message(MouseWheel {
            unit: MouseScrollUnit::Line,
            x: 0.0,
            y: -50.0,
            window: Entity::PLACEHOLDER,
            phase: bevy::input::touch::TouchPhase::Moved,
        });
        app.update();
        assert_eq!(app.world().get::<ScrollPosition>(view).unwrap().y, 310.0);
        assert!(
            app.world()
                .resource::<DocumentBatchSaveState>()
                .owns_wheel()
        );
    }
    app.update();
    assert!(
        !app.world()
            .resource::<DocumentBatchSaveState>()
            .owns_wheel()
    );
}
