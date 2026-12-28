//! 使用实际编辑队列与 drive 轮询，覆盖迟到采用、历史和发布回执。
use super::*;
use crate::{
    data::{ContentItem, tests::{TemporaryDirectory, copied_objects::weapons, write_directory_clip_fixture}},
    editor_tests::{app_context, run_until_idle},
    resources::{Edit, Session},
};
use feathrise_editor_animation_model::{host::AnimationHost, media::ExpandedAssetPreview};
use feathrise_editor_core::PresetWorkspaceTab;
use std::fs;

mod proposals;

fn fixture() -> (TemporaryDirectory, App, State, Copied) {
    let temp = TemporaryDirectory::new();
    let (mut app, _, _) = app_context();
    app.init_resource::<ButtonInput<KeyCode>>().add_systems(Update, crate::drive::drive);
    let root = temp.0.canonicalize().unwrap();
    let source = root.join("武器.glb");
    let path = root.join("侠客.glb");
    fs::write(&source, weapons()).unwrap();
    write_directory_clip_fixture(&path, "待机");
    let project = AnimationProjectIdentity { asset_root:root.clone(), context:Some(7) };
    let world = app.world_mut();
    {
        let mut host = world.resource_mut::<AnimationHost>();
        host.asset_root = root.clone();
        host.project_identity = Some(project.clone());
        host.tab = PresetWorkspaceTab::AssetPreview;
        host.selected_asset = Some("侠客.glb".into());
        let mut preview = world.resource_mut::<AssetPreviewState>();
        preview.selected_tab = Some(2);
        preview.selected_path = Some("侠客.glb".into());
        let tab = |id, name: &str| ExpandedAssetPreview {
            id, path:name.into(), return_tab:PresetWorkspaceTab::Scene, view:default(), image:default(),
            framed:false, target:default(), audio_position:0.,
        };
        let mut media = world.resource_mut::<AssetPreviewWorkspace>();
        media.central_active = true;
        media.expanded = Some(tab(2,"侠客.glb"));
        media.parked.push(tab(1,"武器.glb"));
    }
    let mut state = world.resource_mut::<AnimationEditorState>();
    state.active = Some(path.clone());
    for file in [&source,&path] {
        state.sessions.insert(file.clone(), Session::new(AnimationDocument::load(file).unwrap()));
    }
    let bind = |tab, file: &Path| {
        let session = state.sessions.get(file).unwrap();
        State { project:Some(project.clone()), tab:Some(tab), path:Some(file.to_owned()), root:root.clone(),
            model:(Some(Entity::PLACEHOLDER),None),
            shown:Some(session.document.clone()), version:Some(AnimationDocumentVersion::capture(session)), ..default() }
    };
    let origin = bind(1, &source);
    let mut selection = GlbTreeSelection::default();
    let item = |id| ContentItem { kind:ContentKind::Node, id };
    selection.select(source.clone(), Some(item(0)), false, false, false);
    selection.select(source.clone(), Some(item(2)), true, false, false);
    let copied = origin.freeze_row(&selection, &GlbTreeRow { path:source, item:item(2) }).unwrap();
    assert_eq!(copied.spans.len(), 2);
    let target = bind(2, &path);
    (temp, app, target, copied)
}

#[test]
fn copy_and_drag_refuse_rebinding_a_live_selection_to_another_draft() {
    let path = PathBuf::from("武器.glb");
    let doc = Arc::new(AnimationDocument::from_glb_bytes(&path, weapons()).unwrap());
    let row = GlbTreeRow { path: path.clone(), item: ContentItem { kind: ContentKind::Node, id: 0 } };
    for mode in ["单选", "多选", "全选"] {
        let mut selection = GlbTreeSelection::default();
        selection.select(path.clone(), Some(row.item), false, false, false);
        match mode {
            "单选" => selection.bind_primary(Some(Arc::downgrade(&doc))),
            "全选" => selection.all_in_document(&doc, ContentKind::Node),
            _ => {
                selection.begin_visible_in(Some(Arc::downgrade(&doc)));
                selection.finish_visible(Arc::from([ContentSpan { kind: ContentKind::Node, first: 0, last: 2 }]), 3, true);
            }
        }
        let mut panel = State { tab: Some(1), path: Some(path.clone()), shown: Some(doc.clone()), ..default() };
        let clipboard = panel.freeze(&selection).unwrap();
        panel.shown = Some(Arc::new((*doc).clone()));
        assert!(panel.freeze(&selection).is_none());
        assert!(panel.freeze_row(&selection, &row).is_none());
        assert!(Arc::ptr_eq(&clipboard.document, &doc), "已复制的快照应继续引用原草稿");
    }
}

#[test]
fn copy_survives_closed_source_and_round_trips_through_one_real_history_entry() {
    let (_temp, mut app, target, copied) = fixture();
    let source = copied.origin.clone();
    app.world_mut().resource_mut::<AssetPreviewWorkspace>().parked.clear();
    {
        let mut state = app.world_mut().resource_mut::<AnimationEditorState>();
        state.sessions.remove(&source);
        assert!(target.paste(&mut state, copied.clone(), true, false).is_err());
        target.paste(&mut state, copied.clone(), false, false).unwrap();
        assert!(target.paste(&mut state, copied, false, false).is_err());
    }
    run_until_idle(&mut app);
    for (request, cursor, count) in [(PendingAction::Undo,0,2),(PendingAction::Redo,1,3),(PendingAction::Save,1,3)] {
        let mut state = app.world_mut().resource_mut::<AnimationEditorState>();
        let session = state.current().unwrap();
        assert!(matches!(session.history.as_slice(), [Edit::Structure { origin:StructureOrigin::ObjectImport, .. }]),
            "{}", state.status);
        assert!(!session.material_action(&PendingAction::Undo));
        state.pending = Some(request);
        run_until_idle(&mut app);
        let state = app.world().resource::<AnimationEditorState>();
        let session = state.current().unwrap();
        assert_eq!((session.cursor,session.document.clips.len(),session.metadata.durations.len()), (cursor,count,count));
        assert_eq!(session.history.len(), 1);
    }
    let state = app.world().resource::<AnimationEditorState>();
    assert!(matches!(&state.project_save_receipt, Some((_, Ok(())))), "{}",state.status);
    assert_eq!(fs::read(source).unwrap(), weapons());
    assert_eq!(AnimationDocument::load(target.path.as_ref().unwrap()).unwrap().clips.len(), 3);
}

#[test]
fn animation_preview_is_verified_before_stopping_and_cannot_redirect_a_model_copy() {
    use feathrise_editor_animation_model::request::{PreviewRigAnimation, RigPreviewRequest};
    let (_temp, mut app, mut target, weapon) = fixture();
    let mut state = app.world_mut().resource_mut::<AnimationEditorState>();
    target.model.1 = Some(23);
    let property = ContentItem { kind:ContentKind::Animation,id:weapon.document.clips[0].source_index };
    let mut selection = GlbTreeSelection::default();
    selection.select(weapon.origin.clone(),Some(property),false,false,false);
    let panel = State { tab:weapon.tab, root:weapon.root.clone(), path:Some(weapon.origin.clone()),
        shown:Some(weapon.document.clone()), version:weapon.version.clone(), ..default() };
    let source = panel.freeze(&selection).unwrap();
    state.rig_preview = Some(RigPreviewRequest {
        ticket:1, source:source.origin.clone(), ready:true, failed:false,
        request:PreviewRigAnimation { model_path:"侠客.glb".into(),animation_path:"武器.glb".into(),
            host_path:"侠客.glb".into(),host_tab:2,host_generation:22,asset_root:target.root.clone(),
            clip_index:0,recheck_source:false },
    });
    assert!(target.paste(&mut state,source.clone(),true,true).is_err());
    assert!(state.rig_preview.is_some() && !state.busy());
    state.rig_preview.as_mut().unwrap().request.host_generation = 23;
    assert!(target.transfer_request(&state,&weapon,true).is_err());
    let request = target.transfer_request(&state,&source,true).unwrap();
    assert_eq!(request.target.path,*target.path.as_ref().unwrap());
    assert_eq!(request.live_source.as_ref().unwrap().path,source.origin);
    state.transfer_blocked.push(source.origin.clone());
    assert!(target.paste(&mut state,source,true,true).is_err());
    assert!(state.rig_preview.is_some() && !state.busy());
}

#[test]
fn redo_of_external_animation_reinstates_publication_guard_but_local_edits_do_not() {
    use crate::composition::tests::{ACTION, MODEL};
    let (_temp, mut app, mut target, weapon) = fixture();
    let path = target.path.clone().unwrap();
    // 目录夹具不含场景。动作映射须以真实 Scene0 下的骨架作为目标。
    fs::write(&path, MODEL).unwrap();
    let actor = Session::new(AnimationDocument::load(&path).unwrap());
    target.shown = Some(actor.document.clone());
    target.version = Some(AnimationDocumentVersion::capture(&actor));
    app.world_mut().resource_mut::<AnimationEditorState>().sessions.insert(path.clone(), actor);
    fs::write(&weapon.origin, ACTION).unwrap();
    let source = Arc::new(AnimationDocument::load(&weapon.origin).unwrap());
    let mut selection = GlbTreeSelection::default();
    selection.select(weapon.origin.clone(), Some(ContentItem {
        kind:ContentKind::Animation, id:source.clips[0].source_index,
    }), false, false, false);
    let panel = State { path:Some(weapon.origin.clone()), tab:weapon.tab, root:weapon.root.clone(),
        shown:Some(source), ..default() };
    let copied = panel.freeze(&selection).unwrap();
    {
        let mut state = app.world_mut().resource_mut::<AnimationEditorState>();
        let request = target.transfer_request(&state, &copied, false).unwrap();
        queue_paste(&mut state, copied).unwrap();
        state.transfer_work = Some(request);
    }
    run_until_idle(&mut app);
    for (action, dirty) in [(PendingAction::Undo,false),(PendingAction::Redo,true)] {
        let mut state = app.world_mut().resource_mut::<AnimationEditorState>();
        assert!(state.current().unwrap().import_action(&action), "{}",state.status);
        state.pending = Some(action);
        run_until_idle(&mut app);
        let session = app.world().resource::<AnimationEditorState>().current().unwrap();
        assert_eq!(session.transfer_dirty(),dirty);
        assert_eq!(session.cursor,usize::from(dirty));
    }
    let mut state = app.world_mut().resource_mut::<AnimationEditorState>();
    state.transfer_blocked.push(path.clone());
    let error = crate::drive::launch_save(&mut state, &path, target.project.as_ref()).unwrap_err();
    assert!(error.contains("场景编辑") && !state.busy());
    assert_eq!(fs::read(&path).unwrap(),MODEL);
    let session = state.current().unwrap();
    let local = crate::composition::append_clips(&session.document, Vec::new(), false);
    assert!(!session.import_action(&PendingAction::Edit(local)));
}

#[test]
fn cancelling_ime_composition_does_not_cancel_the_import() {
    let (_temp, mut app, target, copied) = fixture();
    let world = app.world_mut();
    target.paste(&mut world.resource_mut::<AnimationEditorState>(), copied, true, false).unwrap();
    world.insert_resource(feathrise_editor_core::EditorTextInputGuard { block_shortcuts:true });
    world.resource_mut::<ButtonInput<KeyCode>>().press(KeyCode::Escape);
    run_until_idle(&mut app);
    let state = app.world().resource::<AnimationEditorState>();
    assert_eq!(state.current().unwrap().cursor, 1, "{}", state.status);
}

#[test]
fn undo_import_restores_the_publication_scope_of_the_local_draft() {
    let (_temp, mut app, mut target, copied) = fixture();
    let path = target.path.clone().unwrap();
    app.world_mut().resource_mut::<AnimationEditorState>().pending =
        Some(PendingAction::Command(crate::editing::Command::CreateClip));
    run_until_idle(&mut app);
    {
        let mut state = app.world_mut().resource_mut::<AnimationEditorState>();
        let session = state.current().unwrap();
        assert_eq!(session.cursor, 1, "{}", state.status);
        target.shown = Some(session.document.clone());
        target.version = Some(AnimationDocumentVersion::capture(session));
        target.paste(&mut state, copied, false, false).unwrap();
    }
    run_until_idle(&mut app);
    assert!(app.world().resource::<AnimationEditorState>().current().unwrap().transfer_dirty());
    app.world_mut().resource_mut::<AnimationEditorState>().pending = Some(PendingAction::Undo);
    run_until_idle(&mut app);
    let mut state = app.world_mut().resource_mut::<AnimationEditorState>();
    let session = state.current().unwrap();
    assert!(session.dirty() && !session.transfer_dirty());
    state.transfer_blocked.push(path.clone());
    crate::drive::launch_save(&mut state, &path, target.project.as_ref()).unwrap();
    run_until_idle(&mut app);
    let state = app.world().resource::<AnimationEditorState>();
    assert!(!state.current().unwrap().dirty(), "{}", state.status);
    assert_eq!(AnimationDocument::load(&path).unwrap().clips.len(), 3);
}

#[test]
fn replacement_import_at_the_saved_depth_is_a_different_version() {
    let (_temp, mut app, mut target, copied) = fixture();
    target.paste(&mut app.world_mut().resource_mut::<AnimationEditorState>(), copied.clone(), false, false).unwrap();
    run_until_idle(&mut app);
    for action in [PendingAction::Save, PendingAction::Undo] {
        app.world_mut().resource_mut::<AnimationEditorState>().pending = Some(action);
        run_until_idle(&mut app);
    }
    {
        let mut state = app.world_mut().resource_mut::<AnimationEditorState>();
        let session = state.current().unwrap();
        assert_eq!((session.cursor,session.saved_cursor), (0,Some(1)), "{}",state.status);
        assert!(session.transfer_dirty());
        target.shown = Some(session.document.clone());
        target.version = Some(AnimationDocumentVersion::capture(session));
        target.paste(&mut state, copied, false, false).unwrap();
    }
    run_until_idle(&mut app);
    let state = app.world().resource::<AnimationEditorState>();
    let session = state.current().unwrap();
    assert_eq!((session.cursor,session.saved_cursor), (1,None), "{}",state.status);
    assert!(session.transfer_dirty());
}

#[test]
fn escape_reopened_tabs_stale_versions_and_project_switch_reject_even_a_ready_result() {
    for fault in ["escape","target-tab","source-tab","source-version","target-version","project","source-disk","model"] {
        let (_temp, mut app, target, copied) = fixture();
        let world = app.world_mut();
        let source = copied.origin.clone();
        let path = target.path.as_ref().unwrap();
        let original = fs::read(path).unwrap();
        if fault == "source-disk" { fs::write(&source, b"changed").unwrap(); }
        target.paste(&mut world.resource_mut::<AnimationEditorState>(), copied, true, false).unwrap();
        match fault {
            "escape" => world.resource_mut::<ButtonInput<KeyCode>>().press(KeyCode::Escape),
            "target-tab" => world.resource_mut::<AssetPreviewWorkspace>().expanded.as_mut().unwrap().id += 10,
            "source-tab" => world.resource_mut::<AssetPreviewWorkspace>().parked[0].id += 10,
            "source-version" | "target-version" => {
                let file = if fault == "source-version" { &source } else { path };
                world.resource_mut::<AnimationEditorState>().sessions.insert(file.clone(),
                    Session::new(AnimationDocument::load(file).unwrap()));
            }
            "model" => {
                world.resource_mut::<AssetPreviewState>().model = Some(
                    feathrise_editor_animation_model::media::AssetPreviewModelSession::new(7,Handle::default()));
            }
            "project" => world.resource_mut::<AnimationHost>().project_identity.as_mut().unwrap().context = Some(8),
            _ => {}
        }
        assert!(world.resource::<AnimationEditorState>().busy());
        run_until_idle(&mut app);
        let state = app.world().resource::<AnimationEditorState>();
        let session = state.current().unwrap();
        assert!(session.history.is_empty() && !session.dirty(), "{fault}");
        assert_eq!(fs::read(path).unwrap(), original);
    }
}
