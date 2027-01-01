//! 独立 GLB 在异常退出前后只共享恢复包与原件，验证新会话保存及外改保护。

use super::*;
use crate::{
    data::tests::{TemporaryDirectory, fixture_parts, glb},
    host::AnimationProjectIdentity,
    media::ExpandedAssetPreview,
    resources::{CleanupScope, Edit, PendingAction, SESSION_SCAN_BUDGET},
};
use feathrise_editor_core::{PresetWorkspaceTab, workspace_tabs::FileTab};
use std::{fs, path::Path, sync::Arc};

const KEY: &str = "actor.glb";

fn open(root: &Path, edit: bool) -> World {
    let path = root.join(KEY);
    let mut document = AnimationDocument::load(&path).unwrap();
    let mut state = AnimationEditorState { active: Some(path.clone()), ..default() };
    let session = if edit {
        let edit = Edit::AppendClip(Arc::new(document.create_clip().unwrap()));
        edit.apply(&mut document, true).unwrap();
        let mut session = Session::new(document);
        session.history.push(edit);
        session.cursor = 1;
        session
    } else {
        Session::new(document)
    };
    state.sessions.insert(path, session);
    let mut world = World::new();
    world.insert_resource(state);
    world.insert_resource(AnimationHost {
        open: true, tab: PresetWorkspaceTab::AssetPreview, asset_root: root.to_owned(),
        project_identity: Some(AnimationProjectIdentity { asset_root: root.to_owned(), context: Some(1) }),
        ..default()
    });
    world.insert_resource(AssetPreviewWorkspace {
        expanded: Some(ExpandedAssetPreview::new(1, KEY.into(), PresetWorkspaceTab::Scene)),
        central_active: true,
        ..default()
    });
    world
}

fn capture(world: &mut World) -> DraftCapture {
    let mut captures = Vec::new();
    collect(world, &mut captures);
    assert_eq!(captures.len(), 1);
    let capture = captures.pop().unwrap();
    assert_eq!(capture.key, KEY);
    capture
}

#[test]
fn new_clip_recovers_as_unsaved_then_uses_the_original_guarded_save() {
    let directory = TemporaryDirectory::new();
    let path = directory.0.join(KEY);
    let (json, binary) = fixture_parts();
    let original = glb(&json, &binary);
    fs::write(&path, &original).unwrap();
    let mut author = open(&directory.0, true);
    let draft = capture(&mut author);
    author.resource_mut::<AnimationEditorState>().current_mut().unwrap().position = 0.5;
    assert_eq!(draft.revision, capture(&mut author).revision);
    drop(author);
    let mut apply = prepare(KEY, draft.encode.unwrap()().unwrap()).unwrap();
    let mut reopened = open(&directory.0, false);
    let mut untouched = Vec::new();
    collect(&mut reopened, &mut untouched);
    assert!(untouched.is_empty(), "正常打开尚未采用的文件不能清除旧稿");
    reopened.resource_mut::<AnimationHost>().tab = PresetWorkspaceTab::Scene;
    assert!(!(adapter().opened)(&reopened, KEY));
    assert!(!apply(&mut reopened).unwrap());
    reopened.resource_mut::<AnimationHost>().tab = PresetWorkspaceTab::AssetPreview;
    assert!((adapter().opened)(&reopened, KEY));
    assert!(!(adapter().opened)(&reopened, "another.glb"));
    assert!(apply(&mut reopened).unwrap());
    let session = reopened.resource::<AnimationEditorState>().current().unwrap();
    assert!(session.dirty() && session.history.is_empty() && session.saved_cursor.is_none());
    assert_eq!(session.document.clips.len(), 3);
    assert_eq!(fs::read(&path).unwrap(), original);
    assert_eq!(session.document.disk_bytes().as_ref(), original.as_slice());
    fs::write(&path, b"changed after adoption").unwrap();
    assert!(session.document.save_rebased(&path).is_err());
    assert_eq!(fs::read(&path).unwrap(), b"changed after adoption");
    fs::write(&path, original).unwrap();
    let saved = session.document.save_rebased(&path).unwrap();
    assert_eq!(AnimationDocument::load(&path).unwrap().clips.len(), 3);

    // 正式回读已成功，下一次周期收集前缓存已被淘汰，仍须发出且只发出一次清理。
    let mut state = reopened.resource_mut::<AnimationEditorState>();
    let session = state.current_mut().unwrap();
    session.document = Arc::new(saved);
    session.saved_cursor = Some(session.cursor);
    state.sessions.remove(&path);
    assert!(capture(&mut reopened).encode.is_none());
    collect(&mut reopened, &mut untouched);
    assert!(untouched.is_empty());
}

#[test]
fn recovery_rotates_dirty_paths_and_coalesces_revisions_without_visiting_clean_sessions() {
    let mut state = AnimationEditorState::default();
    let doc = crate::data::tests::test_document();
    for n in 0..=SESSION_SCAN_BUDGET {
        let path = format!("{n}.glb");
        let mut dirty = Session::new(doc.clone());
        dirty.saved_cursor = None;
        state.sessions.insert(path.into(), dirty);
        state.sessions.insert(format!("clean-{n}.glb").into(), Session::new(doc.clone()));
    }
    let batch = |state: &mut AnimationEditorState| {
        let mut seen = Vec::new();
        state.collect_recovery(&AnimationHost::default(), |path, session, revision| {
            assert!(session.is_some() && !path.to_string_lossy().starts_with("clean-"));
            seen.push((path.to_owned(), revision));
        });
        seen
    };
    let first = batch(&mut state);
    assert_eq!(first.len(), SESSION_SCAN_BUDGET);
    let (path, old) = &first[0];
    state.sessions.get_mut(path).unwrap().document = Arc::new(doc);
    let next = batch(&mut state);
    assert_eq!(next.len(), SESSION_SCAN_BUDGET);
    assert_eq!(next[0].0, Path::new(&format!("{SESSION_SCAN_BUDGET}.glb")));
    assert_eq!(next[1].0, *path);
    assert_ne!(next[1].1, *old);
}

#[test]
fn recovery_warns_instead_of_bypassing_scene_reference_checks() {
    let directory = TemporaryDirectory::new();
    let (json, binary) = fixture_parts();
    fs::write(directory.0.join(KEY), glb(&json, &binary)).unwrap();
    let mut author = open(&directory.0, true);
    author.resource_mut::<AnimationEditorState>().current_mut().unwrap()
        .record_cleanup(CleanupScope::new(1, Some(2), None));
    assert!(capture(&mut author).encode.unwrap()().err().unwrap().contains("手动保存"));
}

#[test]
fn recovery_keeps_previous_copy_during_gestures_saves_and_external_writes() {
    let directory = TemporaryDirectory::new();
    let path = directory.0.join(KEY);
    let (json, binary) = fixture_parts();
    fs::write(&path, glb(&json, &binary)).unwrap();
    let mut author = open(&directory.0, true);
    let mut held = Vec::new();
    author.resource_mut::<AnimationEditorState>().pending = Some(PendingAction::Save);
    collect(&mut author, &mut held);
    author.resource_mut::<AnimationEditorState>().pending = None;
    author.resource_mut::<AnimationEditorState>().timeline_held = true;
    collect(&mut author, &mut held);
    author.resource_mut::<AnimationEditorState>().timeline_held = false;
    author.resource_mut::<AnimationEditorState>().write_reserved_sources.push(path.clone());
    collect(&mut author, &mut held);
    author.resource_mut::<AnimationEditorState>().write_reserved_sources.clear();
    assert!(held.is_empty());
    assert!(capture(&mut author).encode.is_some());
    author.resource_mut::<AnimationHost>().file_reserved_sources.push(path.clone());
    author.resource_mut::<AnimationEditorState>().sessions.remove(&path);
    collect(&mut author, &mut held);
    assert!(held.is_empty(), "来源仍在写入时不清理旧稿");
    author.resource_mut::<AnimationHost>().file_reserved_sources.clear();
    assert!(capture(&mut author).encode.is_none());
}

#[test]
fn changed_external_or_open_draft_cannot_adopt_an_older_candidate() {
    let directory = TemporaryDirectory::new();
    let image = directory.0.join("cloth.png");
    let (mut json, binary) = fixture_parts();
    json["images"] = serde_json::json!([{"uri":"cloth.png"}]);
    fs::write(directory.0.join(KEY), glb(&json, &binary)).unwrap();
    fs::write(&image, b"old").unwrap();
    let mut author = open(&directory.0, true);
    let mut payload = || capture(&mut author).encode.unwrap()().unwrap();
    let candidate = payload();
    assert_eq!(candidate.sources.len(), 2);
    assert_eq!(candidate.sources[1].1, Some(feathrise_editor_assets::files::bytes_hash(b"old")));
    assert!(prepare(KEY, candidate).unwrap()(&mut open(&directory.0, true)).is_err());
    let mut apply = prepare(KEY, payload()).unwrap();
    fs::write(&image, b"new").unwrap();
    assert!(prepare(KEY, payload()).is_err());
    let mut reopened = open(&directory.0, false);
    assert!(apply(&mut reopened).is_err());
    assert!(!reopened.resource::<AnimationEditorState>().current().unwrap().dirty());
    assert_eq!(fs::read(&image).unwrap(), b"new");
}
