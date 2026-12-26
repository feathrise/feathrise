//! 从公共输入到单槽试播、确认和保存，验证取消与返回调整都不改源文档。
use super::*;
use crate::{
    components::{AnimationAction, AnimationButton, AnimationNumericField},
    control, drive, data::{AnimationDocument, tests::{TemporaryDirectory, test_scene}},
    editor_tests::{app_context, commit_numeric_value, queue, run_until_idle}, resources::Session,
};
use bevy::prelude::{App, ButtonInput, IntoScheduleConfigs, KeyCode, Update, default};
use feathrise_editor_animation_model::{host::AnimationHost, media::{AssetPreviewWorkspace, ExpandedAssetPreview}};
use feathrise_editor_core::PresetWorkspaceTab;
use feathrise_editor_ui::EditorButtonClick;

const FILE: &str = "animation-regression-alpha.glb";

fn fixture() -> (App, TemporaryDirectory) {
    let directory = TemporaryDirectory::new();
    let path = directory.0.join(FILE);
    let mut model = test_scene(&serde_json::json!({
        "asset": { "version":"2.0" }, "nodes":[{"name":"骨架","children":[1]}, {"name":"手腕"}],
        "scenes":[{"nodes":[0]}]
    }));
    for i in 0..2 {
        let mut clip = model.create_clip().unwrap();
        let track = clip.channels.iter_mut().find(|c| c.node == i && c.path == "translation").unwrap();
        track.keys[1].value[0] = 1. + i as f32;
        model.clips.push(clip);
    }
    std::fs::write(&path, model.encode().unwrap()).unwrap();
    let (mut app, _, _) = app_context();
    app.add_systems(Update, (control::input, drive::drive).chain());
    let mut host = app.world_mut().resource_mut::<AnimationHost>();
    host.asset_root = directory.0.clone();
    host.tab = PresetWorkspaceTab::AssetPreview;
    app.world_mut().resource_mut::<AssetPreviewWorkspace>().expanded = Some(ExpandedAssetPreview {
        id:1, path:FILE.into(), return_tab:PresetWorkspaceTab::Scene, view:default(), image:default(),
        framed:false, target:default(), audio_position:0.,
    });
    let mut state = app.world_mut().resource_mut::<AnimationEditorState>();
    state.active = Some(path.clone());
    state.sessions.insert(path.clone(),Session::new(AnimationDocument::load(&path).unwrap()));
    assert!(state.select_current_clip() && state.enter_animation_edit());
    state.select_pose_node(1);
    state.seek(0.25);
    open(&mut state);
    (app, directory)
}

fn state(app: &App) -> &AnimationEditorState { app.world().resource() }

fn click(app: &mut App, op: MixAction) {
    let binding = state(app).revision;
    let id = app.world_mut().spawn((AnimationButton { action:AnimationAction::Mix(op), binding },
        EditorButtonClick::triggered())).id();
    run_until_idle(app);
    app.world_mut().entity_mut(id).despawn();
}

#[test]
fn mix_preview_and_commit_share_one_result_through_undo_save_and_reload() {
    use MixAction::*;
    let (mut app, directory) = fixture();
    let original = state(&app).document_snapshot().unwrap();
    click(&mut app, Add);
    click(&mut app, Mask);
    click(&mut app, Loop);
    commit_numeric_value(&mut app,AnimationNumericField::Mix(MixField::Duration),2.);
    click(&mut app, Preview);
    assert!(state(&app).mix_preview().is_some(),"{}",state(&app).status);
    assert!(!state(&app).editable());
    assert_eq!(state(&app).playback_duration(),2.);
    assert_eq!(state(&app).current().unwrap().cursor,0);
    assert!(Arc::ptr_eq(&original,&state(&app).document_snapshot().unwrap()));
    click(&mut app, Preview);
    assert!(state(&app).mix_preview().is_none());
    assert_eq!(state(&app).position(),0.25);
    click(&mut app, Preview);
    let shown = state(&app).mix_preview().unwrap().clip.clone();
    click(&mut app, Bake);
    let session = state(&app).current().unwrap();
    assert_eq!((session.cursor,session.clip),(1,2),"{}",state(&app).status);
    assert_eq!(session.document.clips[2],*shown);
    queue(&mut app, PendingAction::Undo);
    assert_eq!(state(&app).current().unwrap().document.clips,original.clips);
    queue(&mut app, PendingAction::Redo);
    queue(&mut app, PendingAction::Save);
    let saved = AnimationDocument::load(&directory.0.join(FILE)).unwrap();
    assert_eq!(saved.clips[2],*shown);
    assert!(saved.rig_is_baked(2));
}

#[test]
fn escape_or_source_change_drops_mix_candidate() {
    for escape in [false,true] {
        let (mut app, _directory) = fixture();
        operate(&mut app.world_mut().resource_mut::<AnimationEditorState>(),MixAction::Preview);
        app.update();
        assert!(state(&app).rig_bake.is_some());
        if escape {
            let mut input = ButtonInput::default();
            input.press(KeyCode::Escape);
            app.insert_resource(input);
        } else {
            app.world_mut().resource_mut::<AnimationEditorState>().current_mut().unwrap().select_clip(1);
        }
        run_until_idle(&mut app);
        assert!(state(&app).mix_preview().is_none());
        assert_eq!(state(&app).current().unwrap().cursor,0);
    }
}
