//! 同一份隔离 GLB 覆盖报告、单帧试看、显式确认、历史与真实文件重读。
use super::*;
use crate::{
    components::QualityAction,
    data::{AnimationEventMarker, BoneCollectionEdit, tests::{TemporaryDirectory, test_scene, with_bone_group}},
    drive,
    editor_tests::{app_context, queue, run_until_idle},
    preview::for_input_tests_at,
    quality,
    resources::{AnimationDocumentVersion, PendingAction, Session},
};
use bevy::prelude::{App, IntoScheduleConfigs, Update, default};
use feathrise_editor_animation_model::{
    host::AnimationHost, media::{AssetPreviewWorkspace, ExpandedAssetPreview},
};
use feathrise_editor_core::PresetWorkspaceTab;
use serde_json::json;

const FILE: &str = "animation-regression-alpha.glb";
const TIME: f32 = 0.241;

pub(crate) fn fixture() -> (App, TemporaryDirectory) {
    let directory = TemporaryDirectory::new();
    let path = directory.0.join(FILE);
    let skeleton = test_scene(&json!({
        "asset": {"version":"2.0"}, "nodes":[
            {"name":"骨架","children":[1],"extras":{"feathrise_joint":true}},
            {"name":"手腕","extras":{"feathrise_joint":true},"mesh":0}
        ],
        "meshes":[{"primitives":[{"attributes":{},"material":0}]}],"materials":[{},{}],
        "scenes":[{"nodes":[0]}]
    }));
    // 锁住父骨，检查修复手腕时仍可原样复制父骨上的轨道。
    let mut model = with_bone_group(&skeleton, &[0], BoneCollectionEdit::SetLocked { index: 0, locked: true });
    let mut clip = model.create_clip().unwrap();
    clip.name = "缩放异常".into();
    clip.events = vec![AnimationEventMarker {
        name: "握拳".into(), start: TIME, end: None, params: json!({ "side":"right" }),
    }].into();
    for track in clip.channels.iter_mut().filter(|c| c.node == 1) {
        match track.path.as_str() {
            "scale" => { track.insert_key(TIME, vec![24., 1.2, 1.]).unwrap(); }
            "translation" => { track.insert_key(TIME, vec![0.1, 0., 0.]).unwrap(); }
            _ => {}
        }
    }
    model.clips.push(clip);
    let mut normal = model.create_clip().unwrap();
    normal.name = "正常对照".into();
    model.clips.push(normal);
    std::fs::write(&path, model.encode().unwrap()).unwrap();

    let (mut app, _, _) = app_context();
    app.add_systems(Update, drive::drive);
    let mut host = app.world_mut().resource_mut::<AnimationHost>();
    host.asset_root = directory.0.clone();
    host.tab = PresetWorkspaceTab::AssetPreview;
    app.world_mut().resource_mut::<AssetPreviewWorkspace>().expanded = Some(ExpandedAssetPreview {
        id: 1, path: FILE.into(), return_tab: PresetWorkspaceTab::Scene,
        view: default(), image: default(), framed: false, target: default(), audio_position: 0.,
    });
    let mut state = app.world_mut().resource_mut::<AnimationEditorState>();
    state.active = Some(path.clone());
    state.sessions.insert(path.clone(), Session::new(AnimationDocument::load(&path).unwrap()));
    assert!(state.select_current_clip() && state.enter_animation_edit());
    (app, directory)
}

pub(crate) fn start_preview(app: &mut App) {
    let before = AnimationDocumentVersion::capture(app.world().resource::<AnimationEditorState>().current().unwrap());
    quality::start(&mut app.world_mut().resource_mut::<AnimationEditorState>());
    run_until_idle(app);
    let mut state = app.world_mut().resource_mut::<AnimationEditorState>();
    let report = state.quality.as_mut().unwrap();
    report.index = report.items.iter().position(|item| item.repair_key.is_some()).unwrap();
    quality::ui::operate(&mut state, QualityAction::Preview, None);
    assert!(active(&state) && !ready(&state) && !state.editable(), "{}", state.status);
    assert!(before.matches(state.current().unwrap()), "检查与预览须保留已有草稿和历史");
}

#[test]
fn published_preview_is_the_only_confirmable_pose_and_one_history_entry_survives_save() {
    let (mut app, directory) = fixture();
    app.add_systems(Update, crate::control::input.before(drive::drive));
    start_preview(&mut app);
    let original = {
        let mut state = app.world_mut().resource_mut::<AnimationEditorState>();
        let original = state.document_snapshot().unwrap();
        // 时间相同的旧姿势不能代替本次试看。这里通过原采样器验证回执，实际容器另由实窗验收。
        let old = for_input_tests_at(original.clone(), 0, TIME, None).published_pose.unwrap();
        published(&mut state, &old);
        confirm(&mut state);
        assert!(state.pending.is_none() && active(&state));
        let mut shown = for_input_tests_at(original.clone(), 0, TIME, draft(&state).cloned()).published_pose.unwrap();
        assert_eq!(shown.local[1].translation, old.local[1].translation);
        let fixed = shown.local[1].scale;
        assert_eq!(fixed, Vec3::new(1., 1.2, 1.));
        assert_eq!(old.local[1].scale, Vec3::new(24., 1.2, 1.));
        Arc::get_mut(&mut shown).unwrap().local[1].scale = old.local[1].scale;
        published(&mut state, &shown);
        assert!(!ready(&state), "同一份试看请求的实际缩放不符，不能确认");
        Arc::get_mut(&mut shown).unwrap().local[1].scale = fixed;
        published(&mut state, &shown);
        assert!(ready(&state));
        original
    };
    crate::clip_management::quality_tests::click(&mut app, QualityAction::Confirm);
    let state = app.world().resource::<AnimationEditorState>();
    assert!(!active(state));
    let session = state.current().unwrap();
    assert_eq!((session.clip, session.cursor), (2, 1), "{}", state.status);
    let repaired = &session.document.clips[2];
    let mut expected = original.clips[0].clone();
    expected.name = repaired.name.clone();
    expected.source_index = repaired.source_index;
    let scale = expected.channels.iter_mut().find(|c| c.node == 1 && c.path == "scale").unwrap();
    scale.keys[1].value[0] = 1.;
    assert_eq!(repaired, &expected, "修复只应改变异常轴，事件和其他通道必须保留");
    assert_eq!(&session.document.clips[..2], original.clips.as_slice());
    queue(&mut app, PendingAction::Undo);
    let session = app.world().resource::<AnimationEditorState>().current().unwrap();
    assert_eq!(session.cursor, 0);
    assert_eq!(session.document.clips, original.clips);
    queue(&mut app, PendingAction::Redo);
    queue(&mut app, PendingAction::Save);
    let state = app.world().resource::<AnimationEditorState>();
    let path = directory.0.join(FILE);
    assert!(state.project_save_receipt.as_ref().is_some_and(|(p, r)| p == &path && r.is_ok()), "{}", state.status);
    // 未插帧的材质行由作者会话补齐，不写入 GLB。用同一正式入口重开再逐轨比较。
    let saved = Session::new(AnimationDocument::load(&path).unwrap()).document;
    assert!(saved.bone_locked(0) && !saved.bone_locked(1));
    assert_eq!(saved.bone_collections(), original.bone_collections());
    assert_eq!(&saved.clips[..2], original.clips.as_slice());
    assert_eq!(saved.clips[2], expected);
}

#[test]
fn escape_on_the_request_frame_cancels_inspection_and_the_confirm_button_before_launch() {
    use bevy::prelude::{ButtonInput, KeyCode};
    let (mut app, _directory) = fixture();
    app.add_systems(Update, crate::control::input.before(drive::drive));
    let source = app.world().resource::<AnimationEditorState>().document_snapshot().unwrap();
    let mut keys = ButtonInput::default();
    keys.press(KeyCode::Escape);
    app.insert_resource(keys);
    quality::start(&mut app.world_mut().resource_mut::<AnimationEditorState>());
    app.update();
    let state = app.world().resource::<AnimationEditorState>();
    assert_eq!(state.status, "已取消动作检查");
    assert!(!state.busy() && state.rig_bake.is_none() && state.quality.is_none());

    app.world_mut().resource_mut::<ButtonInput<KeyCode>>().reset_all();
    start_preview(&mut app);
    let mut state = app.world_mut().resource_mut::<AnimationEditorState>();
    let shown = for_input_tests_at(source.clone(), 0, TIME, draft(&state).cloned()).published_pose.unwrap();
    published(&mut state, &shown);
    assert!(ready(&state));
    drop(state);
    app.world_mut().resource_mut::<ButtonInput<KeyCode>>().press(KeyCode::Escape);
    crate::clip_management::quality_tests::click(&mut app, QualityAction::Confirm);
    let state = app.world().resource::<AnimationEditorState>();
    let s = state.current().unwrap();
    assert_eq!(state.status, "已取消缩放修复");
    assert!(!active(state) && !state.busy() && state.rig_bake.is_none() && state.composition_ticket.is_none());
    assert!(Arc::ptr_eq(&source, &s.document) && !s.dirty() && s.history.is_empty() && s.cursor == 0);
}

#[test]
fn locking_after_cancel_rejects_late_preview_and_undo_only_reverts_the_collection() {
    let (mut app, directory) = fixture();
    let path = directory.0.join(FILE);
    let disk = std::fs::read(&path).unwrap();
    start_preview(&mut app);
    let mut state = app.world_mut().resource_mut::<AnimationEditorState>();
    let source = state.document_snapshot().unwrap();
    let late = for_input_tests_at(source.clone(), 0, TIME, draft(&state).cloned()).published_pose.unwrap();
    let (channel, key, _) = selected(&state).unwrap();
    // 试看期间连同源结构命令也不能写。取消后再锁住关节，之前的姿势回执不得恢复确认资格。
    let lock = |state: &mut AnimationEditorState| state.queue_structure_edit_from(&path, &source, |draft|
        draft.edit_bone_collection(BoneCollectionEdit::Add { index: 0, nodes: Arc::from([1]) }).map(drop));
    assert!(lock(&mut state).unwrap_err().contains("缩放修复"));
    assert!(active(&state) && !state.busy());
    cancel(&mut state);
    lock(&mut state).unwrap();
    drop(state);
    run_until_idle(&mut app);
    let mut state = app.world_mut().resource_mut::<AnimationEditorState>();
    published(&mut state, &late);
    confirm(&mut state);
    assert!(state.pending.is_none() && !active(&state) && quality::current(&state).is_none());
    let session = state.current().unwrap();
    assert!(session.document.bone_locked(1));
    assert!(repaired_copy(&session.document, 0, channel, key, &AtomicBool::new(false)).is_err());
    assert_eq!((session.cursor, session.history.len()), (1, 1));
    drop(state);
    for (action, locked) in [(PendingAction::Undo, false), (PendingAction::Redo, true)] {
        queue(&mut app, action);
        let state = app.world().resource::<AnimationEditorState>();
        let s = state.current().unwrap();
        assert_eq!(s.document.bone_locked(1), locked);
        assert_eq!(s.document.clips, source.clips);
        assert!(s.pose.is_none() && state.quality.is_none() && !ready(state));
    }
    assert_eq!(std::fs::read(path).unwrap(), disk);
}

#[test]
fn moving_a_fraction_of_a_frame_or_changing_source_revokes_confirmation_without_dirtying() {
    let (mut app, _directory) = fixture();
    start_preview(&mut app);
    let mut state = app.world_mut().resource_mut::<AnimationEditorState>();
    let source = state.document_snapshot().unwrap();
    let late = for_input_tests_at(source.clone(), 0, TIME, draft(&state).cloned()).published_pose.unwrap();
    state.seek(TIME.next_up());
    assert!(draft(&state).is_none());
    poll(&mut state);
    assert!(!active(&state));
    quality::ui::operate(&mut state, QualityAction::Preview, None);
    published(&mut state, &late);
    assert!(!ready(&state), "同一时间重新预览不能复用上一次发布");
    state.current_mut().unwrap().source_changed = true;
    state.status = "外部修改".into();
    poll(&mut state);
    assert!(!active(&state) && state.pending.is_none());
    assert_eq!(state.status, "外部修改");
    assert!(Arc::ptr_eq(&source, &state.document_snapshot().unwrap()));
    assert!(!state.current().unwrap().dirty());
}

#[test]
fn only_an_isolated_linear_scale_outlier_can_be_copied() {
    let (app, _directory) = fixture();
    let source = app.world().resource::<AnimationEditorState>().document_snapshot().unwrap();
    let (row, track) = source.clips[0].channels.iter().enumerate()
        .find(|(_, c)| c.node == 1 && c.path == "scale").unwrap();
    let mut track = track.clone();
    let rest = source.nodes[track.node].scale;
    assert!(repairable(&track, 1, rest));
    assert!(repaired_copy(&source, 0, row, 1, &AtomicBool::new(true)).is_err());
    let mut ambiguous = (*source).clone();
    ambiguous.clips[0].push_existing_channel(track.clone()).unwrap();
    assert!(repaired_copy(&ambiguous, 0, row, 1, &AtomicBool::new(false)).is_err());
    for invalid in [0, 2, usize::MAX] { assert!(!repairable(&track, invalid, rest)); }
    for mode in ["STEP", "CUBICSPLINE"] {
        track.interpolation = mode.into();
        assert!(!repairable(&track, 1, rest));
    }
    track.interpolation = "LINEAR".into();
    track.keys[2].value[0] = 1.01;
    assert!(!repairable(&track, 1, rest));
    track.keys[2].value[0] = 1.;
    for value in [0., -1.] {
        track.keys[1].value[0] = value;
        assert_eq!(replacement(&track, 1, rest), Some([1., 1.2, 1.]));
    }
    track.keys[1].value[0] = 1.25;
    assert!(!repairable(&track, 1, rest));
    track.keys[1].value[0] = f32::NAN;
    assert!(!repairable(&track, 1, rest));
    track.keys[0].value[0] = 100.;
    track.keys[1].value[0] = 1.;
    track.keys[2].value[0] = 100.;
    assert!(!repairable(&track, 1, rest), "不能把两侧的异常扩散到正常帧");
}
