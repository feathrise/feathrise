//! 使用原有姿势求解入口核对约束排序、历史回滚、混合与重置。仅身体碰撞体使用新增配方字段。
use super::*;
use crate::data::{BodyCollider, RigEdit};

fn with_body() -> AnimationDocument {
    skeleton().edit_structure(|draft| draft.edit_rig(RigEdit::AddCollider(
        BodyCollider { start: 7, end: None, radius: 1. },
    )).map(drop)).unwrap()
}

fn spring() -> RigConstraint {
    constraint(1, RigKind::Spring { stiffness: 100., damping: 16. })
}

#[test]
fn body_reads_constrained_nodes_and_spring_finishes_after_same_node_copy() {
    let doc = with_body();
    let mut base = pose(&doc);
    base[6].translation = Vec3::X * 3.;
    base[5].translation = Vec3::X * 3.25;
    let copy = |node, target| RigConstraint { target, ..constraint(node,
        RigKind::Copy { translation: true, rotation: false, scale: false }) };
    let ops = [spring(), copy(7, 6), copy(1, 7)];
    let result = apply(&doc, &ops, &base);
    assert_eq!(result[7].translation, base[6].translation);
    assert_eq!(result[1].translation, Vec3::X * 4.);
    // 无碰撞时仍沿用 P16 的阶段检查，主骨不能在弹簧之后依赖它的结果。
    assert!(validate(&doc.nodes, &ops).unwrap_err().contains("弹簧"));
    validate_with_colliders(&doc.nodes, &ops, &doc.rig().colliders).unwrap();
    let inputs = |focus| dependencies_with_colliders(&doc.nodes, &ops, &doc.rig().colliders, Some(focus)).unwrap();
    assert!(inputs(1).is_superset(&[0, 1, 5, 6, 7].into_iter().collect()));
    assert_eq!(inputs(5), [5].into_iter().collect());
}

#[test]
fn collider_cycles_are_rejected_even_through_an_auxiliary_parent() {
    let doc = skeleton();
    let shape = BodyCollider { start: 7, end: Some(4), radius: 0.2 };
    let c = spring();
    assert!(validate_with_colliders(&doc.nodes, &[c], &[shape]).unwrap_err().contains("弹簧"));
    // 这一行仍能从 FK 渐入弹簧，必须在保存与绑定时一致拒绝。真正停用才移除依赖边。
    let zero = RigConstraint { weight: 0., ..c };
    assert!(validate_with_colliders(&doc.nodes, &[zero], &[shape]).is_err());
    let cycle = doc.edit_structure(|draft| draft.edit_rig(RigEdit::AddCollider(shape)).map(drop)).unwrap();
    let mut saved = cycle.source_structure().clone();
    let before = saved.encode().unwrap();
    assert!(saved.edit_rig(RigEdit::Add(zero)).is_err());
    assert_eq!(saved.encode().unwrap(), before);
    let disabled = RigConstraint { enabled: false, ..c };
    assert!(validate_with_colliders(&doc.nodes, &[disabled], &[shape]).is_ok());
    assert_eq!(apply(&with_body(), &[zero], &pose(&doc)), pose(&doc));
    assert!(channels_with_colliders(&doc.nodes, &[zero], &[shape]).unwrap().is_empty());
}

#[test]
fn displayed_blend_is_outside_but_does_not_inject_a_contact_into_free_motion() {
    let (body, free) = (with_body(), skeleton());
    let mut input = pose(&body);
    input[7].translation = Vec3::ZERO;
    input[1].translation = Vec3::NEG_X * 1.9;
    let c = RigConstraint { weight: 0.5, ..spring() };
    let (mut a, mut b) = (RigState::default(), RigState::default());
    for (step, target) in [2., 1., 1.].into_iter().enumerate() {
        input[5].translation = Vec3::X * target;
        if step == 2 { input[1].translation = Vec3::X * 2.; }
        let (mut visible, mut control) = (input.clone(), input.clone());
        let dt = if step == 0 { 0. } else { 0.02 };
        solve(&body, &[c], &mut visible, &mut a, dt).unwrap();
        solve(&free, &[c], &mut control, &mut b, dt).unwrap();
        if step < 2 {
            assert_eq!(visible[1].translation, Vec3::X);
            assert!(control[1].translation.x < 0.1);
        } else {
            assert!(visible[1].translation.abs_diff_eq(control[1].translation, 1e-6));
        }
    }
}

#[test]
fn invalid_body_rolls_back_pose_and_state_then_seek_and_source_change_reset_both_histories() {
    let doc = with_body();
    let mut state = RigState::default();
    let mut base = pose(&doc);
    base[7].translation = Vec3::ZERO;
    base[5].translation = -Vec3::X;
    solve(&doc, &[spring()], &mut base.clone(), &mut state, 0.).unwrap();
    let old = state.clone();
    let mut bad = base.clone();
    bad[7].translation.x = f32::INFINITY;
    let original = bad.clone();
    assert!(solve(&doc, &[spring()], &mut bad, &mut state, 0.02).is_err());
    assert_eq!(bad, original);
    assert!(Arc::ptr_eq(&state.history, &old.history));

    // 目标在新球心。首帧只使用当帧 FK 选择一侧，下一帧不能因历史上的大位移继续飞出。
    base[7].translation = Vec3::X * 40.;
    base[5].translation = base[7].translation;
    base[1].translation = base[7].translation + Vec3::Z;
    let other = with_body();
    for (source, first_dt) in [(&doc, 0.), (&other, 0.02)] {
        let mut branch = old.clone();
        for dt in [first_dt, 0.02] {
            let mut input = base.clone();
            solve(source, &[spring()], &mut input, &mut branch, dt).unwrap();
            assert!(input[1].translation.abs_diff_eq(base[1].translation, 1e-5));
        }
    }
}

#[test]
fn paused_preview_reuses_velocity_while_scrubbing_resets_the_spring() {
    let doc = with_body();
    let sample = |state: &mut RigState, goal: f32, clock| {
        let mut p = pose(&doc);
        p[5].translation = Vec3::X * goal;
        solve_with_clock(&doc, &[spring()], &mut p, state, clock, None).unwrap();
        p[1].translation
    };
    let mut state = RigState::default();
    let advance = Clock::Advance(1. / 60.);
    sample(&mut state, 2., Clock::Reset);
    let moving = sample(&mut state, 4., advance);
    assert!(moving.x > 2. && moving.x < 4.);
    let mut control = state.clone();
    let expected = sample(&mut control, 4., advance);
    for _ in 0..2 { assert_eq!(sample(&mut state, 4., Clock::Paused), moving); }
    assert_eq!(sample(&mut state, 4., advance), expected);
    assert_eq!(sample(&mut state, 4., Clock::Reset), Vec3::X * 4.);
    assert_eq!(sample(&mut state, 4., advance), Vec3::X * 4.);
}
