//! 实际动画按钮和数值提交驱动原 GLB 单任务槽，检查控制器、表单回读、历史和独立烘焙动作。
use super::*;
use crate::{
    clip_management::Field,
    components::{AnimationAction, AnimationButton, AnimationNumericField},
    control, data::{AnimationDocument, tests::TemporaryDirectory}, drive,
    editor_tests::{app_context, commit_numeric_value, queue, run_until_idle},
    kinematics_tests::legs, preview::for_input_tests,
    resources::PendingAction, types::PoseProperty,
};
use bevy::prelude::{App, IntoScheduleConfigs, Transform, Update, default};
use feathrise_editor_animation_model::{
    assembly::SceneTimelineHost,
    host::AnimationHost, media::{AssetPreviewWorkspace, ExpandedAssetPreview},
};
use feathrise_editor_core::PresetWorkspaceTab;
use feathrise_editor_ui::EditorButtonClick;
use RigAction::*;

const FILE: &str = "animation-regression-alpha.glb";

fn fixture() -> (App, TemporaryDirectory) {
    fixture_with(legs())
}

fn fixture_with(source: AnimationDocument) -> (App, TemporaryDirectory) {
    let dir = TemporaryDirectory::new();
    let path = dir.0.join(FILE);
    std::fs::write(&path, source.encode().unwrap()).unwrap();
    let (mut app, _, _) = app_context();
    app.add_systems(Update, (control::input, drive::drive).chain());
    let mut host = app.world_mut().resource_mut::<AnimationHost>();
    host.asset_root = dir.0.clone();
    host.tab = PresetWorkspaceTab::AssetPreview;
    app.world_mut().resource_mut::<AssetPreviewWorkspace>().expanded = Some(ExpandedAssetPreview {
        id: 1, path: FILE.into(), return_tab: PresetWorkspaceTab::Scene, view: default(), image: default(),
        framed: false, target: default(), audio_position: 0.,
    });
    let mut state = app.world_mut().resource_mut::<AnimationEditorState>();
    state.active = Some(path.clone());
    state.sessions.insert(path.clone(), Session::new(AnimationDocument::load(&path).unwrap()));
    assert!(state.select_current_clip() && state.enter_animation_edit());
    state.select_pose_node(3);
    control::action(&mut state, AnimationAction::ToggleSkeletonTools);
    let runtime = for_input_tests(state.document_snapshot().unwrap());
    app.insert_resource(runtime);
    app.world_mut().spawn((Field::ControllerName, bevy::text::EditableText::new("Goal")));
    click(&mut app, Toggle);
    (app, dir)
}

fn editor(app: &App) -> &AnimationEditorState { app.world().resource::<AnimationEditorState>() }
fn session(app: &App) -> &Session { editor(app).current().unwrap() }
fn select(app: &mut App, node: usize) { app.world_mut().resource_mut::<AnimationEditorState>().select_pose_node(node); }

fn click(app: &mut App, action: RigAction) {
    press(app, AnimationAction::Rig(action));
}

fn press(app: &mut App, action: AnimationAction) {
    let binding = editor(app).revision();
    let button = app.world_mut().spawn((AnimationButton { action, binding },
        EditorButtonClick::triggered())).id();
    run_until_idle(app);
    app.world_mut().entity_mut(button).despawn();
}

#[test]
fn auto_lock_uses_current_stride_and_one_reversible_saved_clip_edit() {
    use feathrise_editor_animation_model::motion::{MotionKind, MotionRequest};
    use feathrise_editor_ui::localization::EditorLocale;
    let mut doc = crate::retarget::tests::test_rig(1., 0., 0.);
    let walk = crate::motion::generate(&doc, MotionRequest { only: Some(MotionKind::Walk), ..default() }).unwrap();
    walk.apply(&mut doc, true).unwrap();
    let (mut app, dir) = fixture_with(doc);
    let original = session(&app).document.clone();
    commit_numeric_value(&mut app, AnimationNumericField::FootStride, 0.5);
    assert_eq!(session(&app).foot_stride, Some(0.5));
    assert_eq!(session(&app).cursor, 0);
    press(&mut app, AnimationAction::AutoFootLock);
    let status = &editor(&app).status;
    assert!(status.contains("目标 0.5 米/步") && status.contains("接地"), "{status}");
    let english = EditorLocale::English.editor_notice(status);
    assert!(english.contains("Feet locked") && english.contains("Ctrl+Z to undo."), "{english}");
    let s = session(&app);
    assert_eq!((s.cursor, s.clip, s.document.clips.len(), s.selected_node), (1, 0, 1, Some(3)));
    let adjusted = s.document.clone();
    assert_ne!(adjusted.clips, original.clips);
    queue(&mut app, PendingAction::Undo);
    assert_eq!(session(&app).document.clips, original.clips);
    queue(&mut app, PendingAction::Redo);
    assert_eq!(session(&app).document.clips, adjusted.clips);
    queue(&mut app, PendingAction::Save);
    let saved = AnimationDocument::load(&dir.0.join(FILE)).unwrap();
    assert_eq!(saved.clips[0].channels, adjusted.clips[0].channels);
}

#[test]
fn auto_lock_defaults_to_measurement_and_escape_keeps_the_original_selection_and_history() {
    use bevy::prelude::{ButtonInput, KeyCode};
    let (mut app, _dir) = fixture();
    let original = session(&app).document.clone();
    commit_numeric_value(&mut app, AnimationNumericField::FootStride, 0.5);
    commit_numeric_value(&mut app, AnimationNumericField::FootStride, 0.);
    assert_eq!(session(&app).foot_stride, None);
    let binding = editor(&app).revision();
    let button = app.world_mut().spawn((AnimationButton { action: AnimationAction::AutoFootLock, binding },
        EditorButtonClick::triggered())).id();
    app.update();
    app.world_mut().entity_mut(button).despawn();
    assert!(editor(&app).rig_bake.is_some());
    let mut keys = ButtonInput::default();
    keys.press(KeyCode::Escape);
    app.insert_resource(keys);
    run_until_idle(&mut app);
    assert_eq!(editor(&app).status, "已取消自动锁脚");
    let s = session(&app);
    assert_eq!((s.cursor, s.selected_node), (0, Some(3)));
    assert!(std::sync::Arc::ptr_eq(&s.document, &original));
}

#[test]
fn rig_controller_constraint_navigation_and_bake_use_one_file_history() {
    let (mut app, dir) = fixture();
    let original = session(&app).document.clone();
    let controller = original.nodes.len();
    click(&mut app, Controller);
    let s = session(&app);
    assert_eq!(s.document.rig().controllers, vec![controller], "{}", editor(&app).status);
    assert_eq!(s.document.nodes[controller].name, "Goal");
    assert_eq!((s.selected_node, current(s).node), (Some(controller), Some(3)));
    for op in [SetTarget, Kind, Kind, Rotation, Scale, Add] { click(&mut app, op); }
    let first = RigConstraint { node: 3, target: controller, weight: 1., enabled: true,
        kind: RigKind::Copy { translation: true, rotation: false, scale: false } };
    assert_eq!(session(&app).document.rig().constraints, vec![first], "{}", editor(&app).status);
    assert!(Panel::open(editor(&app)).unwrap().enabled(Bake));
    select(&mut app, 6);
    for op in [SetNode, Add] { click(&mut app, op); }
    assert_eq!(current(session(&app)).index, Some(1), "{}", editor(&app).status);
    click(&mut app, Previous);
    commit_numeric_value(&mut app, AnimationNumericField::Rig(RigField::Weight), 0.25);
    assert_eq!(session(&app).cursor, 3, "只有明确添加或应用才写历史");
    assert!(!Panel::open(editor(&app)).unwrap().enabled(Bake));
    click(&mut app, Reset);
    assert_eq!(current(session(&app)).weight, 1.);
    commit_numeric_value(&mut app, AnimationNumericField::Rig(RigField::Weight), 0.25);
    for op in [Apply, Next, Remove] { click(&mut app, op); }
    let changed = RigConstraint { weight: 0.25, ..first };
    assert_eq!(session(&app).document.rig().constraints, vec![changed]);
    queue(&mut app, PendingAction::Undo);
    assert_eq!(session(&app).document.rig().constraints.len(), 2);
    queue(&mut app, PendingAction::Redo);
    click(&mut app, Bake);
    assert_eq!(session(&app).cursor, 6, "{}", editor(&app).status);
    assert!(session(&app).document.rig_is_baked(1));
    queue(&mut app, PendingAction::Save);
    let saved = AnimationDocument::load(&dir.0.join(FILE)).unwrap();
    assert_eq!(saved.rig().constraints, vec![changed]);
    assert_eq!(saved.clips[0], original.clips[0]);
    assert!(saved.rig_is_baked(1));
}

#[test]
fn body_colliders_share_the_rig_history_and_reload_the_selected_row() {
    let (mut app, dir) = fixture();
    let radius = AnimationNumericField::Rig(RigField::Radius);
    click(&mut app, Colliders);
    assert!(!Panel::open(editor(&app)).unwrap().visible(Bake));
    assert!(!Panel::open(editor(&app)).unwrap().enabled(Add));
    select(&mut app, 4);
    click(&mut app, SetNode);
    assert!(!Panel::open(editor(&app)).unwrap().enabled(SetTarget));
    commit_numeric_value(&mut app, radius, 0.125);
    select(&mut app, 5);
    click(&mut app, SetTarget);
    let capsule = BodyCollider { start: 4, end: Some(5), radius: 0.125 };
    assert_eq!(collider(session(&app)), Some(capsule));
    assert_eq!(session(&app).cursor, 0, "设端点和半径只改表单");
    click(&mut app, Add);
    assert_eq!(session(&app).document.rig().colliders, [capsule]);
    click(&mut app, ClearEnd);
    click(&mut app, Add);
    let sphere = BodyCollider { end: None, ..capsule };
    assert_eq!(session(&app).document.rig().colliders, [capsule, sphere]);
    assert_eq!(session(&app).rig_controls.collider_index, 1);
    click(&mut app, Previous);
    commit_numeric_value(&mut app, radius, 0.25);
    click(&mut app, Reset);
    assert_eq!(collider(session(&app)), Some(capsule));
    commit_numeric_value(&mut app, radius, 0.2);
    click(&mut app, Apply);
    let edited = BodyCollider { radius: 0.2, ..capsule };
    click(&mut app, Next);
    click(&mut app, Remove);
    assert_eq!(session(&app).cursor, 4);
    assert_eq!(collider(session(&app)), Some(edited));
    queue(&mut app, PendingAction::Undo);
    assert_eq!(session(&app).document.rig().colliders, [edited, sphere]);
    queue(&mut app, PendingAction::Redo);
    queue(&mut app, PendingAction::Save);
    let saved = AnimationDocument::load(&dir.0.join(FILE)).unwrap();
    assert_eq!(saved.rig().colliders, [edited]);
    assert!(saved.rig().constraints.is_empty());
}

#[test]
fn failed_body_edit_keeps_draft_and_does_not_advance_history() {
    let (mut app, _dir) = fixture();
    select(&mut app, 6);
    click(&mut app, SetTarget);
    for _ in 0..6 { click(&mut app, Kind); }
    click(&mut app, Add);
    assert!(matches!(current(session(&app)).kind, RigKind::Spring { .. }));
    let prior = session(&app).document.clone();
    click(&mut app, Colliders);
    select(&mut app, 3);
    click(&mut app, SetNode);
    click(&mut app, Add); // 受控弹簧自身不能反过来充当身体锚点。
    assert!(std::sync::Arc::ptr_eq(&prior, &session(&app).document));
    assert_eq!(session(&app).cursor, 1);
    assert_eq!(session(&app).rig_controls.collider_draft.unwrap().start, 3);
    select(&mut app, 4);
    click(&mut app, SetNode);
    let mut state = app.world_mut().resource_mut::<AnimationEditorState>();
    state.playing = true;
    numeric(&mut state, RigField::Radius, 0.4);
    assert!(!Panel::open(&state).unwrap().enabled(Add));
    state.playing = false;
    click(&mut app, Add);
    assert_eq!(session(&app).document.rig().colliders, [BodyCollider { start: 4, end: None, radius: 0.1 }]);
    click(&mut app, Colliders);
    let panel = Panel::open(editor(&app)).unwrap();
    assert!(panel.enabled(Bake));
    assert!(panel.value(RigField::Radius).is_none());
}

#[test]
fn switching_panels_keeps_unapplied_rows_until_explicit_reset() {
    let (mut app, _dir) = fixture();
    click(&mut app, Kind); // 新约束只有受控端，尚不能构造成 RigConstraint。
    click(&mut app, Colliders);
    click(&mut app, SetNode);
    let body = collider(session(&app)).unwrap();
    click(&mut app, Add);
    assert_eq!(session(&app).cursor, 0);
    assert_eq!(collider(session(&app)), Some(body));
    click(&mut app, Colliders);
    assert_eq!(current(session(&app)).kind, RigKind::Parent);
    click(&mut app, Reset);
    click(&mut app, Controller);
    assert_eq!(session(&app).cursor, 0);
    assert!(session(&app).document.rig().controllers.is_empty());
    click(&mut app, Colliders);
    assert_eq!(collider(session(&app)), Some(body));
    click(&mut app, Add);
    assert_eq!(session(&app).document.rig().colliders, [body]);
    commit_numeric_value(&mut app, AnimationNumericField::Rig(RigField::Radius), 0.2);
    click(&mut app, Colliders);
    select(&mut app, 3);
    click(&mut app, SetNode);
    select(&mut app, 6);
    click(&mut app, SetTarget);
    click(&mut app, Add);
    assert_eq!(session(&app).cursor, 1);
    click(&mut app, Colliders);
    assert_eq!(collider(session(&app)).unwrap().radius, 0.2);
    click(&mut app, Reset);
    assert_eq!(collider(session(&app)), Some(body));
    click(&mut app, Colliders);
    assert!(Panel::open(editor(&app)).unwrap().enabled(Add));
}

#[test]
fn escape_after_bake_dispatch_cannot_publish_the_result_or_consume_undo() {
    use bevy::prelude::{ButtonInput, KeyCode};
    let (mut app, _dir) = fixture();
    for op in [Controller, SetTarget, Kind, Kind, Add] { click(&mut app, op); }
    let original = session(&app).document.clone();
    let cursor = session(&app).cursor;
    let binding = editor(&app).revision();
    let button = app.world_mut().spawn((AnimationButton { action: AnimationAction::Rig(Bake), binding },
        EditorButtonClick::triggered())).id();
    app.update();
    app.world_mut().entity_mut(button).despawn();
    assert!(editor(&app).rig_bake.is_some());
    // 即使后台在相邻两帧之间算完，取消仍须阻止结果进入文档和历史。
    let mut keys = ButtonInput::default();
    keys.press(KeyCode::Escape);
    app.insert_resource(keys);
    run_until_idle(&mut app);
    assert_eq!(editor(&app).status, "已取消约束烘焙");
    assert_eq!(session(&app).cursor, cursor);
    assert!(std::sync::Arc::ptr_eq(&original, &session(&app).document));
    assert!(editor(&app).rig_bake.is_none() && editor(&app).composition_ticket.is_none());
    app.world_mut().resource_mut::<ButtonInput<KeyCode>>().reset_all();
    click(&mut app, Bake);
    assert!(session(&app).document.rig_is_baked(1));
}

#[test]
fn rig_fields_are_kind_specific_and_reject_temporary_pose_playback_and_background_input() {
    let (mut app, _dir) = fixture();
    select(&mut app, 6);
    click(&mut app, SetTarget);
    select(&mut app, 4);
    click(&mut app, SetPole);
    assert_eq!(current(session(&app)).kind, RigKind::TwoBoneIk { pole: Some(4) });
    click(&mut app, ClearPole);
    click(&mut app, Enabled);
    assert!(!current(session(&app)).enabled);
    for _ in 0..4 { click(&mut app, Kind); }
    commit_numeric_value(&mut app, AnimationNumericField::Rig(RigField::Length), 2.);
    assert_eq!(current(session(&app)).kind, RigKind::ChainIk { length: 2 });
    click(&mut app, Kind);
    click(&mut app, Axis);
    assert_eq!(current(session(&app)).kind, RigKind::Twist { length: 2, axis: Vec3::Z });
    click(&mut app, Kind);
    assert!(!Panel::open(editor(&app)).unwrap().visible(SetPole));
    for (field, value) in [(RigField::Stiffness, 60.), (RigField::Damping, 3.), (RigField::Length, 7.)] {
        commit_numeric_value(&mut app, AnimationNumericField::Rig(field), value);
    }
    assert_eq!(current(session(&app)).kind, RigKind::Spring { stiffness: 60., damping: 3. });
    let mut state = app.world_mut().resource_mut::<AnimationEditorState>();
    state.playing = true;
    numeric(&mut state, RigField::Weight, 0.5);
    assert!(!Panel::open(&state).unwrap().enabled(Add));
    state.playing = false;
    state.current_mut().unwrap().set_pose(4, Transform::from_xyz(1., 0., 0.), PoseProperty::Translation);
    assert!(!Panel::open(&state).unwrap().enabled(Add));
    assert!(state.revert_temporary_pose());
    assert_eq!(current(session(&app)).weight, 1.);
    app.insert_resource(SceneTimelineHost { open: true, editable: true, editing: true, ..default() });
    click(&mut app, Add);
    assert_eq!(session(&app).cursor, 0);
    let mut state = app.world_mut().resource_mut::<AnimationEditorState>();
    control::action(&mut state, AnimationAction::ToggleJointLimit);
    assert!(Panel::open(&state).is_none());
    control::action(&mut state, AnimationAction::Rig(Add));
    assert!(!state.busy());
}
