//! 用正式文档槽和动画 drive 验证预检、确认、取消、单笔历史与磁盘身份复核。

use super::node;
use bevy::prelude::*;
use feathrise_editor_animation_model::{
    data::{AnimationDocument, ContentItem, ContentKind, tests::{TemporaryDirectory, write_directory_clip_fixture}},
    host::{AnimationHost, AnimationProjectIdentity, SceneEditorNumericScrubMouseGuard},
    media::{AssetPreviewContent, AssetPreviewPhase, AssetPreviewState, AssetPreviewWorkspace, ExpandedAssetPreview},
    request::GlbTreeSelection,
    resources::{AnimationEditorState, Edit, LocalDocumentOutcome, PendingAction, Session, StructureOrigin,
        TransferFile, TransferWork},
};
use feathrise_editor_core::{EditorTextInputGuard, PresetWorkspaceTab};
use std::{fs, sync::{Arc, atomic::Ordering}, time::{Duration, Instant}};

fn idle(app: &mut App) {
    let deadline = Instant::now() + Duration::from_secs(5);
    while app.world().resource::<AnimationEditorState>().busy() {
        app.update();
        assert!(Instant::now() < deadline, "文档任务超时");
        std::thread::yield_now();
    }
}

fn fixture() -> (TemporaryDirectory, App, Arc<TransferWork>) {
    let dir = TemporaryDirectory::new();
    let root = dir.0.canonicalize().unwrap();
    let filename = "原件.glb";
    let path = root.join(filename);
    write_directory_clip_fixture(&path, "待机");
    let project = AnimationProjectIdentity { asset_root: root.clone(), context: Some(3) };
    let mut state = AnimationEditorState::default();
    state.active = Some(path.clone());
    let session = Session::new(AnimationDocument::load(&path).unwrap());
    let mut target = TransferFile::capture(7, &path, &session);
    target.check_source = Some(crate::authoring::source_glbs::source_path);
    state.sessions.insert(path.clone(), session);
    let mut selection = GlbTreeSelection::default();
    selection.select(path.clone(), Some(node(0)), false, false, false);
    selection.select(path, Some(ContentItem { kind: ContentKind::Animation, id: 1 }), true, false, false);
    let mut app = App::new();
    app.add_plugins(MinimalPlugins)
        .init_resource::<SceneEditorNumericScrubMouseGuard>()
        .insert_resource(AnimationHost { project_identity: Some(project.clone()), asset_root: root,
            open: true, tab: PresetWorkspaceTab::AssetPreview, selected_asset: Some(filename.into()), ..default() })
        .insert_resource(AssetPreviewState { selected_path: Some(filename.into()), selected_tab: Some(7),
            content: AssetPreviewContent::Model { handle: default(), root: Entity::PLACEHOLDER,
                phase: AssetPreviewPhase::Ready }, ..default() })
        .insert_resource(AssetPreviewWorkspace { central_active: true, expanded: Some(ExpandedAssetPreview {
            id: 7, path: filename.into(), return_tab: PresetWorkspaceTab::Scene, view: default(),
            image: default(), framed: false, target: default(), audio_position: 0.0,
        }), ..default() })
        .insert_resource(selection)
        .insert_resource(state);
    feathrise_editor_animation::test_support::install_document_drive(&mut app);
    let work = Arc::new(TransferWork { project, target, model: (Some(Entity::PLACEHOLDER), None),
        live_source: None, cancel: default() });
    (dir, app, work)
}

#[test]
fn late_replies_reject_cancelled_stale_selection_and_equal_length_disk_changes() {
    for fault in ["conflict", "cancel", "selection", "disk", "success"] {
        let (_dir, mut app, work) = fixture();
        let path = &work.target.path;
        let revision = app.world().resource::<GlbTreeSelection>().revision;
        let mut state = app.world_mut().resource_mut::<AnimationEditorState>();
        state.queue_rename_preview(work.clone(), revision, move |doc, cancel| {
            let items = [node(0), ContentItem { kind: ContentKind::Animation, id: 1 }];
            doc.preview_content_renames(&items, |item, old| {
                if fault == "conflict" && item == items[1] { "挥剑".into() } else { format!("新{old}") }
            }, cancel)
        }).unwrap();
        assert!(state.queue_rename_preview(work.clone(), revision, |_, _| Ok(vec![])).is_err());
        idle(&mut app);
        let mut state = app.world_mut().resource_mut::<AnimationEditorState>();
        assert!(!state.current().unwrap().transfer_dirty());
        if fault == "conflict" {
            assert!(matches!(state.take_local_receipt(&work),
                Some(LocalDocumentOutcome::RenamePreview { changed: true, first_conflict: Some(1), .. })));
            assert!(state.current().unwrap().history.is_empty());
            continue;
        }
        let Some(LocalDocumentOutcome::RenamePreview { rows, changed: true, first_conflict: None }) =
            state.take_local_receipt(&work) else { panic!("未收到完整的预检行：{}", state.status); };
        assert_eq!(rows.len(), 2);
        assert!(state.current().unwrap().history.is_empty());
        if fault == "disk" {
            // 合法外部副本保留文件长度和时间戳，必须按完整字节识别，不得认领已过期的预览。
            let meta = fs::metadata(path).unwrap();
            write_directory_clip_fixture(path, "行走");
            fs::OpenOptions::new().write(true).open(path).unwrap().set_modified(meta.modified().unwrap()).unwrap();
            assert_eq!(fs::metadata(path).unwrap().len(), meta.len());
            assert_eq!(fs::metadata(path).unwrap().modified().unwrap(), meta.modified().unwrap());
        }
        let before = fs::read(path).unwrap();
        let cancel = work.cancel.clone();
        state.queue_local_document_edit(work.clone(), StructureOrigin::BatchRename, revision,
            move |doc| Ok(Some(Arc::new(doc.rename_content(&rows, &cancel)?)))).unwrap();
        // 计算再快也不能早于下一次 drive 采用。此处撤销原授权后仍要占用同一个工作槽。
        if fault == "cancel" { work.cancel.store(true, Ordering::Release); }
        if fault == "selection" {
            app.world_mut().resource_mut::<GlbTreeSelection>().select(path.clone(), Some(node(1)), false, false, false);
        }
        assert!(app.world().resource::<AnimationEditorState>().busy());
        if fault == "success" {
            // 输入法候选仍占用 Escape，首帧不能因这个按键丢弃后台回执。
            let mut keys = ButtonInput::<KeyCode>::default();
            keys.press(KeyCode::Escape);
            app.insert_resource(EditorTextInputGuard { block_shortcuts: true }).insert_resource(keys);
            app.update();
            assert!(!work.cancel.load(Ordering::Acquire));
            app.world_mut().resource_mut::<ButtonInput<KeyCode>>().reset_all();
            app.world_mut().resource_mut::<EditorTextInputGuard>().block_shortcuts = false;
        }
        idle(&mut app);
        let mut state = app.world_mut().resource_mut::<AnimationEditorState>();
        let outcome = state.take_local_receipt(&work).unwrap();
        let session = state.current().unwrap();
        assert_eq!(fs::read(path).unwrap(), before);
        assert_eq!(session.transfer_dirty(), fault == "success");
        if fault != "success" {
            assert!(session.history.is_empty() && !session.dirty());
            assert_eq!(session.document.clips[1].name, "待机");
            assert_eq!(session.document.nodes[0].name, "骨架");
            match fault {
                "disk" => assert!(matches!(outcome, LocalDocumentOutcome::Rejected(_))),
                _ => assert!(matches!(outcome, LocalDocumentOutcome::Cancelled)),
            }
            continue;
        }
        assert!(matches!(outcome, LocalDocumentOutcome::Applied));
        assert!(matches!(session.history.as_slice(), [Edit::Structure { origin: StructureOrigin::BatchRename, .. }]));
        assert_eq!((session.cursor, session.document.clips[1].name.as_str(), session.document.nodes[0].name.as_str()),
            (1, "新待机", "新骨架"));
        for (action, cursor, clip, joint) in [(PendingAction::Undo, 0, "待机", "骨架"),
            (PendingAction::Redo, 1, "新待机", "新骨架"), (PendingAction::Save, 1, "新待机", "新骨架")] {
            let needs_verification = matches!(action, PendingAction::Redo);
            app.world_mut().resource_mut::<AnimationEditorState>().pending = Some(action);
            idle(&mut app);
            let session = app.world().resource::<AnimationEditorState>().current().unwrap();
            assert_eq!(session.history.len(), 1);
            assert_eq!(session.transfer_dirty(), needs_verification);
            assert_eq!((session.cursor, session.document.clips[1].name.as_str(), session.document.nodes[0].name.as_str()),
                (cursor, clip, joint));
        }
        let state = app.world().resource::<AnimationEditorState>();
        assert!(matches!(&state.project_save_receipt, Some((saved, Ok(()))) if saved == path));
        let disk = AnimationDocument::load(path).unwrap();
        assert_eq!(disk.clips[1].name, "新待机");
        assert_eq!(disk.nodes[0].name, "新骨架");
    }
}
