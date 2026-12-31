//! 普通场景保存调度回归；领域目录/采用回归已随实际RPG适配归原游戏。
use super::*;
use feathrise_editor_project_save::{
    ProjectSavePlugin, ProjectSaveProgress, project_save_progress, cancel_project_save, request_save_all,
    test_support::{ActiveSave, ProjectSaveState, advance_project_save},
};
use crate::{authoring::EditorAuthoringSession, resources::SceneEditorState};
use std::{
    path::PathBuf,
    sync::atomic::{AtomicUsize, Ordering},
};

#[test]
fn save_observers_receive_both_authors_even_when_details_only_shows_the_last_request() {
    use crate::ui::asset_preview::documents::DocumentState;
    use feathrise_editor_animation_model::resources::AnimationEditorState;
    use feathrise_editor_domain_api::project_save::{ProjectSaveReport, SaveDocument, SaveFile, SaveFilesObserved, SaveKind, SaveOwner, SaveState};
    use std::sync::Arc;
    let mut app = App::new();
    install(&mut app);
    app.init_resource::<DocumentState>().init_resource::<AnimationEditorState>();
    let mut cursor = app.world().resource::<Messages<SaveFilesObserved>>().get_cursor();
    let text = |state| {
        let mut file = SaveFile::planned(SaveDocument {
            kind: SaveKind::Text, owner: SaveOwner::Generation(1),
            key: "a".into(), revision: 5, ticket: 7,
        }, "a".into(), "文件文档");
        file.state = state;
        Arc::from([file])
    };
    app.world_mut().resource_mut::<DocumentState>().save_files = Some(text(SaveState::Running));
    let mut glb = SaveFile::planned(SaveDocument {
        kind: SaveKind::Animation, owner: SaveOwner::Generation(2),
        key: "b.glb".into(), revision: 2, ticket: 1,
    }, "b.glb".into(), "独立 GLB");
    glb.state = SaveState::Failed;
    app.world_mut().resource_mut::<AnimationEditorState>().save_files = Some(Arc::from([glb]));
    app.update();
    let messages = app.world().resource::<Messages<SaveFilesObserved>>();
    let first = cursor.read(messages).cloned().collect::<Vec<_>>();
    assert_eq!(first.len(), 2);
    assert!(first[0].request < first[1].request);
    app.world_mut().resource_mut::<DocumentState>().save_files = Some(text(SaveState::Written));
    app.update();
    let messages = app.world().resource::<Messages<SaveFilesObserved>>();
    let late = cursor.read(messages).collect::<Vec<_>>();
    assert_eq!(late.len(), 1);
    assert_eq!(late[0].request, first[0].request);
    assert_eq!(app.world().resource::<ProjectSaveReport>().get(0).unwrap().state, SaveState::Failed);
    app.update();
    assert_eq!(cursor.read(app.world().resource::<Messages<SaveFilesObserved>>()).count(), 0);
}

#[test]
fn save_all_waits_for_inventory_and_includes_a_new_draft_before_its_cursor() {
    use feathrise_editor_animation_model::{data::tests::test_document, resources::{AnimationEditorState, Session}};
    let mut animation = AnimationEditorState::default();
    let first = PathBuf::from("C:/fixture/assets/00-before.glb");
    animation.sessions.insert(first.clone(), Session::new(test_document()));
    for index in 0..33 {
        let mut session = Session::new(test_document());
        session.saved_cursor = None;
        animation.sessions.insert(PathBuf::from(format!("C:/fixture/assets/{:02}.glb", index + 1)), session);
    }
    let mut app = App::new();
    install(&mut app);
    app.insert_resource(animation).add_plugins(ProjectSavePlugin);
    app.update(); // 盘点已越过第一条路径，尚未列出所有草稿。
    assert!(project_close_snapshot(app.world()).pending.is_some());
    request_save_all(app.world_mut()).unwrap();
    assert!(app.world().resource::<ProjectSaveState>().awaiting_animation_inventory);
    assert!(app.world().resource::<feathrise_editor_project_save::ProjectSaveReport>().preparing());
    cancel_project_save(app.world_mut());
    assert_eq!(project_save_progress(app.world()), ProjectSaveProgress::Idle);
    assert!(app.world().resource::<feathrise_editor_project_save::ProjectSaveReport>().stopped_before_dispatch());
    request_save_all(app.world_mut()).unwrap();
    app.world_mut().resource_mut::<AnimationEditorState>().sessions.get_mut(&first).unwrap().saved_cursor = None;
    app.update();
    assert_eq!(project_close_snapshot(app.world()).unsaved.len(), 34);
    assert!(project_close_snapshot(app.world()).pending.is_some());
    app.update();
    app.update();
    let snapshot = project_close_snapshot(app.world());
    assert!(snapshot.pending.is_none());
    assert_eq!(snapshot.unsaved.iter().count(), 34);
    let queued = app.world().resource::<ProjectSaveState>().animation.as_ref().unwrap();
    assert_eq!(queued.drafts.entries.first().map(|(path, _)| path), Some(&first));
    assert_eq!(queued.drafts.entries.len(), 34);
    assert_eq!(queued.drafts.files.len(), queued.drafts.entries.len());
    for ((key, _), row) in queued.drafts.entries.iter().zip(&queued.drafts.files) {
        assert_eq!(&row.document.key, key);
    }
    cancel_project_save(app.world_mut());
    let report = app.world().resource::<feathrise_editor_domain_api::project_save::ProjectSaveReport>();
    assert_eq!(report.len(), 34);
    assert!(report.files().all(|file| file.state == feathrise_editor_core::save_report::SaveState::Skipped));
    assert!(app.world().resource::<AnimationEditorState>().sessions[&first].dirty());

    {
        let mut animation = app.world_mut().resource_mut::<AnimationEditorState>();
        let session = animation.sessions.get_mut(&first).unwrap();
        session.saved_cursor = Some(session.cursor); // 撤销回干净后，以相同游标提交另一份文档。
        session.document = std::sync::Arc::new(test_document());
        session.saved_cursor = None;
        animation.playing = true;
    }
    assert!(project_close_snapshot(app.world()).pending.is_some(), "旧关闭盘点不适用于新一笔草稿");
    for frame in 0..3 {
        app.world_mut().resource_mut::<AnimationEditorState>().sessions.get_mut(&first).unwrap().position = frame as f32;
        app.update();
    }
    let after = project_close_snapshot(app.world());
    assert!(after.pending.is_none(), "仅播放推进不应饿死盘点");
    assert!(!after.unsaved.same_animation(&snapshot.unsaved));
}

#[test]
fn project_close_waits_for_the_confirmed_scene_source_transaction() {
    let mut world = World::new();
    world.init_resource::<EditorAuthoringSession>();
    world.resource_mut::<EditorAuthoringSession>().source_glb_busy = true;
    assert!(project_close_snapshot(&world).pending.is_some());
    world.resource_mut::<EditorAuthoringSession>().source_glb_busy = false;
    assert!(project_close_snapshot(&world).pending.is_none());
}

/// 使用原原子写盘事务；只注入正式目录采用失败，不能靠直接填写调度器失败状态证明恢复。
#[derive(Resource)]
struct TextFileAuthor {
    root: PathBuf,
    path: PathBuf,
    dirty: bool,
    adopted: bool,
    requests: usize,
    polls: AtomicUsize,
}

impl TextFileAuthor {
    const DOMAIN: &'static str = "close-test-text";
    const ID: u64 = 7;
    const SAVED_BYTES: &'static [u8] = b"latest saved document\n";

    fn new() -> Self {
        let root = std::env::temp_dir().join(format!(
            "feathrise-project-close-adoption-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos(),
        ));
        // 独占创建，只清理由本夹具创建的单文件目录，绝不复用用户路径或旧测试输出。
        std::fs::create_dir(&root).unwrap();
        let path = root.join("document.txt");
        std::fs::write(&path, b"original document\n").unwrap();
        Self {
            root,
            path,
            dirty: true,
            adopted: false,
            requests: 0,
            polls: AtomicUsize::new(0),
        }
    }
}

impl Drop for TextFileAuthor {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.path);
        let _ = std::fs::remove_dir(&self.root);
    }
}

fn text_file_snapshot(world: &World) -> ProjectAuthorSnapshot {
    let author = world.resource::<TextFileAuthor>();
    ProjectAuthorSnapshot {
        unsaved: if author.dirty {
            vec![ProjectAuthorDocument {
                id: TextFileAuthor::ID,
                label: "普通文本作者文档".into(),
            }]
        } else {
            Vec::new()
        },
        ..default()
    }
}

fn save_text_file(world: &mut World, id: u64) -> Result<(), String> {
    use feathrise_scene_save::authoring_transaction::{
        PreparedWrite, commit_prepared_writes,
    };
    assert_eq!(id, TextFileAuthor::ID);
    let mut author = world.resource_mut::<TextFileAuthor>();
    author.requests += 1;
    commit_prepared_writes(vec![PreparedWrite::new(
        author.path.clone(),
        TextFileAuthor::SAVED_BYTES.to_vec(),
    )])
    .map_err(|failure| failure.message().to_owned())?;
    // 原作者在真实写盘成功后清脏；正式采用由原poll另行确认。
    author.dirty = false;
    Ok(())
}

fn poll_text_file(world: &World, id: u64) -> Result<bool, String> {
    assert_eq!(id, TextFileAuthor::ID);
    let author = world.resource::<TextFileAuthor>();
    author.polls.fetch_add(1, Ordering::Relaxed);
    assert_eq!(
        std::fs::read(&author.path).unwrap(),
        TextFileAuthor::SAVED_BYTES
    );
    if !author.adopted {
        return Err("真实文本已写盘，正式目录尚未采用".into());
    }
    Ok(true)
}

fn text_file_world() -> World {
    let mut world = World::new();
    install_text_author(&mut world, None);
    world
}

fn install_text_author(world: &mut World, files: Option<feathrise_editor_domain_api::project_save::ProjectAuthorFiles>) {
    world.insert_resource(TextFileAuthor::new());
    let mut adapters = ProjectAuthorAdapters::default();
    adapters
        .register(ProjectAuthorAdapter {
            domain: TextFileAuthor::DOMAIN,
            files,
            order: 0,
            collect: text_file_snapshot,
            saved_play_blocker: |_| None,
            request: save_text_file,
            poll: poll_text_file,
            catalog_hash: |_, _| None,
            rebase_own_write: |_, _, _| {},
        })
        .unwrap();
    world.insert_resource(adapters);
    world.insert_resource(SOURCES);
}

#[test]
fn failed_queue_links_only_its_dispatched_author_and_preserves_the_link_on_retry() {
    use feathrise_editor_domain_api::project_save::{
        ProjectAuthorFiles, SaveDocument, SaveFile, SaveFilesObserved, SaveKind, SaveOwner, SaveState,
    };
    use feathrise_editor_project_save::project_save_failed_request;
    use std::sync::Arc;

    #[derive(Resource)]
    struct Receipt(Arc<[SaveFile]>);
    fn planned(world: &World, id: u64) -> Vec<SaveFile> {
        let path = world.resource::<TextFileAuthor>().path.clone();
        vec![SaveFile::planned(SaveDocument {
            kind: SaveKind::Text, key: path.clone(), owner: SaveOwner::Generation(id),
            revision: 1, ticket: 0,
        }, path, "文件文档")]
    }
    // 没有协议、同一作者的另一实例、正确实例三种情形都与同名文本同时上报。
    let id = TextFileAuthor::ID;
    for receipt_id in [None, Some(id + 1), Some(id)] {
        let has_files = receipt_id.is_some();
        let linked = receipt_id == Some(id);
        let mut app = App::new();
        install(&mut app);
        app.add_plugins(ProjectSavePlugin);
        install_text_author(app.world_mut(), has_files.then_some(ProjectAuthorFiles {
            planned, latest: |world| world.get_resource::<Receipt>().map(|r| &r.0),
        }));
        let mut events = app.world().resource::<Messages<SaveFilesObserved>>().get_cursor();
        request_save_all(app.world_mut()).unwrap();
        app.update();
        assert_eq!(app.world().resource::<TextFileAuthor>().requests, 1);
        let mut issued = planned(app.world(), receipt_id.unwrap_or(id));
        issued[0].document.ticket = 1;
        issued[0].state = SaveState::PendingAdoption;
        issued[0].detail = Some("正式目录尚未采用".into());
        // 同帧另一文档即使有相同诊断，也不能替没有文件协议的作者提供关联。
        let mut unrelated = issued[0].clone();
        unrelated.document.owner = SaveOwner::Generation(id);
        unrelated.document.ticket = 99;
        unrelated.state = SaveState::Written;
        let mut documents = crate::ui::asset_preview::documents::DocumentState::default();
        documents.save_files = Some(Arc::from([unrelated]));
        app.insert_resource(documents).insert_resource(Receipt(issued.into()));
        app.update();
        let requests = events.read(app.world().resource::<Messages<SaveFilesObserved>>())
            .map(|event| event.request).collect::<Vec<_>>();
        assert_eq!(requests.len(), 1 + usize::from(has_files));
        let expected = linked.then(|| requests[1]);
        assert!(matches!(project_save_progress(app.world()), ProjectSaveProgress::Failed { .. }));
        assert_eq!(project_save_failed_request(app.world()), expected);
        if has_files && !linked {
            // 原任务没有取得本实例的回执。失败后另一笔同路径手动保存不能追认为原请求。
            let mut manual = planned(app.world(), id);
            manual[0].document.ticket = 2;
            manual[0].state = SaveState::Written;
            app.insert_resource(Receipt(manual.into()));
            app.update();
            assert_eq!(project_save_failed_request(app.world()), None);
        }
        request_save_all(app.world_mut()).unwrap();
        assert_eq!(project_save_failed_request(app.world()), None);
        app.update();
        assert_eq!(project_save_failed_request(app.world()), expected);
        let rows = app.world().resource::<feathrise_editor_project_save::ProjectSaveReport>();
        assert_eq!(rows.len(), usize::from(linked));
        if linked {
            assert_eq!(rows.get(0).unwrap().document.ticket, 1);
            assert_eq!(events.read(app.world().resource::<Messages<SaveFilesObserved>>()).count(), 0);
        }
        app.world_mut().resource_mut::<TextFileAuthor>().adopted = true;
        request_save_all(app.world_mut()).unwrap();
        app.update();
        assert_eq!(project_save_progress(app.world()), ProjectSaveProgress::Succeeded);
        assert_eq!(project_save_failed_request(app.world()), None);
        assert_eq!(app.world().resource::<TextFileAuthor>().requests, 1);
    }
}

fn finish_queue(world: &mut World) {
    let start = std::time::Instant::now();
    while matches!(project_save_progress(world), ProjectSaveProgress::Running { .. }) {
        advance_project_save(world);
        assert!(start.elapsed() < std::time::Duration::from_secs(10), "只读计划未归还");
        std::thread::yield_now();
    }
}

#[test]
fn save_all_freezes_linked_glbs_without_opening_details_before_failure_or_cancel() {
    use feathrise_editor_domain_api::project_save::{ProjectSaveReport, SaveKind, SaveOwner, SaveState};
    for cancel in [false, true] {
        let mut world = text_file_world();
        let root = world.resource::<TextFileAuthor>().root.clone();
        let draft = crate::authoring::save::linked_sources_fixture(&root);
        let scene = draft.scene_id.clone();
        let mut documents = crate::ui::scene_documents::SceneDocuments::default();
        documents.sessions.adopt(&scene);
        let owner = SaveOwner::Session(std::sync::Arc::downgrade(documents.sessions.identity(&scene).unwrap()));
        world.insert_resource(documents);
        world.insert_resource(SceneEditorState {
            open: true, dirty: true, selected_scene_id: Some(scene), ..default()
        });
        world.insert_resource(EditorAuthoringSession {
            draft: Some(draft), revision: 33, ..default()
        });
        world.init_resource::<crate::authoring::save::SceneSaveReport>();
        request_save_all(&mut world).unwrap();
        assert!(world.resource::<ProjectSaveState>().preparing_files);
        if cancel { cancel_project_save(&mut world); }
        finish_queue(&mut world);
        let report = world.resource::<ProjectSaveReport>();
        assert_eq!(world.resource::<TextFileAuthor>().requests, usize::from(!cancel));
        assert!(!world.resource::<SceneEditorState>().save_requested);
        assert!(!report.in_queue());
        for name in ["source.glb", "target.glb"] {
            let rows = report.files().filter(|row| row.path.ends_with(name)).collect::<Vec<_>>();
            assert_eq!(rows.len(), 1, "{name}");
            assert_eq!(rows[0].state, SaveState::Skipped);
            assert_eq!(rows[0].document.kind, SaveKind::Scene);
            assert_eq!(rows[0].document.owner, owner);
            assert_eq!(rows[0].document.revision, 33);
        }
        if !cancel {
            // 首项已写盘但未采用。下一次清单尚在核对即取消，不能让旧回执随临时队列消失。
            assert!(world.resource::<ProjectSaveState>().failed_active.is_some());
            request_save_all(&mut world).unwrap();
            assert!(world.resource::<ProjectSaveState>().preparing_files);
            cancel_project_save(&mut world);
            finish_queue(&mut world);
            assert!(matches!(project_save_progress(&world),
                ProjectSaveProgress::Failed { detail } if detail.contains("尚未采用")));
            assert!(world.resource::<ProjectSaveState>().failed_active.is_some());
            world.remove_resource::<EditorAuthoringSession>();
            world.remove_resource::<SceneEditorState>();
            assert!(project_close_snapshot(&world).unsaved.is_empty());
            for adopted in [false, true] {
                world.resource_mut::<TextFileAuthor>().adopted = adopted;
                request_save_all(&mut world).unwrap();
                finish_queue(&mut world);
                assert_eq!(world.resource::<TextFileAuthor>().requests, 1);
                if adopted {
                    assert_eq!(project_save_progress(&world), ProjectSaveProgress::Succeeded);
                } else {
                    assert!(matches!(project_save_progress(&world),
                        ProjectSaveProgress::Failed { detail } if detail.contains("尚未采用")));
                }
            }
        }
        for name in ["source.glb", "target.glb"] {
            std::fs::remove_file(root.join(name)).unwrap();
        }
    }
}

#[test]
fn cancelling_after_real_write_and_failed_adoption_preserves_failure_until_original_poll_recovers()
{
    let mut world = text_file_world();
    request_save_all(&mut world).unwrap();
    advance_project_save(&mut world);
    assert!(!world.resource::<TextFileAuthor>().dirty);
    assert!(project_close_snapshot(&world).unsaved.is_empty());
    advance_project_save(&mut world);
    let failed = project_save_progress(&world);
    assert!(matches!(
        &failed,
        ProjectSaveProgress::Failed { detail } if detail.contains("正式目录尚未采用")
    ));
    assert!(world.resource::<ProjectSaveState>().failed_active.is_some());

    cancel_project_save(&mut world);
    assert_eq!(project_save_progress(&world), failed);
    assert!(world.resource::<ProjectSaveState>().failed_active.is_some());
    advance_project_save(&mut world);
    assert_eq!(
        world
            .resource::<TextFileAuthor>()
            .polls
            .load(Ordering::Relaxed),
        1
    );

    // 没有脏文档的新队列也必须重验旧poll；取消与重试都不能将采用失败变成空队列成功。
    request_save_all(&mut world).unwrap();
    advance_project_save(&mut world);
    assert_eq!(project_save_progress(&world), failed);
    assert_eq!(world.resource::<TextFileAuthor>().requests, 1);
    assert_eq!(
        world
            .resource::<TextFileAuthor>()
            .polls
            .load(Ordering::Relaxed),
        2
    );
    cancel_project_save(&mut world);
    world.resource_mut::<TextFileAuthor>().adopted = true;
    request_save_all(&mut world).unwrap();
    advance_project_save(&mut world);
    assert_eq!(
        project_save_progress(&world),
        ProjectSaveProgress::Succeeded
    );
    let author = world.resource::<TextFileAuthor>();
    assert_eq!(author.requests, 1, "复验采用不得重复写盘");
    assert_eq!(author.polls.load(Ordering::Relaxed), 3);
    assert_eq!(
        std::fs::read(&author.path).unwrap(),
        TextFileAuthor::SAVED_BYTES
    );
    assert!(world.resource::<ProjectSaveState>().failed_active.is_none());
}

#[test]
fn no_scene_success_sequence_is_a_failure_even_if_task_slot_is_empty() {
    let mut world = World::new();
    world.init_resource::<SceneEditorState>();
    world.init_resource::<EditorAuthoringSession>();
    let wait = world.resource::<EditorAuthoringSession>().save_receipt(None);
    let result = scenes::poll(&world, None, Some(&wait));
    assert!(result.unwrap_err().contains("没有成功回执"));
}

#[test]
fn save_all_rejects_a_reopened_scene_even_when_name_and_dirty_flag_match() {
    use crate::ui::scene_documents::SceneDocuments;
    let mut world = World::new();
    let draft = crate::authoring::test_heightfield_draft(std::sync::Arc::new(vec![0; 121]));
    let id = draft.scene_id.clone();
    world.insert_resource(SceneEditorState { open: true, dirty: true, selected_scene_id: Some(id.clone()), ..default() });
    world.insert_resource(EditorAuthoringSession { draft: Some(draft), ..default() });
    world.init_resource::<SceneDocuments>();
    world.resource_mut::<SceneDocuments>().upsert(id.clone(), "原场景".into(), true);
    let SaveStage::Submitted { scene: Some(wait) } = scenes::begin(&mut world, Some(&id)).unwrap() else {
        panic!("原场景未发起保存");
    };
    assert!(!scenes::poll(&world, Some(&id), Some(&wait)).unwrap());
    let mut tabs = world.resource_mut::<SceneDocuments>();
    tabs.end_session(&id).unwrap();
    tabs.upsert(id.clone(), "原场景".into(), true);
    assert!(scenes::poll(&world, Some(&id), Some(&wait)).unwrap_err().contains("会话已变化"));
}

#[test]
fn cancelling_while_restoring_a_parked_scene_never_starts_its_save_request() {
    let mut world = World::new();
    let map = feathrise_scene_content::SceneId::parse("MAP-cancel-selecting").unwrap();
    let mut draft = crate::authoring::test_heightfield_draft(std::sync::Arc::new(vec![0; 121]));
    draft.scene_id = map.clone();
    draft.manifest.id = map.clone();
    world.insert_resource(SceneEditorState {
        open: true,
        dirty: true,
        selected_scene_id: Some(map.clone()),
        ..default()
    });
    world.insert_resource(EditorAuthoringSession {
        draft: Some(draft),
        revision: 7,
        ..default()
    });
    world.insert_resource(SOURCES);
    world.insert_resource(ProjectSaveState {
        progress: ProjectSaveProgress::Running {
            current: "恢复后台场景".into(),
        },
        active: Some(ActiveSave {
            item: SaveItem {
                target: SaveTarget::Scene(map),
                label: "后台场景".into(),
            },
            stage: SaveStage::SelectingScene,
            catalog_before: None,
            file_request: None,
        }),
        ..default()
    });
    cancel_project_save(&mut world);
    advance_project_save(&mut world);
    assert_eq!(project_save_progress(&world), ProjectSaveProgress::Idle);
    assert!(!world.resource::<SceneEditorState>().save_requested);
    assert!(world.resource::<SceneEditorState>().dirty);
    assert_eq!(world.resource::<EditorAuthoringSession>().revision, 7);
}

#[test]
fn embedded_play_allows_current_scene_without_saving_but_rejects_original_external_dirty_owner() {
    let mut world = World::new();
    let draft = crate::authoring::test_heightfield_draft(std::sync::Arc::new(vec![0; 121]));
    world.insert_resource(SceneEditorState {
        open: true,
        dirty: true,
        ..default()
    });
    world.insert_resource(EditorAuthoringSession {
        draft: Some(draft),
        revision: 7,
        ..default()
    });
    assert!(embedded_play_blocker(&world).is_none());
    world.insert_resource(TextFileAuthor::new());
    let mut adapters = ProjectAuthorAdapters::default();
    adapters
        .register(ProjectAuthorAdapter {
            domain: TextFileAuthor::DOMAIN,
            files: None,
            order: 0,
            collect: text_file_snapshot,
            saved_play_blocker: |_| None,
            request: save_text_file,
            poll: poll_text_file,
            catalog_hash: |_, _| None,
            rebase_own_write: |_, _, _| {},
        })
        .unwrap();
    world.insert_resource(adapters);
    assert!(
        embedded_play_blocker(&world)
            .unwrap()
            .contains("普通文本作者文档")
    );
    assert_eq!(
        world.resource::<TextFileAuthor>().requests,
        0,
        "预览预检不能代替用户保存"
    );
    assert_eq!(world.resource::<EditorAuthoringSession>().revision, 7);
    assert!(world.resource::<SceneEditorState>().dirty);
    world.resource_mut::<TextFileAuthor>().dirty = false;
    assert!(embedded_play_blocker(&world).is_none());
    world.resource_mut::<SceneEditorState>().save_requested = true;
    assert!(embedded_play_blocker(&world).unwrap().contains("事务"));
}

#[test]
fn embedded_play_dirty_surface_form_keeps_draft_and_still_obeys_original_input_gate() {
    use feathrise_editor_surface_model::{SurfacePresetEditorState, types::{SurfaceDraft, SurfaceDraftMode}};
    let mut world = World::new();
    let descriptor = serde_json::from_value(serde_json::json!({
        "id":"unsaved-surface", "label":"未保存样品", "base_color_srgba":[1.,1.,1.,1.],
        "tile_meters":2., "normal_strength":1., "height_blend_strength":0.2,
        "perceptual_roughness":0.7, "metallic":0.
    })).unwrap();
    let mut state = SurfacePresetEditorState::default();
    let id = state.open_draft(SurfaceDraft::new(SurfaceDraftMode::Create, descriptor));
    world.insert_resource(state);
    assert!(project_close_snapshot(&world).unsaved.iter().any(|label| label.contains("未保存样品")));
    assert!(embedded_play_blocker(&world).is_none(), "隔离预设草稿不应强制保存后才可预览");
    let state = world.resource::<SurfacePresetEditorState>();
    assert_eq!(state.tabs[0].id, id);
    assert!(matches!(state.tabs[0].draft.mode, SurfaceDraftMode::Create));
    assert!(state.write_task.is_none());
    let mut numeric = feathrise_editor_ui::ActiveNumericInput::default();
    numeric.entity = Some(Entity::PLACEHOLDER);
    world.insert_resource(numeric);
    assert!(embedded_play_blocker(&world).unwrap().contains("数值"));
}

#[test]
fn placement_copy_only_holds_clean_project_until_confirmed_work_settles() {
    use crate::{
        authoring::blender_mesh::{PlacementCopyPhase as Phase, PlacementCopyState},
        standalone::{exit_blocker, saved_play_blocker},
    };

    // 换源入栈前场景仍干净。取消请求发出后仍需等待写入回执，收到后不能继续拦截。
    for (phase, pending) in [
        (Phase::Idle, false), (Phase::Checking, false), (Phase::Ready, false),
        (Phase::Writing, true), (Phase::Loading, true),
        (Phase::Applied, false), (Phase::Cancelled, false), (Phase::Failed, false),
    ] {
        let mut world = World::new();
        world.insert_resource(SOURCES);
        world.init_resource::<PlacementCopyState>();
        world.resource_mut::<PlacementCopyState>().phase = phase;
        let snapshot = project_close_snapshot(&world);
        assert!(snapshot.unsaved.is_empty() && snapshot.blocked.is_none(), "{phase:?}");
        assert_eq!(snapshot.pending.is_some(), pending, "{phase:?}");
        assert_eq!(exit_blocker(&world).is_some(), pending, "{phase:?}");
        assert_eq!(embedded_play_blocker(&world).is_some(), pending, "{phase:?}");
        assert_eq!(saved_play_blocker(&world).is_some(), pending, "{phase:?}");
        assert_eq!(request_save_all(&mut world).err(), snapshot.pending, "{phase:?}");
    }
}

#[test]
fn pending_delete_only_becomes_a_write_after_author_confirmation() {
    use crate::{
        resources::SceneDeletionTask,
        standalone::{exit_blocker, saved_play_blocker},
        types::{SceneDeletionMode, SceneDeletionPlan, SceneDeletionRequest},
    };

    let mut world = World::new();
    let request = SceneDeletionRequest {
        scene_id: feathrise_scene_content::SceneId("SCENE-1234567890123".into()),
        display_name: "待删除场景".into(),
        folder: "scenes/待删除场景".into(),
    };
    world.insert_resource(SceneDeletionTask { confirmation: Some(request), ..default() });
    // 仅弹框时退出仍应等待作者决定，磁盘试玩无需等待未授权的删除。
    assert!(exit_blocker(&world).is_some());
    assert!(saved_play_blocker(&world).is_none());
    assert!(snapshot::collect(&world).0.pending.is_none());

    let mut deletion = world.resource_mut::<SceneDeletionTask>();
    let request = deletion.confirmation.take().unwrap();
    deletion.pending_start = Some(SceneDeletionPlan {
        request,
        mode: SceneDeletionMode::Recycle,
        safe_active_scene_id: None,
    });
    assert!(exit_blocker(&world).is_some());
    assert!(saved_play_blocker(&world).is_some());
    assert!(snapshot::collect(&world).0.pending.is_some());
}
