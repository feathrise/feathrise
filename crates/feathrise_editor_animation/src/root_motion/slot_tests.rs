//! 通过编辑器的真实单槽提交和回执验证首段试播、取消与来源换代。
use super::{slot, tests::translation_only};
use crate::{
    data::{AnimationDocument, tests::TemporaryDirectory},
    drive,
    editor_tests::{app_context, run_until_idle},
    resources::{AnimationEditorState, Session},
    retarget::tests::test_rig,
};
use bevy::prelude::{App, ButtonInput, KeyCode, Update, default};
use feathrise_editor_animation_model::{
    host::AnimationHost,
    media::{AssetPreviewWorkspace, ExpandedAssetPreview},
};
use feathrise_editor_core::PresetWorkspaceTab;
use std::{fs, path::PathBuf, sync::Arc};

const FILE: &str = "animation-regression-alpha.glb";

fn state(app: &App) -> &AnimationEditorState {
    app.world().resource()
}

mod contact_tests;

fn setup() -> (App, TemporaryDirectory, PathBuf) {
    let dir = TemporaryDirectory::new();
    let path = dir.0.join(FILE);
    let source = dir.0.join("冲刺.glb");
    fs::write(&path, test_rig(1., 0., 0.).encode().unwrap()).unwrap();
    fs::write(&source, translation_only().encode().unwrap()).unwrap();
    let (mut app, _, _) = app_context();
    app.add_systems(Update, drive::drive);
    let mut host = app.world_mut().resource_mut::<AnimationHost>();
    host.asset_root = dir.0.clone();
    host.tab = PresetWorkspaceTab::AssetPreview;
    app.world_mut()
        .resource_mut::<AssetPreviewWorkspace>()
        .expanded = Some(ExpandedAssetPreview {
        id: 1,
        path: FILE.into(),
        return_tab: PresetWorkspaceTab::Scene,
        view: default(),
        image: default(),
        framed: false,
        target: default(),
        audio_position: 0.,
    });
    let mut state = app.world_mut().resource_mut::<AnimationEditorState>();
    state.exit_animation_edit();
    state.active = Some(path.clone());
    for file in [&path, &source] {
        state.sessions.insert(
            file.clone(),
            Session::new(AnimationDocument::load(file).unwrap()),
        );
    }
    (app, dir, source)
}

fn start() -> (App, TemporaryDirectory, PathBuf) {
    let (mut app, dir, source) = setup();
    let mut state = app.world_mut().resource_mut::<AnimationEditorState>();
    let expected = state.sessions[&source].document.clone();
    slot::preview(&mut state, &source, &expected, 0, false).unwrap();
    (app, dir, source)
}

#[test]
fn read_only_source_verifies_frozen_binary_instead_of_editor_material_rows() {
    let dir = TemporaryDirectory::new();
    let path = dir.0.join("角色.gltf");
    let bin = dir.0.join("角色.bin");
    let target_path = dir.0.join(FILE);
    fs::write(&target_path, test_rig(1., 0., 0.).encode().unwrap()).unwrap();
    let target = AnimationDocument::load(&target_path).unwrap();
    let snapshot = translation_only().structure_snapshot().unwrap();
    let mut doc = snapshot.json().clone();
    let mut bytes = snapshot.read_buffers().unwrap()[0].to_vec();
    let positions = doc["animations"][0]["samplers"][0]["output"].clone();
    doc["buffers"][0]["uri"] = serde_json::json!("角色.bin");
    doc["nodes"][1]["mesh"] = serde_json::json!(0);
    doc["meshes"] =
        serde_json::json!([{"primitives":[{"mode":0,"attributes":{"POSITION":positions}}]}]);
    fs::write(&path, serde_json::to_vec(&doc).unwrap()).unwrap();
    fs::write(&bin, &bytes).unwrap();
    let source = Session::new(AnimationDocument::load(&path).unwrap()).document;
    assert!(source.read_only);
    assert!(source.clips[0].channels.iter().any(|c| c.is_material()));
    slot::verify_files(&path, &source, &target_path, &target).unwrap();
    // JSON 没变，单独更新外置缓冲仍必须拒绝旧试播。
    bytes[0] ^= 1;
    fs::write(bin, bytes).unwrap();
    assert!(slot::verify_files(&path, &source, &target_path, &target).is_err());
}

#[test]
fn empty_target_switches_tracks_at_the_same_time_and_only_appends_on_confirmation() {
    let (mut app, dir, source) = start();
    let target = state(&app).document_snapshot().unwrap();
    run_until_idle(&mut app);
    let shown = {
        let mut editor = app.world_mut().resource_mut::<AnimationEditorState>();
        assert!(editor.mix_preview().is_some(), "{}", editor.status);
        assert_eq!(editor.playback_duration(), 1.);
        assert!(editor.visible() && !editor.editable());
        assert_eq!(editor.current().unwrap().cursor, 0);
        assert!(Arc::ptr_eq(&target, &editor.document_snapshot().unwrap()));
        let fixed = editor.mix_preview().unwrap().clip.clone();
        editor.seek(0.375);
        slot::select(&mut editor, true).unwrap();
        assert_eq!(editor.position(), 0.375);
        let trial = editor.trial_draft().unwrap().preview.as_ref().unwrap();
        let motion = trial.motion.as_ref().unwrap();
        assert!(Arc::ptr_eq(&fixed, &motion.in_place));
        assert!(Arc::ptr_eq(&trial.snapshot.clip, &motion.moving));
        let shown = trial.snapshot.clip.clone();
        slot::confirm(&mut editor).unwrap();
        shown
    };
    run_until_idle(&mut app);
    let editor = state(&app);
    let current = editor.current().unwrap();
    assert!(editor.mix.is_none());
    assert_eq!((current.cursor, current.clip), (1, 0), "{}", editor.status);
    assert_eq!(current.document.clips[0], *shown);
    assert_eq!(editor.sessions[&source].cursor, 0);
    assert!(
        AnimationDocument::load(&dir.0.join(FILE))
            .unwrap()
            .clips
            .is_empty()
    );
}

#[test]
fn cancel_or_reopened_origin_never_accepts_the_old_work() {
    for confirm in [false, true] {
        for escape in [false, true] {
            let (mut app, _dir, source) = start();
            if confirm {
                run_until_idle(&mut app);
                slot::confirm(&mut app.world_mut().resource_mut::<AnimationEditorState>()).unwrap();
            }
            app.update();
            assert!(state(&app).rig_bake.is_some());
            if escape {
                let mut key = ButtonInput::default();
                key.press(KeyCode::Escape);
                app.insert_resource(key);
            } else {
                let mut editor = app.world_mut().resource_mut::<AnimationEditorState>();
                editor.sessions.insert(
                    source.clone(),
                    Session::new(AnimationDocument::load(&source).unwrap()),
                );
            }
            run_until_idle(&mut app);
            let editor = state(&app);
            assert!(editor.current().unwrap().document.clips.is_empty());
            assert_eq!(editor.current().unwrap().cursor, 0);
            if !escape || !confirm {
                assert!(editor.mix_preview().is_none());
            }
        }
    }
}

#[test]
fn replacement_on_disk_without_file_notification_blocks_confirmation() {
    for overwrite_target in [false, true] {
        let (mut app, dir, source) = start();
        run_until_idle(&mut app);
        let path = if overwrite_target {
            dir.0.join(FILE)
        } else {
            source
        };
        fs::write(&path, test_rig(1., 1., 0.).encode().unwrap()).unwrap();
        slot::confirm(&mut app.world_mut().resource_mut::<AnimationEditorState>()).unwrap();
        run_until_idle(&mut app);
        let mut editor = app.world_mut().resource_mut::<AnimationEditorState>();
        assert_eq!(editor.current().unwrap().cursor, 0);
        assert!(editor.current().unwrap().document.clips.is_empty());
        assert!(editor.mix_preview().is_none());
        assert!(editor.status.contains("磁盘"), "{}", editor.status);
        slot::dismiss(&mut editor);
        assert!(!editor.current().unwrap().timeline_open);
    }
}

#[test]
fn closing_a_trial_returns_the_view_and_releases_the_candidate() {
    let (mut app, _dir, _source) = start();
    let before = state(&app).document_snapshot().unwrap();
    run_until_idle(&mut app);
    {
        let mut editor = app.world_mut().resource_mut::<AnimationEditorState>();
        assert!(editor.mix_preview().is_some());
        editor.seek(0.75);
        slot::dismiss(&mut editor);
        assert!(editor.status.contains("已关闭"));
        assert!(!editor.current().unwrap().timeline_open);
        assert_eq!(editor.position(), 0.);
    }
    run_until_idle(&mut app);
    let editor = state(&app);
    assert!(editor.mix.is_none());
    assert!(Arc::ptr_eq(&before, &editor.document_snapshot().unwrap()));
    assert_eq!(editor.current().unwrap().cursor, 0);
}

#[test]
fn escape_before_worker_launch_cancels_preview_or_confirmation_in_the_same_frame() {
    for confirm in [false, true] {
        let (mut app, _dir, _source) = start();
        if confirm {
            run_until_idle(&mut app);
            slot::confirm(&mut app.world_mut().resource_mut::<AnimationEditorState>()).unwrap();
        }
        let mut key = ButtonInput::default();
        key.press(KeyCode::Escape);
        app.insert_resource(key);
        app.update();
        // 待执行的请求直接撤下。释放临时片段仍可借用工作槽，不能借此启动一次烘焙。
        assert!(state(&app).pending.is_none() && state(&app).rig_bake.is_none());
        assert!(state(&app).status.contains("已取消根运动处理"));
        app.world_mut()
            .resource_mut::<ButtonInput<KeyCode>>()
            .clear();
        run_until_idle(&mut app);
        let current = state(&app).current().unwrap();
        assert_eq!(current.cursor, 0);
        assert!(current.document.clips.is_empty());
        assert_eq!(state(&app).mix_preview().is_some(), confirm);
    }
}

#[test]
fn repair_owns_its_source_across_tab_switches_and_never_becomes_root_motion_input() {
    use crate::quality::{self, repair};
    let (mut app, dir) = repair::tests::fixture();
    repair::tests::start_preview(&mut app);
    let mut editor = app.world_mut().resource_mut::<AnimationEditorState>();
    let origin = editor.active.clone().unwrap();
    let original = editor.sessions[&origin].document.clone();
    let draft = repair::draft(&editor).unwrap().clone();
    // 同文件、跨文件都不能借用修复前的原片段。换标签和修复回收可能在同一帧。
    assert!(slot::preview(&mut editor, &origin, &original, 0, true).is_err());
    assert_eq!(repair::draft(&editor), Some(&draft));
    let other = dir.0.join("空目标.glb");
    editor
        .sessions
        .insert(other.clone(), Session::new(test_rig(1., 0., 0.)));
    editor.active = Some(other.clone());
    assert!(editor.can_create_clip());
    assert!(slot::preview(&mut editor, &origin, &original, 0, true).is_err());
    assert!(editor.pending.is_none() && editor.mix.is_none() && repair::active(&editor));
    assert_eq!(editor.sessions[&other].cursor, 0);

    editor.active = Some(origin.clone());
    repair::cancel(&mut editor);
    // 普通未插入姿势同样保留。仅有检查报告时可开始试播，试播期间不能重新发起修复。
    editor.sessions.get_mut(&origin).unwrap().pose = Some(draft.clone());
    assert!(slot::preview(&mut editor, &origin, &original, 0, true).is_err());
    assert_eq!(
        editor.sessions.get_mut(&origin).unwrap().pose.take(),
        Some(draft)
    );
    assert!(quality::current(&editor).is_some());
    slot::preview(&mut editor, &origin, &original, 0, true).unwrap();
    assert!(quality::current(&editor).is_none());
    repair::preview(&mut editor);
    assert!(!repair::active(&editor) && editor.mix.is_some());
    let kept = &editor.sessions[&origin];
    assert!(Arc::ptr_eq(&original, &kept.document) && kept.document.bone_locked(0));
    assert_eq!(kept.cursor, 0);
}
