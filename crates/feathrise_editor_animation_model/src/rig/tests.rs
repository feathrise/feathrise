//! 约束求值只改变声明的通道，场景父空间、动画原姿势和失败时的弹簧历史都必须保留。
use super::*;
use crate::{
    data::{sampled_local, tests::test_scene, world_matrices_under},
    types::PoseProperty,
};
use serde_json::json;

mod collision;
mod secondary_scenarios;

fn skeleton() -> AnimationDocument {
    test_scene(&json!({
        "asset":{"version":"2.0"}, "scene":0, "scenes":[{"nodes":[0,5,6,7]}],
        "skins":[{"joints":[0,1,2,3,4], "skeleton":0}],
        "nodes":[
            {"name":"Root", "children":[1]}, {"name":"Shoulder","children":[2]},
            {"name":"Elbow","translation":[0,1,0],"children":[3]},
            {"name":"Hand","translation":[0,1,0],"children":[4]},
            {"name":"Finger","translation":[0,1,0]}, {"name":"Target"},
            {"name":"Pole","translation":[1,0,0]}, {"name":"Other","translation":[0,0,1]}
        ]
    }))
}

fn constraint(node: usize, kind: RigKind) -> RigConstraint {
    RigConstraint { node, target: 5, kind, weight: 1., enabled: true }
}

fn pose(document: &AnimationDocument) -> Vec<Transform> {
    sampled_local(&document.nodes, &[], 0.)
}

fn transformed_parent() -> Transform {
    Transform::from_xyz(4., 2., -3.).with_rotation(Quat::from_rotation_y(0.8)).with_scale(Vec3::new(1., 2., 3.))
}

fn apply(doc: &AnimationDocument, constraints: &[RigConstraint], base: &[Transform]) -> Vec<Transform> {
    let mut result = base.to_vec();
    solve(doc, constraints, &mut result, &mut RigState::default(), 0.).unwrap();
    result
}

#[test]
fn ik_follows_live_goal_and_pole_under_scaled_parent_and_blends_fk() {
    let doc = skeleton();
    let mut base = pose(&doc);
    base[0] = transformed_parent();
    base[3].rotation = Quat::from_rotation_z(0.31);
    let parent = base[0].to_matrix();
    let c = constraint(3, RigKind::TwoBoneIk { pole: Some(6) });
    assert_eq!(channels(&doc.nodes, &[c]).unwrap(), [(1, PoseProperty::Rotation), (2, PoseProperty::Rotation)]);
    for sign in [1., -1.] {
        base[5].translation = parent.transform_point3(Vec3::Y * (1.3 + sign * 0.2));
        base[6].translation = parent.transform_point3(sign * Vec3::X);
        let ik = apply(&doc, &[c], &base);
        let world = world_matrices_under(&doc.nodes, &ik, Mat4::IDENTITY);
        assert!(world[3].w_axis.truncate().abs_diff_eq(base[5].translation, 1e-5));
        assert!(parent.inverse().transform_point3(world[2].w_axis.truncate()).x * sign > 0.5);
        assert_eq!(ik[3..], base[3..]);
        let blend = apply(&doc, &[RigConstraint { weight: 0.5, ..c }], &base);
        assert!(blend[1].rotation.abs_diff_eq(base[1].rotation.slerp(ik[1].rotation, 0.5), 1e-5));
    }
    for off in [RigConstraint { enabled: false, ..c }, RigConstraint { weight: 0., ..c }] {
        assert_eq!(apply(&doc, &[off], &base), base);
        assert!(channels(&doc.nodes, &[off]).unwrap().is_empty());
    }
}

#[test]
fn multi_segment_ik_preserves_lengths_and_clamps_unreachable_goals() {
    let doc = skeleton();
    let mut base = pose(&doc);
    base[0] = transformed_parent();
    base[1].scale = Vec3::splat(1.5);
    let parent = base[0].to_matrix();
    for goal in [Vec3::Y * 2.8, Vec3::new(1., 0.4, -1.), Vec3::ZERO, Vec3::NEG_Y * 7.] {
        base[5].translation = parent.transform_point3(goal);
        let ik = apply(&doc, &[constraint(4, RigKind::ChainIk { length: 3 })], &base);
        let world = world_matrices_under(&doc.nodes, &ik, Mat4::IDENTITY);
        let end = parent.inverse().transform_point3(world[4].w_axis.truncate());
        assert!(end.abs_diff_eq(goal.clamp_length_max(4.5), 2e-4), "{goal} -> {end}");
        for i in 1..=4 {
            assert_eq!((ik[i].translation, ik[i].scale), (base[i].translation, base[i].scale));
        }
        assert_eq!(ik[4].rotation, base[4].rotation);
    }
}

#[test]
fn multi_segment_ik_does_not_change_bend_when_fk_already_reaches_target() {
    let doc = skeleton();
    let mut base = pose(&doc);
    base[2].rotation = Quat::from_rotation_x(0.7);
    base[3].rotation = Quat::from_rotation_x(-1.4);
    base[5].translation = world_matrices_under(&doc.nodes, &base, Mat4::IDENTITY)[4].w_axis.truncate();
    let solved = apply(&doc, &[constraint(4, RigKind::ChainIk { length: 3 })], &base);
    for i in 1..=3 {
        assert!(solved[i].rotation.abs_diff_eq(base[i].rotation, 1e-6));
    }
}

#[test]
fn graph_is_shared_within_a_stream_and_resets_for_another_skeleton_or_constraint() {
    let doc = skeleton();
    let mut base = pose(&doc);
    let mut state = RigState::default();
    let c = constraint(1, RigKind::Spring { stiffness: 100., damping: 16. });
    solve(&doc, &[c], &mut base, &mut state, 0.).unwrap();
    let first = state.clone();
    assert!(Arc::ptr_eq(&first.history, &state.history));
    base[5].translation = Vec3::X;
    solve(&doc, &[c], &mut base, &mut state, 0.01).unwrap();
    assert!(Arc::ptr_eq(first.plan.as_ref().unwrap(), state.plan.as_ref().unwrap()));
    assert!(base[1].translation.x > 0. && base[1].translation.x < 1.);
    let other = skeleton();
    solve(&other, &[c], &mut base, &mut state, 0.01).unwrap();
    assert!(!Arc::ptr_eq(first.plan.as_ref().unwrap(), state.plan.as_ref().unwrap()));
    assert_eq!(base[1].translation, Vec3::X);
    let changed = RigConstraint { target: 7, ..c };
    solve(&other, &[changed], &mut base, &mut state, 0.01).unwrap();
    assert_eq!(base[1].translation, Vec3::Z);
}

#[test]
fn parent_keeps_offset_and_copy_orders_dependencies_without_touching_unchecked_channels() {
    let doc = skeleton();
    let mut base = pose(&doc);
    base[5] =
        Transform::from_xyz(2., 4., 1.).with_rotation(Quat::from_rotation_y(0.8)).with_scale(Vec3::splat(2.));
    base[0].rotation = Quat::from_rotation_z(0.4);
    base[2].rotation = Quat::from_rotation_x(0.3);
    let follow = constraint(7, RigKind::Parent);
    let copy = RigConstraint {
        target: 7,
        ..constraint(2, RigKind::Copy { translation: true, rotation: false, scale: true })
    };
    let solved = apply(&doc, &[copy, follow], &base);
    let world = world_matrices_under(&doc.nodes, &solved, Mat4::IDENTITY);
    let expected = base[5].transform_point(base[7].translation);
    assert!(world[2].w_axis.truncate().abs_diff_eq(expected, 1e-5));
    assert_eq!(solved[2].rotation, base[2].rotation);
    assert!(solved[2].scale.abs_diff_eq(Vec3::splat(2.), 1e-5));
    assert!(solved[7].rotation.abs_diff_eq(base[5].rotation, 1e-5));
    let rotate = constraint(2, RigKind::Copy { translation: false, rotation: true, scale: false });
    let rotated = apply(&doc, &[rotate], &base);
    assert!((base[0].rotation * rotated[2].rotation).abs_diff_eq(base[5].rotation, 1e-5));
    assert_eq!(rotated[2].translation, base[2].translation);
    assert_eq!(channels(&doc.nodes, &[rotate, rotate]).unwrap(), [(2, PoseProperty::Rotation)]);
}

#[test]
fn aim_obeys_local_limits_and_twist_distributes_short_arc_while_preserving_swing() {
    let mut doc = skeleton();
    let mut base = pose(&doc);
    base[0] = transformed_parent();
    base[5].translation = base[0].transform_point(Vec3::Y);
    let aim = constraint(1, RigKind::Aim { axis: Vec3::X });
    let aligned = apply(&doc, &[aim], &base);
    assert!((aligned[1].rotation * Vec3::X).abs_diff_eq(Vec3::Y, 1e-5));
    doc.set_joint_limit(1, None, Some(JointLimit { axis: 2, min: -10., max: 30. })).unwrap();
    let limited = apply(&doc, &[aim], &base);
    assert!(limited[1].rotation.abs_diff_eq(Quat::from_rotation_z(30_f32.to_radians()), 1e-5));

    let twist = constraint(4, RigKind::Twist { length: 3, axis: Vec3::Y });
    base[2].rotation = Quat::from_rotation_x(0.45) * Quat::from_rotation_y(-0.28);
    base[5].rotation = -Quat::from_rotation_y(1.2);
    let result = apply(&doc, &[twist], &base);
    let share = Quat::from_rotation_y(0.4);
    assert!(result[2].rotation.abs_diff_eq(Quat::from_rotation_x(0.45) * share, 1e-5));
    for t in &result[3..=4] {
        assert!(t.rotation.abs_diff_eq(share, 1e-5));
    }
    assert_eq!(result[1], base[1]);
}

#[test]
fn spring_is_stable_across_time_steps_resets_on_seek_and_rolls_back_failed_frames() {
    let doc = skeleton();
    let mut base = pose(&doc);
    base[0] = transformed_parent();
    for damping in [0., 16., 20., 50.] {
        let spring = constraint(1, RigKind::Spring { stiffness: 100., damping });
        let mut state = RigState::default();
        base[5].translation = Vec3::ZERO;
        solve(&doc, &[spring], &mut base.clone(), &mut state, 0.).unwrap();
        base[5].translation = Vec3::Y * 3.;
        let mut once = state.clone();
        let mut result = base.clone();
        solve(&doc, &[spring], &mut result, &mut once, 0.1).unwrap();
        let y = base[0].transform_point(result[1].translation).y;
        assert!(y > 0. && y < 3.);
        let mut repeat = base.clone();
        for _ in 0..5 {
            repeat.clone_from(&base);
            solve(&doc, &[spring], &mut repeat, &mut state, 0.02).unwrap();
        }
        assert!(result[1].translation.abs_diff_eq(repeat[1].translation, 1e-5));
        // 先成功求解弹簧，再让后续朝向失败。本帧的几何和速度均不能泄漏。
        let bad = constraint(2, RigKind::Aim { axis: Vec3::X });
        let mut failed = base.clone();
        failed[2].scale = Vec3::ZERO;
        let mut exact = failed.clone();
        solve(&doc, &[spring], &mut exact, &mut once.clone(), 0.05).unwrap();
        let before = failed.clone();
        assert!(solve(&doc, &[spring, bad], &mut failed, &mut once, 0.05).is_err());
        assert_eq!(failed, before);
        solve(&doc, &[spring], &mut failed, &mut once, 0.05).unwrap();
        assert_eq!(failed[1], exact[1]);
        solve(&doc, &[spring], &mut failed, &mut once, 0.).unwrap();
        assert!(base[0].transform_point(failed[1].translation).abs_diff_eq(base[5].translation, 1e-5));
    }
}

#[test]
fn invalid_parameters_and_feedback_through_ancestors_or_poles_are_rejected() {
    let nodes = skeleton().nodes;
    for c in [
        constraint(1, RigKind::Twist { length: 0, axis: Vec3::Y }),
        constraint(1, RigKind::Aim { axis: Vec3::ZERO }),
        constraint(1, RigKind::Copy { translation: false, rotation: false, scale: false }),
        constraint(1, RigKind::Spring { stiffness: 1., damping: -1. }),
        constraint(1, RigKind::ChainIk { length: usize::MAX }),
        constraint(3, RigKind::TwoBoneIk { pole: Some(4) }),
        RigConstraint { target: 4, ..constraint(1, RigKind::Parent) },
    ] {
        assert!(validate(&nodes, &[c]).is_err(), "{c:?}");
    }
    assert!(
        validate(
            &nodes,
            &[constraint(1, RigKind::Parent), RigConstraint { target: 3, ..constraint(5, RigKind::Parent) }]
        )
        .is_err()
    );
}

#[test]
fn enabled_zero_weight_rows_validate_live_edges_but_bake_no_keys() {
    let doc = skeleton();
    let aim = RigConstraint { weight: 0., ..constraint(1, RigKind::Aim { axis: Vec3::X }) };
    // 后代反向驱动父级，即使起始权重为零也不能写入一份运行时无法加载的配方。
    let feedback = RigConstraint { target: 4, ..aim };
    assert!(validate(&doc.nodes, &[feedback]).unwrap_err().contains("循环"));
    validate(&doc.nodes, &[RigConstraint { enabled: false, ..feedback }]).unwrap();
    let spring = constraint(5, RigKind::Spring { stiffness: 80., damping: 8. });
    let spring = RigConstraint { target: 7, ..spring };
    assert!(validate(&doc.nodes, &[spring, aim]).unwrap_err().contains("弹簧"));

    validate(&doc.nodes, &[aim]).unwrap();
    assert!(channels(&doc.nodes, &[aim]).unwrap().is_empty());
    let mut fk = pose(&doc);
    fk[5].translation = Vec3::Y;
    let mut local = fk.clone();
    let mut state = RigState::default();
    solve(&doc, &[aim], &mut local, &mut state, 0.).unwrap();
    assert_eq!(local, fk);
    let plan = state.plan.clone().unwrap();
    assert!(plan.required().any(|i| i == 5));
    solve(&doc, &[RigConstraint { weight: 1., ..aim }], &mut local, &mut state, 0.1).unwrap();
    assert!(Arc::ptr_eq(&plan, state.plan.as_ref().unwrap()));
    assert!((local[1].rotation * Vec3::X).abs_diff_eq(Vec3::Y, 1e-5));
}
