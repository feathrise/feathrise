//! 两节骨链的数值性质与真实作者事务。锁脚和镜像都走编辑态、后台合并、撤销和 GLB 文件保存。

use super::{
    components::AnimationAction, control, data::{AnimationDocument, tests::{TemporaryDirectory, test_scene}},
    drive, editor_tests::{app_context, queue, run_until_idle}, kinematics,
    preview::{sampled_local, world_matrices}, resources::{AnimationEditorState, PendingAction, Session},
    types::{PoseDraft, PoseProperty},
};
use bevy::prelude::*;
use feathrise_editor_animation_model::host::AnimationHost;
use serde_json::json;

pub(super) fn legs() -> AnimationDocument {
    let mut document = test_scene(&json!({
        "asset":{"version":"2.0"},"scene":0,"scenes":[{"nodes":[0]}],
        "skins":[{"joints":[0,1,2,3,4,5,6],"skeleton":0}],
        "nodes":[
            {"name":"Hips","translation":[0.,2.,0.],"children":[1,4]},
            {"name":"LeftUpLeg","translation":[-0.25,0.,0.],"children":[2]},
            {"name":"LeftLeg","translation":[0.,-0.8,0.45],"children":[3]},
            {"name":"LeftFoot","translation":[0.,-0.8,-0.45]},
            {"name":"RightUpLeg","translation":[0.25,0.,0.],"children":[5]},
            {"name":"RightLeg","translation":[0.,-0.8,0.45],"children":[6]},
            {"name":"RightFoot","translation":[0.,-0.8,-0.45]}
        ]
    }));
    let mut clip = document.create_clip().unwrap();
    let hips = clip.channels.iter_mut().find(|c| c.node == 0 && c.path == "translation").unwrap();
    hips.insert_key(0.37, vec![0.11, 1.93, 0.02]).unwrap();
    hips.insert_key(1., vec![0.35, 2., 0.]).unwrap();
    document.clips.push(clip);
    document
}

fn world_at(document: &AnimationDocument, time: f32, node: usize) -> Mat4 {
    let local = sampled_local(&document.nodes, &document.clips[0].channels, time);
    world_matrices(&document.nodes, &local)[node]
}

#[test]
fn two_bone_in_instance_space_reaches_goal_and_limits_unreachable_targets() {
    let document = legs();
    let local = sampled_local(&document.nodes, &[], 0.);
    let instance = Mat4::from_scale_rotation_translation(Vec3::new(2., 1., 3.),
        Quat::from_rotation_y(0.7), Vec3::new(4., 5., 3.));
    let world: Vec<_> = world_matrices(&document.nodes, &local).into_iter().map(|m| instance * m).collect();
    let chain = kinematics::chain(&document, 3, &local, &world, instance).unwrap();
    let target = world[3].transform_point3(Vec3::ZERO) + Vec3::new(0.2, 0.3, 0.15);
    let ([a, b], clamped) = kinematics::solve(chain, target).unwrap();
    assert!(!clamped);
    assert_eq!((a.translation, b.translation), (local[1].translation, local[2].translation));
    let result = (chain.parent * a.to_matrix() * b.to_matrix()).transform_point3(local[3].translation);
    assert!(result.distance(target) < 1e-4, "{result} {target}");
    assert!(kinematics::solve(chain, Vec3::splat(100.)).unwrap().1);
    assert!(kinematics::chain(&document, 1, &local, &world, instance).is_err());
    assert!(kinematics::solve(chain, Vec3::NAN).is_err());
}

#[test]
fn mirrored_pair_reads_the_same_draft_and_restores_on_second_reflection() {
    let document = legs();
    let clip = &document.clips[0];
    let mut pose = sampled_local(&document.nodes, &clip.channels, 0.5);
    let mut draft = PoseDraft::default();
    pose[1].rotation = Quat::from_rotation_z(0.75);
    pose[4].rotation = Quat::from_rotation_x(-0.2);
    for i in [1, 4] { draft.set(i, pose[i], PoseProperty::Rotation); }
    let mirrored = kinematics::mirror(&document, clip, 0.5, Some(&draft)).unwrap();
    assert!(mirrored.get(1).unwrap().transform.rotation.abs_diff_eq(pose[4].rotation, 1e-5));
    assert!(mirrored.get(4).unwrap().transform.rotation.abs_diff_eq(Quat::from_rotation_z(-0.75), 1e-5));
    let twice = kinematics::mirror(&document, clip, 0.5, Some(&mirrored)).unwrap();
    for i in [0, 1, 4] { assert!(twice.get(i).unwrap().transform.to_matrix().abs_diff_eq(pose[i].to_matrix(), 1e-5)); }
}

#[test]
fn locking_remembers_the_interpolated_anchor_when_a_later_edit_changed_its_curve() {
    use super::types::FootAnchor;
    let anchor = FootAnchor { node: 3, time: 0.5, document: legs().into() };
    let fixed = world_at(&anchor.document, anchor.time, 3);
    let mut changed = (*anchor.document).clone();
    let hips = changed.clips[0].channels.iter_mut().find(|c| c.node == 0 && c.path == "translation").unwrap();
    hips.insert_key(1., vec![0.22, 1.93, 0.]).unwrap();
    assert!(!world_at(&changed, anchor.time, 3).abs_diff_eq(fixed, 1e-3));
    let keys = kinematics::lock(&changed, 0, &anchor, 1., 30).unwrap();
    for (time, draft) in keys {
        let mut local = sampled_local(&changed.nodes, &changed.clips[0].channels, time);
        for (node, value) in draft.iter() { local[node] = value.transform; }
        assert!(world_matrices(&changed.nodes, &local)[3].abs_diff_eq(fixed, 1e-5));
    }
    let hips = changed.clips[0].channels.iter_mut().find(|c| c.node == 0 && c.path == "translation").unwrap();
    hips.insert_key(1., vec![5., 1.93, 0.]).unwrap();
    assert!(kinematics::lock(&changed, 0, &anchor, 1., 30).is_err());
}

#[test]
fn hinge_limits_manual_pose_mirroring_and_rejects_an_unreachable_foot_lock() {
    use super::{data::JointLimit, resources::Edit, types::{Command, FootAnchor}};
    let mut doc = legs();
    let hinge = JointLimit { axis: 0, min: 10., max: 30. };
    let edit = Edit::JointLimit { node: 2, before: None, after: Some(hinge) };
    edit.apply(&mut doc, true).unwrap();
    let mut session = Session::new(doc);
    let pose = Transform::from_rotation(Quat::from_rotation_z(1.) * Quat::from_rotation_x(1.));
    assert!(session.set_pose(2, pose, PoseProperty::Rotation));
    let clamped = session.pose.as_ref().unwrap().get(2).unwrap().transform.rotation;
    assert!(clamped.abs_diff_eq(Quat::from_rotation_x(30_f32.to_radians()), 1e-5));
    let source = &session.document;
    let anchor = FootAnchor { node: 3, time: 0., document: source.clone() };
    let error = kinematics::lock(source, 0, &anchor, 1., 12).unwrap_err();
    assert!(error.contains("关节旋转限制"), "{error}");
    let mut opposite = PoseDraft::default();
    opposite.set(5, pose, PoseProperty::Rotation);
    let mirrored = super::editing::build(source, Command::MirrorPose {
        clip: 0, time: 0.5, draft: Some(opposite),
    }).unwrap();
    let mut changed = (**source).clone();
    mirrored.apply(&mut changed, true).unwrap();
    let keyed = sampled_local(&changed.nodes, &changed.clips[0].channels, 0.5);
    assert!(keyed[2].rotation.abs_diff_eq(clamped, 1e-5));
}

#[test]
fn limit_edits_preserve_joint_selection_and_only_key_on_request() {
    let fixture = TemporaryDirectory::new();
    // app_context 的活动资产和宿主选区指向此次独占目录下的同一名称。
    let path = fixture.0.join("animation-regression-alpha.glb");
    std::fs::write(&path, legs().encode().unwrap()).unwrap();
    let (mut app, _, _) = app_context();
    app.add_systems(Update, drive::drive);
    app.world_mut().resource_mut::<AnimationHost>().asset_root = fixture.0.clone();
    let mut state = app.world_mut().resource_mut::<AnimationEditorState>();
    state.active = Some(path.clone());
    state.sessions.insert(path.clone(), Session::new(AnimationDocument::load(&path).unwrap()));
    state.select_current_clip();
    state.select_pose_node(2);
    state.seek(0.5);
    let initial = state.document_snapshot().unwrap();
    control::action(&mut state, AnimationAction::ToggleJointLimit);
    control::action(&mut state, AnimationAction::Hinge(0));
    run_until_idle(&mut app);
    let mut state = app.world_mut().resource_mut::<AnimationEditorState>();
    let s = state.current().unwrap();
    assert_eq!((s.selected_node, s.position, s.cursor), (Some(2), 0.5, 1));
    assert_eq!(s.document.clips[0].channels, initial.clips[0].channels);
    control::action(&mut state, AnimationAction::KeyJointLimit);
    run_until_idle(&mut app);
    let current = |app: &App| app.world().resource::<AnimationEditorState>().document_snapshot().unwrap();
    assert_ne!(current(&app).clips[0].channels, initial.clips[0].channels);
    queue(&mut app, PendingAction::Undo);
    assert_eq!(current(&app).clips[0].channels, initial.clips[0].channels);
    queue(&mut app, PendingAction::Save);
    let saved = AnimationDocument::load(&path).unwrap();
    assert_eq!(saved.joint_limit(2).unwrap().axis, 0);
    queue(&mut app, PendingAction::Undo);
    assert!(current(&app).joint_limit(2).is_none());
    queue(&mut app, PendingAction::Redo);
    assert_eq!(current(&app).joint_limit(2), saved.joint_limit(2));
}

#[test]
fn lock_and_mirror_are_each_one_reversible_edit_and_survive_real_save() {
    let fixture = TemporaryDirectory::new();
    let path = fixture.0.join("animation-regression-alpha.glb");
    let original = legs().encode().unwrap();
    std::fs::write(&path, &original).unwrap();
    let (mut app, _, _) = app_context();
    app.add_systems(Update, drive::drive);
    app.world_mut().resource_mut::<AnimationHost>().asset_root = fixture.0.clone();
    let mut state = app.world_mut().resource_mut::<AnimationEditorState>();
    state.active = Some(path.clone());
    state.sessions.insert(path.clone(), Session::new(AnimationDocument::load(&path).unwrap()));
    state.select_current_clip();
    state.fps = 12;
    state.select_pose_node(3);
    control::action(&mut state, AnimationAction::LockFoot);
    assert_eq!(state.current().unwrap().foot_start.as_ref().map(|a| (a.node, a.time)), Some((3, 0.)));
    assert!(!state.current().unwrap().dirty());
    state.seek(1.);
    control::action(&mut state, AnimationAction::LockFoot);
    run_until_idle(&mut app);
    let current = |app: &App| app.world().resource::<AnimationEditorState>().document_snapshot().unwrap();
    let locked = current(&app);
    assert_eq!(app.world().resource::<AnimationEditorState>().current().unwrap().cursor, 1);
    let fixed = world_at(&locked, 0., 3);
    for time in (0..=12).map(|i| i as f32 / 12.).chain([0.37]) {
        assert!(world_at(&locked, time, 3).abs_diff_eq(fixed, 1e-4), "脚掌在 {time} 秒偏移");
    }
    queue(&mut app, PendingAction::Undo);
    assert!(!world_at(&current(&app), 1., 3).abs_diff_eq(fixed, 1e-3));
    queue(&mut app, PendingAction::Redo);
    assert!(world_at(&current(&app), 1., 3).abs_diff_eq(fixed, 1e-4));
    let mut state = app.world_mut().resource_mut::<AnimationEditorState>();
    state.seek(1.);
    control::action(&mut state, AnimationAction::MirrorPose);
    run_until_idle(&mut app);
    let mirrored = current(&app);
    assert_eq!(app.world().resource::<AnimationEditorState>().current().unwrap().cursor, 2);
    let goal = world_at(&mirrored, 1., 6);
    assert!(goal.transform_point3(Vec3::ZERO).distance(Vec3::new(0.25, 0.4, 0.)) < 1e-4);
    queue(&mut app, PendingAction::Undo);
    assert_eq!(current(&app).clips[0].channels, locked.clips[0].channels);
    queue(&mut app, PendingAction::Redo);
    assert_eq!(std::fs::read(&path).unwrap(), original);
    queue(&mut app, PendingAction::Save);
    assert!(!app.world().resource::<AnimationEditorState>().current().unwrap().dirty());
    let saved = AnimationDocument::load(&path).unwrap();
    assert!(world_at(&saved, 1., 6).abs_diff_eq(goal, 1e-4));
    assert!(world_at(&saved, 0.37, 3).abs_diff_eq(fixed, 1e-4));
}
