//! 正式后台保存与工程代次交接，使用各测试自建的独立 GLB。

use super::{data::AnimationDocument, drive, editor_tests::app_context, resources::*};
use bevy::{prelude::*, tasks::IoTaskPool};
use feathrise_editor_core::save_report::SaveState;
use feathrise_editor_animation_model::{
    data::tests::{TemporaryDirectory, write_directory_clip_fixture},
    host::{AnimationHost, AnimationProjectIdentity},
    media::AssetPreviewState,
};
use std::{sync::Arc, time::{Duration, Instant}};

fn settle(app: &mut App) {
    let deadline = Instant::now() + Duration::from_secs(5);
    loop {
        app.update();
        if !app.world().resource::<AnimationEditorState>().busy() { return; }
        assert!(Instant::now() < deadline, "后台 GLB 保存未完成");
        std::thread::yield_now();
    }
}

fn real_save_fixture() -> (TemporaryDirectory, App, std::path::PathBuf, AnimationProjectIdentity) {
    let folder = TemporaryDirectory::new();
    let root = folder.0.canonicalize().unwrap();
    let path = root.join("model.glb");
    write_directory_clip_fixture(&path, "原动作");
    let document = AnimationDocument::load(&path).unwrap();
    let project = AnimationProjectIdentity { asset_root: root.clone(), context: Some(12) };
    let (mut app, _, _) = app_context();
    app.add_systems(Update, drive::drive);
    {
        let mut host = app.world_mut().resource_mut::<AnimationHost>();
        host.asset_root = root;
        host.project_identity = Some(project.clone());
        host.selected_asset = Some("model.glb".into());
    }
    app.world_mut().resource_mut::<AssetPreviewState>().selected_path = Some("model.glb".into());
    {
        let mut state = app.world_mut().resource_mut::<AnimationEditorState>();
        state.active = Some(path.clone());
        state.sessions.insert(path.clone(), Session::new(document));
    }
    (folder, app, path, project)
}

#[test]
fn consecutive_glb_saves_publish_distinct_sequences() {
    let (_folder, mut app, path, project) = real_save_fixture();
    for (index, name) in ["第一次", "第二次"].into_iter().enumerate() {
        let before = {
            let mut state = app.world_mut().resource_mut::<AnimationEditorState>();
            Arc::make_mut(&mut state.sessions.get_mut(&path).unwrap().document).clips[0].name = name.into();
            let before = state.sessions[&path].document.clone();
            drive::launch_save(&mut state, &path, Some(&project)).unwrap();
            before
        };
        let running = app.world().resource::<AnimationEditorState>().save_files.clone().unwrap();
        assert_eq!(running[0].state, SaveState::Running);
        assert_eq!(running[0].path, path);
        assert_eq!(running[0].document.key, path);
        assert_ne!(running[0].document.ticket, 0);
        settle(&mut app);
        let mut state = app.world_mut().resource_mut::<AnimationEditorState>();
        let files = state.save_files.as_ref().unwrap();
        assert!(!Arc::ptr_eq(&running, files));
        assert_eq!(files[0].document, running[0].document);
        assert_eq!(files[0].state, SaveState::Written);
        let published = state.glb_publication.take().expect("每次真实写入都应发布");
        assert_eq!(published.sequence, index as u64 + 1);
        assert_eq!(published.origin, project.origin(&path).unwrap());
        assert!(state.project_save_receipt.as_ref().unwrap().1.is_ok());
        let (old, new) = state.saved_document_transition.as_ref().expect("真实保存应公开精确文档交接");
        assert!(std::ptr::eq(old.as_ptr(), Arc::as_ptr(&before)));
        assert!(std::ptr::eq(new.as_ptr(), Arc::as_ptr(&state.sessions[&path].document)));
        assert_eq!(AnimationDocument::load(&path).unwrap().clips[0].name, name);
    }
}

#[test]
fn changed_glb_before_save_reports_conflict_and_keeps_both_versions() {
    let (_folder, mut app, path, project) = real_save_fixture();
    let mut state = app.world_mut().resource_mut::<AnimationEditorState>();
    let session = state.sessions.get_mut(&path).unwrap();
    Arc::make_mut(&mut session.document).clips[0].name = "内存草稿".into();
    session.saved_cursor = None;
    write_directory_clip_fixture(&path, "外部版本");
    drive::launch_save(&mut state, &path, Some(&project)).unwrap();
    settle(&mut app);
    let state = app.world().resource::<AnimationEditorState>();
    let file = &state.save_files.as_ref().unwrap()[0];
    assert_eq!(file.state, SaveState::Conflict);
    assert_eq!(file.path, path);
    assert!(file.detail.is_some());
    assert!(state.glb_publication.is_none());
    assert!(state.sessions[&path].dirty());
    assert_eq!(state.sessions[&path].document.clips[0].name, "内存草稿");
    assert_eq!(AnimationDocument::load(&path).unwrap().clips[1].name, "外部版本");
}

#[test]
fn saving_another_glb_keeps_each_files_adopted_disk_bytes() {
    let (_folder, mut app, first, project) = real_save_fixture();
    let second = project.asset_root.join("other.glb");
    write_directory_clip_fixture(&second, "其他动作");
    let mut state = app.world_mut().resource_mut::<AnimationEditorState>();
    state.sessions.insert(second.clone(), Session::new(AnimationDocument::load(&second).unwrap()));
    for (path, name) in [(&first, "已保存甲"), (&second, "已保存乙")] {
        let mut state = app.world_mut().resource_mut::<AnimationEditorState>();
        let session = state.sessions.get_mut(path).unwrap();
        Arc::make_mut(&mut session.document).clips[0].name = name.into();
        session.saved_cursor = None;
        drive::launch_save(&mut state, path, Some(&project)).unwrap();
        settle(&mut app);
    }
    let mut state = app.world_mut().resource_mut::<AnimationEditorState>();
    let (first_id, a) = state.sessions[&first].adopted_disk_save().unwrap();
    let (second_id, b) = state.sessions[&second].adopted_disk_save().unwrap();
    assert!(second_id > first_id);
    assert_eq!(a.as_ref(), std::fs::read(&first).unwrap().as_slice());
    assert_eq!(b.as_ref(), std::fs::read(&second).unwrap().as_slice());
    let session = state.sessions.get_mut(&first).unwrap();
    Arc::make_mut(&mut session.document).clips[0].name = "新草稿".into();
    assert!(session.adopted_disk_save().is_none(), "旧回执不能证明同一游标的新文档内容");
}

#[test]
fn completed_disk_save_cannot_clear_a_new_edit_or_reopened_session() {
    for reopen in [false, true] {
        let (_folder, mut app, path, project) = real_save_fixture();
        let newer = {
            let mut state = app.world_mut().resource_mut::<AnimationEditorState>();
            let session = state.sessions.get_mut(&path).unwrap();
            Arc::make_mut(&mut session.document).clips[0].name = "已提交磁盘".into();
            session.saved_cursor = None;
            drive::launch_save(&mut state, &path, Some(&project)).unwrap();
            if reopen {
                let mut replacement = Session::new((*state.sessions[&path].document).clone());
                replacement.document = state.sessions[&path].document.clone(); // 相同文档指针也属于不同会话。
                replacement.saved_cursor = None;
                state.sessions.insert(path.clone(), replacement);
            } else {
                let session = state.sessions.get_mut(&path).unwrap();
                Arc::make_mut(&mut session.document).clips[0].name = "新确认草稿".into();
            }
            state.sessions[&path].document.clone()
        };
        settle(&mut app);
        let state = app.world().resource::<AnimationEditorState>();
        assert!(state.glb_publication.is_some());
        assert!(Arc::ptr_eq(&state.sessions[&path].document, &newer));
        assert!(state.sessions[&path].dirty());
        assert!(state.project_save_receipt.as_ref().unwrap().1.is_err());
        let file = &state.save_files.as_ref().unwrap()[0];
        assert_eq!(file.state, SaveState::PendingAdoption);
        assert_eq!(file.document.owner == state.sessions[&path].planned_save(&path).document.owner, !reopen);
        assert_eq!(AnimationDocument::load(&path).unwrap().clips[0].name, "已提交磁盘");
    }
}

#[test]
fn failed_save_after_publication_keeps_draft_and_failure_receipt() {
    let (mut app, path, _) = app_context();
    app.add_systems(Update, drive::drive);
    let root = path.parent().unwrap().to_path_buf();
    let project = AnimationProjectIdentity { asset_root: root, context: Some(7) };
    app.world_mut().resource_mut::<AnimationHost>().project_identity = Some(project.clone());
    let before = {
        let mut state = app.world_mut().resource_mut::<AnimationEditorState>();
        let session = state.sessions.get_mut(&path).unwrap();
        session.cursor = 1;
        let before = session.document.clone();
        let version = AnimationDocumentVersion::capture(session);
        let file = session.planned_save(&path);
        state.begin_document_save(version, file);
        before
    };
    let origin = project.origin(&path).unwrap();
    app.world_mut().resource_mut::<AnimationEditorState>().work = Some(Work {
        path: path.clone(), generation: None,
        task: IoTaskPool::get().spawn(async move {
            TaskResult::Save { result: Err("写后复验失败".into()), entered_save: true, write: super::data::GlbWrite::Published, origin: Some(origin) }
        }),
    });
    settle(&mut app);
    let state = app.world().resource::<AnimationEditorState>();
    assert!(Arc::ptr_eq(&before, &state.sessions[&path].document));
    assert!(state.sessions[&path].dirty());
    assert!(state.project_save_receipt.as_ref().unwrap().1.is_err());
    assert_eq!(state.save_files.as_ref().unwrap()[0].state, SaveState::PendingAdoption);
    assert_eq!(state.glb_publication.as_ref().unwrap().sequence, 1);
    assert_eq!(state.sessions[&path].saved_cursor, Some(0));
    assert_eq!(state.sessions[&path].history_save_point(), None);
}

#[test]
fn glb_history_conflict_keeps_the_cursor_and_retry_confirms_only_the_original_session() {
    let (_folder, mut app, path, project) = real_save_fixture();
    let original = std::fs::read(&path).unwrap();
    write_directory_clip_fixture(&path, "外部修改");
    let before = {
        let mut state = app.world_mut().resource_mut::<AnimationEditorState>();
        let session = state.sessions.get_mut(&path).unwrap();
        let clip = &session.document.clips[0];
        let edit = Edit::RenameClip { clip: 0, id: clip.source_index, before: clip.name.clone(), after: "草稿".into() };
        edit.apply(Arc::make_mut(&mut session.document), true).unwrap();
        session.history.push(edit);
        session.cursor = 1;
        let before = AnimationDocumentVersion::capture(session);
        drive::launch_save(&mut state, &path, Some(&project)).unwrap();
        before
    };
    settle(&mut app);
    {
        let mut state = app.world_mut().resource_mut::<AnimationEditorState>();
        let session = &state.sessions[&path];
        assert!(state.project_save_receipt.as_ref().unwrap().1.is_err());
        assert_eq!(state.save_files.as_ref().unwrap()[0].state, SaveState::Conflict);
        assert!(before.matches(session) && session.dirty() && !session.source_changed);
        assert_eq!(session.saved_cursor, Some(0));
        assert_eq!(session.history_save_point(), None);
        let mut reopened = Session::new(AnimationDocument::load(&path).unwrap());
        assert_eq!(reopened.document.clips[1].name, "外部修改");
        reopened.note_failed_save(&before);
        assert_eq!(reopened.history_save_point(), Some(0));

        std::fs::write(&path, original).unwrap();
        drive::launch_save(&mut state, &path, Some(&project)).unwrap();
    }
    settle(&mut app);
    let state = app.world().resource::<AnimationEditorState>();
    assert!(state.project_save_receipt.as_ref().unwrap().1.is_ok());
    assert_eq!(state.save_files.as_ref().unwrap()[0].state, SaveState::Written);
    assert_eq!(state.sessions[&path].history_save_point(), Some(1));
    assert_eq!(AnimationDocument::load(&path).unwrap().clips[0].name, "草稿");
}

#[test]
fn stale_project_save_cannot_adopt_same_path_session() {
    let (mut app, path, _) = app_context();
    app.add_systems(Update, drive::drive);
    let root = path.parent().unwrap().to_path_buf();
    let old = AnimationProjectIdentity { asset_root: root.clone(), context: Some(1) };
    let current = AnimationProjectIdentity { asset_root: root, context: Some(2) };
    app.world_mut().resource_mut::<AnimationHost>().project_identity = Some(current);
    let before = app.world().resource::<AnimationEditorState>().sessions[&path].document.clone();
    let origin = old.origin(&path).unwrap();
    let saved = (*before).clone();
    app.world_mut().resource_mut::<AnimationEditorState>().work = Some(Work {
        path: path.clone(), generation: None,
        task: IoTaskPool::get().spawn(async move {
            TaskResult::Save { result: Ok(saved), entered_save: true, write: super::data::GlbWrite::Published, origin: Some(origin) }
        }),
    });
    settle(&mut app);
    let state = app.world().resource::<AnimationEditorState>();
    assert!(Arc::ptr_eq(&before, &state.sessions[&path].document));
    assert!(state.project_save_receipt.is_none());
    assert_eq!(state.glb_publication.as_ref().unwrap().origin.project, old);
}
