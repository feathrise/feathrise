//! 混合选集的整树去重、完整拒绝、受检落盘及取消/迟到回执保护。

use feathrise_editor_ui::UiInteraction;
use super::*;
use bevy::tasks::AsyncComputeTaskPool;
use feathrise_editor_scene_browser::{prepare_batch, start_writes};
use feathrise_editor_scene_model::browser::{
    constants::SCENE_FOLDER_MAX_DEPTH, folders::{decode_folder_document, encode_folder_document, folder_by_id},
    types::{SceneBrowserEntry, SceneFolderDocument},
};
use crate::{scene_browser::build_browser_tree, types::SceneFolderRecord};

fn folder(id: &str, name: &str, parent: Option<&str>) -> SceneFolderRecord {
    SceneFolderRecord {
        id: id.into(),
        display_name: name.into(),
        parent_id: parent.map(str::to_owned),
    }
}

fn map(id: &str) -> SceneBrowserItem {
    SceneBrowserItem::Scene(feathrise_scene_content::SceneId::parse(id).unwrap())
}

fn item(id: &str) -> SceneBrowserItem {
    SceneBrowserItem::Folder(id.into())
}

fn document() -> SceneFolderDocument {
    SceneFolderDocument {
        folders: vec![
            folder("FOLDER-A", "父目录", None),
            folder("FOLDER-AA", "子目录", Some("FOLDER-A")),
            folder("FOLDER-B", "目标", None),
            folder("FOLDER-C", "另一个目录", None),
        ],
        scene_folders: [
            ("MAP-1".into(), "FOLDER-AA".into()),
            ("MAP-2".into(), "FOLDER-B".into()),
        ]
        .into(),
        ..default()
    }
}

fn entries(document: &SceneFolderDocument) -> Vec<SceneBrowserEntry> {
    let scenes = (1..=3)
        .map(|id| {
            let id = format!("MAP-{id}");
            SceneBrowserEntry {
                item: map(&id),
                display_name: id.clone(),
                depth: 0,
                published: false,
                parent_folder_id: document.scene_folders.get(&id).cloned(),
            }
        })
        .collect();
    build_browser_tree(document.folders.clone(), scenes)
}

#[test]
fn mixed_move_deduplicates_selected_descendants_and_keeps_subtree_links() {
    let original = document();
    let selected = BTreeSet::from([
        item("FOLDER-A"),
        item("FOLDER-AA"),
        map("MAP-1"),
        item("FOLDER-C"),
        map("MAP-3"),
    ]);
    let snapshot = prepare_batch(
        original.clone(),
        &entries(&original),
        &selected,
        &SceneBrowserDropTarget::Folder("FOLDER-B".into()),
    )
    .unwrap()
    .unwrap();
    let next = snapshot.document;
    assert_eq!(
        folder_by_id(&next, "FOLDER-A")
            .unwrap()
            .parent_id
            .as_deref(),
        Some("FOLDER-B")
    );
    assert_eq!(
        folder_by_id(&next, "FOLDER-C")
            .unwrap()
            .parent_id
            .as_deref(),
        Some("FOLDER-B")
    );
    assert_eq!(
        folder_by_id(&next, "FOLDER-AA")
            .unwrap()
            .parent_id
            .as_deref(),
        Some("FOLDER-A")
    );
    assert_eq!(next.scene_folders["MAP-1"], "FOLDER-AA");
    assert_eq!(next.scene_folders["MAP-2"], "FOLDER-B");
    assert_eq!(next.scene_folders["MAP-3"], "FOLDER-B");
    let back = prepare_batch(
        next.clone(),
        &entries(&next),
        &selected,
        &SceneBrowserDropTarget::Root,
    )
    .unwrap()
    .unwrap();
    assert_eq!(back.document, original);
}

#[test]
fn noop_mixed_sources_write_nothing_and_missing_members_reject_the_whole_batch() {
    let original = document();
    let selected = BTreeSet::from([
        item("FOLDER-A"),
        item("FOLDER-AA"),
        map("MAP-1"),
        item("FOLDER-C"),
        map("MAP-3"),
    ]);
    assert!(
        prepare_batch(
            original.clone(),
            &entries(&original),
            &selected,
            &SceneBrowserDropTarget::Root
        )
        .unwrap()
        .is_none()
    );
    for missing in [map("MAP-removed"), item("removed"), SceneBrowserItem::Root] {
        let group = BTreeSet::from([map("MAP-3"), missing]);
        assert!(
            prepare_batch(
                original.clone(),
                &entries(&original),
                &group,
                &SceneBrowserDropTarget::Folder("FOLDER-B".into())
            )
            .is_err()
        );
    }
}

#[test]
fn one_invalid_member_rejects_cycles_missing_targets_and_two_sources_with_same_name() {
    let mut original = document();
    for destination in ["FOLDER-A", "FOLDER-AA", "removed"] {
        assert!(
            prepare_batch(
                original.clone(),
                &entries(&original),
                &BTreeSet::from([item("FOLDER-A"), map("MAP-3")]),
                &SceneBrowserDropTarget::Folder(destination.into())
            )
            .is_err()
        );
    }
    original
        .folders
        .extend([folder("FOLDER-CA", "子目录", Some("FOLDER-C"))]);
    let selected = BTreeSet::from([item("FOLDER-AA"), item("FOLDER-CA"), map("MAP-3")]);
    assert!(
        prepare_batch(
            original.clone(),
            &entries(&original),
            &selected,
            &SceneBrowserDropTarget::Folder("FOLDER-B".into())
        )
        .unwrap_err()
        .contains("同")
    );
    // 即使批中场景本可移动，失败输入保持原值，不能出现半批结果。
    assert!(!original.scene_folders.contains_key("MAP-3"));
    assert_eq!(
        folder_by_id(&original, "FOLDER-AA")
            .unwrap()
            .parent_id
            .as_deref(),
        Some("FOLDER-A")
    );
}

#[test]
fn deep_subtrees_are_validated_once_after_all_parent_links_change() {
    let mut original = document();
    let mut parent = "FOLDER-B".to_owned();
    for depth in 2..=SCENE_FOLDER_MAX_DEPTH {
        let id = format!("FOLDER-D{depth}");
        original
            .folders
            .push(folder(&id, &format!("层{depth}"), Some(&parent)));
        parent = id;
    }
    assert!(
        prepare_batch(
            original.clone(),
            &entries(&original),
            &BTreeSet::from([item("FOLDER-A"), map("MAP-3")]),
            &SceneBrowserDropTarget::Folder(parent)
        )
        .is_err()
    );
}

#[test]
fn batch_snapshot_round_trips_through_the_original_checked_atomic_writer() {
    let root = std::env::temp_dir().join(format!(
        "map-browser-batch-{}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    let path = feathrise_editor_scene_model::browser::transaction::folder_file_path(&root);
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    let original = document();
    let bytes = encode_folder_document(&original).unwrap();
    std::fs::write(&path, &bytes).unwrap();
    let selected = BTreeSet::from([item("FOLDER-A"), map("MAP-3")]);
    let snapshot = prepare_batch(
        original.clone(),
        &entries(&original),
        &selected,
        &SceneBrowserDropTarget::Folder("FOLDER-B".into()),
    )
    .unwrap()
    .unwrap();
    let saved = write_snapshot_if_unchanged(&root, Some(bytes.clone()), snapshot.clone()).unwrap();
    assert_eq!(
        decode_folder_document(&std::fs::read(&path).unwrap()).unwrap(),
        saved.document
    );
    std::fs::write(&path, b"external-change").unwrap();
    assert!(matches!(
        write_snapshot_if_unchanged(&root, Some(bytes), snapshot),
        Err(SceneFolderWriteFailure::ConcurrentChange(_))
    ));
    assert_eq!(std::fs::read(&path).unwrap(), b"external-change");
    assert!(root.starts_with(std::env::temp_dir()));
    std::fs::remove_dir_all(root).unwrap();
}

fn poll_app() -> App {
    let mut app = App::new();
    app.add_plugins((MinimalPlugins, bevy::asset::AssetPlugin::default()))
        .insert_resource(SceneBrowserState {
            document: document(),
            document_revision: 7,
            initial_load_resolved: true,
            write_blocked: None,
            ..default()
        })
        .insert_resource(SceneEditorState {
            open: true,
            ..default()
        })
        .init_resource::<SceneFolderPersistence>()
        .add_systems(Update, (start_writes, poll_scene_folder_batch).chain());
    app.world_mut().spawn((Window::default(), PrimaryWindow));
    app
}

fn settle(app: &mut App) {
    for _ in 0..1000 {
        app.update();
        if !app.world().resource::<SceneFolderPersistence>().busy() {
            return;
        }
        std::thread::sleep(std::time::Duration::from_millis(1));
    }
    panic!("批量后台任务应能非阻塞完成");
}

#[test]
fn cancelled_preparation_never_enters_io_and_failed_io_keeps_the_entire_old_session() {
    for changed_revision in [false, true] {
        let mut app = poll_app();
        let original = app.world().resource::<SceneBrowserState>().document.clone();
        let snapshot = prepare_batch(
            original.clone(),
            &entries(&original),
            &BTreeSet::from([item("FOLDER-A"), map("MAP-3")]),
            &SceneBrowserDropTarget::Folder("FOLDER-B".into()),
        )
        .unwrap()
        .unwrap();
        let phase = if changed_revision {
            app.world_mut()
                .resource_mut::<SceneBrowserState>()
                .document_revision += 1;
            SceneFolderBatchPhase::Preparing(
                AsyncComputeTaskPool::get().spawn(async move { Ok(Some(snapshot)) }),
            )
        } else {
            SceneFolderBatchPhase::Saving(
                IoTaskPool::get()
                    .spawn(async { Err(SceneFolderWriteFailure::Io("模拟设备错误".into())) }),
            )
        };
        app.world_mut()
            .resource_mut::<SceneBrowserState>()
            .select_only(Some(map("MAP-3")));
        app.world_mut()
            .resource_mut::<SceneBrowserState>()
            .toggle_selection(item("FOLDER-A"));
        app.world_mut().resource_mut::<SceneFolderPersistence>().batch = Some(SceneFolderBatchMove {
            asset_root: workspace_asset_root(),
            ticket: 0,
            source: SceneBrowserIndexSignature {
                folder_revision: 7,
                catalog_revision: 0,
            },
            target: SceneBrowserDropTarget::Folder("FOLDER-B".into()),
            expected_bytes: None,
            cancelled: false,
            phase,
        });
        settle(&mut app);
        let browser = app.world().resource::<SceneBrowserState>();
        assert_eq!(browser.document, original);
        assert_eq!(browser.selection_count(), 2);
        assert!(browser.source_bytes.is_none());
        assert!(!app.world().resource::<SceneEditorState>().dirty);
    }
}

#[test]
fn successful_batch_receipt_publishes_once_preserves_selection_and_rejects_late_receipts() {
    for late in [false, true] {
        let mut app = poll_app();
        let original = document();
        let snapshot = prepare_batch(
            original.clone(),
            &entries(&original),
            &BTreeSet::from([item("FOLDER-A"), map("MAP-3")]),
            &SceneBrowserDropTarget::Folder("FOLDER-B".into()),
        )
        .unwrap()
        .unwrap();
        let expected = snapshot.document.clone();
        {
            let mut browser = app.world_mut().resource_mut::<SceneBrowserState>();
            browser.select_only(Some(map("MAP-3")));
            browser.toggle_selection(item("FOLDER-A"));
            if late {
                browser.document_revision += 1;
            }
        }
        app.world_mut().resource_mut::<SceneEditorState>().dirty = true;
        app.world_mut()
            .resource_mut::<SceneEditorState>()
            .selected_scene_id = Some(feathrise_scene_content::SceneId::parse("MAP-current").unwrap());
        app.world_mut().resource_mut::<SceneFolderPersistence>().batch = Some(SceneFolderBatchMove {
            asset_root: workspace_asset_root(),
            ticket: 0,
            source: SceneBrowserIndexSignature {
                folder_revision: 7,
                catalog_revision: 0,
            },
            target: SceneBrowserDropTarget::Folder("FOLDER-B".into()),
            expected_bytes: None,
            cancelled: false,
            phase: SceneFolderBatchPhase::Saving(
                IoTaskPool::get().spawn(async move { Ok(snapshot) }),
            ),
        });
        settle(&mut app);
        let browser = app.world().resource::<SceneBrowserState>();
        assert_eq!(browser.selection_count(), 2);
        assert_eq!(browser.document_revision, 8);
        if late {
            assert_eq!(browser.document, original);
            assert!(browser.write_blocked.is_some());
        } else {
            assert_eq!(browser.document, expected);
            assert!(browser.expanded_folder_ids.contains("FOLDER-B"));
            assert_eq!(
                decode_folder_document(browser.source_bytes.as_deref().unwrap()).unwrap(),
                expected
            );
        }
        assert!(app.world().resource::<SceneEditorState>().dirty);
        assert_eq!(
            app.world()
                .resource::<SceneEditorState>()
                .selected_scene_id
                .as_ref()
                .unwrap()
                .as_str(),
            "MAP-current"
        );
    }
}

#[test]
fn hidden_closed_unfocused_and_modal_preparation_is_cancelled_without_writing() {
    for reason in 0..5 {
        let mut app = poll_app();
        match reason {
            0 => app.world_mut().resource_mut::<SceneEditorState>().open = false,
            1 => {
                app.world_mut()
                    .resource_mut::<SceneEditorState>()
                    .new_scene_dialog_open = true
            }
            2 => {
                let world = app.world_mut();
                world
                    .query_filtered::<&mut Window, With<PrimaryWindow>>()
                    .single_mut(world)
                    .unwrap()
                    .focused = false;
            }
            3 => {
                let mut sidebar = crate::ui::sidebars::SceneEditorSidebarState::default();
                sidebar.navigator = crate::ui::sidebars::EditorNavigatorTab::SceneTree;
                app.insert_resource(sidebar);
            }
            _ => {
                app.insert_resource(crate::resources::SceneEditorSettingsState {
                    open: true,
                    ..default()
                });
            }
        }
        app.world_mut().resource_mut::<SceneFolderPersistence>().batch = Some(SceneFolderBatchMove {
            asset_root: workspace_asset_root(),
            ticket: 0,
            source: SceneBrowserIndexSignature {
                folder_revision: 7,
                catalog_revision: 0,
            },
            target: SceneBrowserDropTarget::Root,
            expected_bytes: None,
            cancelled: false,
            phase: SceneFolderBatchPhase::Preparing(
                AsyncComputeTaskPool::get().spawn(async { Ok(None) }),
            ),
        });
        settle(&mut app);
        assert!(
            app.world()
                .resource::<SceneEditorState>()
                .status
                .contains("取消批量整理")
        );
        assert_eq!(
            app.world().resource::<SceneBrowserState>().document,
            document()
        );
    }
}

#[test]
fn mixed_drop_survives_the_real_shared_mouse_release_guard_and_saves_the_whole_batch() {
    use crate::{
        components::{SceneEditorSceneRootRow, SceneEditorSceneRow},
        resources::{
            SceneBrowserDragState, SceneCreationTask, SceneDeletionTask, SceneEditorNumericScrubMouseGuard,
        },
        types::SceneBrowserDragPress,
        ui::numeric_scrub_mouse_guard::update_scene_editor_numeric_scrub_mouse_guard,
    };
    use feathrise_editor_ui::ActiveNumericInputScrub;

    for root_target in [false, true] {
        let root = std::env::temp_dir().join(format!(
            "map-browser-release-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        let path = feathrise_editor_scene_model::browser::transaction::folder_file_path(&root);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        let original = document();
        let baseline = encode_folder_document(&original).unwrap();
        std::fs::write(&path, &baseline).unwrap();
        let mut app = poll_app();
        app.init_resource::<ButtonInput<MouseButton>>()
            .init_resource::<ActiveNumericInputScrub>()
            .init_resource::<SceneEditorNumericScrubMouseGuard>()
            .init_resource::<SceneCreationTask>()
            .init_resource::<SceneDeletionTask>()
            .insert_resource(SceneBrowserIndexState {
                applied_signature: Some(SceneBrowserIndexSignature {
                    folder_revision: 7,
                    catalog_revision: 0,
                }),
                full_entries: Arc::new(entries(&original)),
                ..default()
            });
        let selection = {
            let mut browser = app.world_mut().resource_mut::<SceneBrowserState>();
            browser.source_bytes = Some(baseline.clone());
            browser.select_only(Some(item("FOLDER-AA")));
            browser.toggle_selection(map("MAP-1"));
            browser.toggle_selection(map("MAP-2"));
            browser.selection.clone()
        };
        app.insert_resource(SceneBrowserDragState {
            active: true,
            blocked: true,
            selection: Some(selection),
            press: Some(SceneBrowserDragPress {
                item: item("FOLDER-AA"),
                document_revision: 7,
                display_name: "所选目录".into(),
                start_physical: Vec2::ZERO,
            }),
            ..default()
        });
        if root_target {
            app.world_mut()
                .spawn((SceneEditorSceneRootRow, UiInteraction::Hovered));
        } else {
            app.world_mut().spawn((
                SceneEditorSceneRow {
                    slot: 0,
                    item: Some(item("FOLDER-B")),
                },
                UiInteraction::Hovered,
            ));
        }
        // 使用正式拖拽→共享仲裁→后台事务顺序；只将作者根替换为本例独立临时目录。
        let isolated_root = root.clone();
        app.add_systems(
            Update,
            (
                crate::scene_browser::update_scene_browser_drag,
                move |mut persistence: ResMut<SceneFolderPersistence>| {
                    if let Some(batch) = persistence.batch.as_mut() {
                        batch.asset_root = isolated_root.clone();
                    }
                },
                update_scene_editor_numeric_scrub_mouse_guard,
            )
                .chain()
                .before(start_writes),
        );
        app.world_mut()
            .resource_mut::<ButtonInput<MouseButton>>()
            .press(MouseButton::Left);
        app.update();
        assert!(
            app.world()
                .resource::<SceneEditorNumericScrubMouseGuard>()
                .blocked()
        );
        if root_target {
            app.world_mut()
                .resource_mut::<ButtonInput<MouseButton>>()
                .press(MouseButton::Right);
        }
        app.world_mut()
            .resource_mut::<ButtonInput<MouseButton>>()
            .release(MouseButton::Left);
        app.update();
        assert!(app.world().resource::<SceneBrowserDragState>().blocked);
        assert!(
            app.world()
                .resource::<SceneEditorNumericScrubMouseGuard>()
                .blocked()
        );
        let batch = app
            .world()
            .resource::<SceneFolderPersistence>()
            .batch
            .as_ref()
            .expect("自己的release保护不能取消刚释放的批量移动");
        assert!(
            !batch.cancelled,
            "共享门包含拖拽自身的鼠标所有权，不能当成外部冲突"
        );
        assert_eq!(std::fs::read(&path).unwrap(), baseline);
        if root_target {
            app.world_mut()
                .resource_mut::<ButtonInput<MouseButton>>()
                .clear();
            app.update(); // 和弦中的右键仍按住时继续等待，不能提前提交。
            assert!(app.world().resource::<SceneFolderPersistence>().busy());
            assert_eq!(std::fs::read(&path).unwrap(), baseline);
            app.world_mut()
                .resource_mut::<ButtonInput<MouseButton>>()
                .release(MouseButton::Right);
            app.update();
            assert!(
                app.world()
                    .resource::<SceneEditorNumericScrubMouseGuard>()
                    .blocked()
            );
        }
        app.world_mut()
            .resource_mut::<ButtonInput<MouseButton>>()
            .clear();
        settle(&mut app);
        let browser = app.world().resource::<SceneBrowserState>();
        assert_eq!(
            folder_by_id(&browser.document, "FOLDER-AA")
                .unwrap()
                .parent_id
                .as_deref(),
            if root_target { None } else { Some("FOLDER-B") }
        );
        assert_eq!(browser.document.scene_folders["MAP-1"], "FOLDER-AA"); // 被选后代不会被拆出子树。
        assert_eq!(
            browser
                .document
                .scene_folders
                .get("MAP-2")
                .map(String::as_str),
            if root_target { None } else { Some("FOLDER-B") }
        );
        assert_eq!(browser.selection_count(), 3);
        assert_eq!(
            decode_folder_document(&std::fs::read(&path).unwrap()).unwrap(),
            browser.document
        );
        assert!(!app.world().resource::<SceneEditorState>().dirty);
        drop(app);
        assert!(root.starts_with(std::env::temp_dir()));
        std::fs::remove_dir_all(root).unwrap();
    }
}

#[test]
fn an_external_numeric_scrub_still_cancels_preparation_during_own_release() {
    let mut app = poll_app();
    app.init_resource::<feathrise_editor_ui::ActiveNumericInputScrub>()
        .init_resource::<crate::resources::SceneEditorNumericScrubMouseGuard>()
        .insert_resource(crate::resources::SceneBrowserDragState {
            blocked: true,
            ..default()
        });
    let field = app.world_mut().spawn_empty().id();
    app.world_mut()
        .resource_mut::<feathrise_editor_ui::ActiveNumericInputScrub>()
        .entity = Some(field);
    app.world_mut()
        .resource_mut::<crate::resources::SceneEditorNumericScrubMouseGuard>()
        .advance(true, false, false);
    app.world_mut().resource_mut::<SceneFolderPersistence>().batch = Some(SceneFolderBatchMove {
        ticket: 0,
        source: SceneBrowserIndexSignature {
            folder_revision: 7,
            catalog_revision: 0,
        },
        target: SceneBrowserDropTarget::Root,
        expected_bytes: None,
        asset_root: workspace_asset_root(),
        cancelled: false,
        phase: SceneFolderBatchPhase::Preparing(
            AsyncComputeTaskPool::get().spawn(async { Ok(None) }),
        ),
    });
    settle(&mut app);
    assert!(
        app.world()
            .resource::<SceneEditorState>()
            .status
            .contains("取消批量整理")
    );
    assert_eq!(
        app.world().resource::<SceneBrowserState>().document,
        document()
    );
}

#[test]
fn queued_folder_write_publishes_exact_bytes_and_rolls_back_a_changed_baseline() {
    use super::super::persistence::{begin_scene_folder_save, poll_scene_folder_save};
    use feathrise_editor_scene_model::browser::{resources::SceneFolderWriteTask, transaction::folder_file_path};
    let root = std::env::temp_dir().join(format!(
        "map-browser-single-{}-{}", std::process::id(),
        std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos(),
    ));
    std::fs::create_dir(&root).unwrap();
    let path = folder_file_path(&root);
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    let mut app = poll_app();
    app.add_systems(Update, poll_scene_folder_save.after(start_writes));

    for external in [false, true] {
        let mut browser = app.world_mut().remove_resource::<SceneBrowserState>().unwrap();
        let mut editor = app.world_mut().remove_resource::<SceneEditorState>().unwrap();
        let before = browser.document.clone();
        let mut next = before.clone();
        next.folders[0].display_name = if external { "外部改写" } else { "初次写入" }.into();
        let expected = encode_folder_document(&next).unwrap();
        let mut writes = app.world_mut().resource_mut::<SceneFolderPersistence>();
        begin_scene_folder_save(&mut browser, &mut writes, &mut editor, next.clone(), Some(item("FOLDER-A")), None).unwrap();
        assert!(writes.busy(), "提交当帧即占用写入槽");
        // 仅重定向冻结根。磁盘比对、写入、轮询和失败回滚全部走正式系统。
        let Some(SceneFolderWriteTask::Queued { root: target, .. }) = writes.task.as_mut() else { panic!("应等待派发") };
        target.clone_from(&root);
        if external { std::fs::write(&path, b"changed").unwrap(); }
        app.insert_resource(browser).insert_resource(editor);
        settle(&mut app);
        let adopted = app.world().resource::<SceneBrowserState>();
        if external {
            assert_eq!(std::fs::read(&path).unwrap(), b"changed");
            assert_eq!(adopted.document, before);
            assert!(adopted.write_blocked.is_some());
        } else {
            assert_eq!(std::fs::read(&path).unwrap(), expected);
            assert_eq!(adopted.source_bytes.as_ref(), Some(&expected));
            assert_eq!(adopted.document, next);
        }
    }
    assert!(root.starts_with(std::env::temp_dir()));
    std::fs::remove_dir_all(root).unwrap();
}
