//! 使用现有蒙皮骨架、步态生成器、映射和原动作烘焙入口，重新采样最终的可编辑曲线。
use super::*;
use crate::{
    data::{Keyframe, tests::test_scene},
    resources::{AnimationDocumentVersion, Session},
    root_motion,
};
use feathrise_editor_animation_model::motion::MotionKind;
use serde_json::json;

fn character(target: bool, locked: bool) -> AnimationDocument {
    test_scene(&fixture::character(target, locked))
}

fn gait(kind: MotionKind, moving: bool) -> AnimationDocument {
    let mut source = character(false, false);
    fixture::gait(&mut source, kind, moving).unwrap();
    source
}

fn compare(
    source: &AnimationDocument,
    target: &AnimationDocument,
    mode: &ContactRequest,
) -> PreparedMotion {
    root_motion::prepare_trial(source, target, 0, 60., Some(mode), &AtomicBool::new(false)).unwrap()
}

#[test]
fn walk_and_run_change_body_proportions_and_recover_both_supports() {
    let target = character(true, false);
    for (kind, moving) in [(MotionKind::Walk, false), (MotionKind::Run, true)] {
        let source = gait(kind, moving);
        let original = source.clips[0].clone();
        let trial = compare(&source, &target, &ContactRequest::Feet);
        let view = trial.comparison.as_ref().unwrap();
        let fixed = &view.corrected;
        let travel = if moving { 1.90 } else { 1.0 } * (0.94 / 0.84);
        let duration = original.duration();
        let expected = if moving { Vec3::Z * travel } else { Vec3::ZERO };
        assert!(
            trial
                .sample_at(duration)
                .unwrap()
                .translation
                .abs_diff_eq(expected, 2e-4)
        );
        assert!(!fixed.channels.iter().any(|c| matches!(c.node, 19 | 20)));
        assert_eq!(fixed.events, original.events);
        for (peak, (foot, offset)) in view
            .report
            .slip
            .unwrap()
            .into_iter()
            .zip([(12, 0.), (15, 0.5)])
        {
            assert!(
                peak.before > 0.01 && peak.after < peak.before,
                "{kind:?} {peak:?}"
            );
            let ground = |phase: f32| {
                let t = offset + phase;
                let pose = frame(&target, fixed, t * duration);
                let knee = foot - 1;
                assert!((pose.position(knee).distance(pose.position(foot)) - 0.46).abs() < 1e-4);
                pose.position(foot)
                    + if moving {
                        Vec3::ZERO
                    } else {
                        Vec3::Z * travel * t
                    }
            };
            let (a, b) = (ground(0.10), ground(0.25));
            assert!(
                a.distance(b) < 0.005 && (a.y - 0.16).abs() < 0.005,
                "{kind:?} {a:?} {b:?}"
            );
        }
        assert_eq!(source.clips[0], original);
        assert!(target.clips.is_empty());
    }
}

#[test]
fn millimetre_loop_error_does_not_replace_the_measured_stride_or_its_direction() {
    let target = character(true, false);
    for axis in [0, 2] {
        let mut source = gait(MotionKind::Walk, false);
        fixture::loop_residual(&mut source, axis).unwrap();
        let trial = compare(&source, &target, &ContactRequest::Feet);
        let view = trial.comparison.as_ref().unwrap();
        let distance = 0.94 / 0.84;
        let end = trial.samples.last().unwrap();
        assert!((end.translation[axis] + 0.001 * distance).abs() < 2e-5);
        for (side, foot) in [12, 15].into_iter().enumerate() {
            let ground = |phase: f32| {
                let phase = phase + side as f32 * 0.5;
                frame(&target, &view.corrected, phase * end.time).position(foot)
                    + Vec3::Z * distance * phase
            };
            assert!(ground(0.10).distance(ground(0.25)) < 0.005);
            let peak = view.report.slip.unwrap()[side];
            assert!(peak.after < peak.before, "{axis}/{side}: {peak:?}");
        }
    }
}

#[test]
fn real_diagonal_travel_keeps_its_lateral_component() {
    let mut source = gait(MotionKind::Walk, false);
    let duration = source.clips[0].duration();
    let hips = source.clips[0]
        .channels
        .iter_mut()
        .find(|c| c.node == 1 && c.path == "translation")
        .unwrap();
    for key in &mut hips.keys {
        key.value[0] -= 12. * key.time / duration;
        key.value[2] += 96. * key.time / duration;
    }
    let target = character(true, false);
    let trial = compare(&source, &target, &ContactRequest::Feet);
    let end = trial.samples.last().unwrap().translation;
    assert!(end.abs_diff_eq(Vec3::new(-0.12, 0., 0.96) * (0.94 / 0.84), 2e-4));
    let corrected = &trial.comparison.as_ref().unwrap().corrected;
    // 已有根轨时直接用模型空间脚位检查支撑，不能另加一次向前的步幅。
    let foot = |phase: f32| frame(&target, corrected, phase * duration).position(12);
    assert!(foot(0.10).distance(foot(0.25)) < 0.005);
}

#[test]
fn support_crossing_the_seam_uses_one_continuous_ground_anchor() {
    let mut source = gait(MotionKind::Walk, false);
    // Walk 周期一秒，挪动四分之一圈后，左脚支撑区间为 [0.75, 1.25]。
    for track in &mut source.clips[0].channels {
        track.keys.pop();
        for key in &mut track.keys {
            key.time = (key.time - 0.25).rem_euclid(1.);
        }
        track.keys.sort_by(|a, b| a.time.total_cmp(&b.time));
        let mut last = track.keys[0].clone();
        assert_eq!(last.time, 0.);
        last.time = 1.;
        track.keys.push(last);
    }
    let target = character(true, false);
    let trial = compare(&source, &target, &ContactRequest::Feet);
    let view = trial.comparison.as_ref().unwrap();
    let foot = |phase: f32| {
        frame(&target, &view.corrected, phase.fract()).position(12)
            + Vec3::Z * (0.94 / 0.84) * phase
    };
    assert!(foot(0.875).distance(foot(1.125)) < 0.005);
    let left = view.report.slip.unwrap()[0];
    assert!(left.after < left.before && left.after < 0.01, "{left:?}");
}

fn sword_action() -> AnimationDocument {
    let mut source = character(false, false);
    fixture::sword_action(&mut source).unwrap();
    source
}

pub(crate) fn sword(offset: Option<f32>) -> AnimationDocument {
    test_scene(&fixture::weapon(offset))
}

fn request(offset: Option<f32>) -> ContactRequest {
    let weapon = Session::new(sword(offset));
    ContactRequest::Sword {
        path: "握把.glb".into(),
        grip_node: 1,
        version: AnimationDocumentVersion::capture(&weapon),
        document: weapon.document.clone(),
    }
}

#[test]
fn author_selection_cannot_silently_change_to_another_scenes_grip() {
    let mut mode = request(Some(0.25));
    let ContactRequest::Sword { grip_node, .. } = &mut mode else {
        unreachable!()
    };
    *grip_node = 5;
    let err = root_motion::prepare_trial(
        &sword_action(),
        &character(true, false),
        0,
        30.,
        Some(&mode),
        &AtomicBool::new(false),
    )
    .unwrap_err();
    assert!(
        err.contains("Scene0") && err.contains("Socket_Grip"),
        "{err}"
    );
}

#[test]
fn morph_only_clip_cannot_create_a_static_sword_pose() {
    let mut scene = character(false, false).source_structure().json().clone();
    scene["meshes"][0]["primitives"][0]["targets"] = json!([{"POSITION":0}]);
    scene["meshes"][0]["weights"] = json!([0.]);
    let mut source = test_scene(&scene);
    let mut clip = source.new_imported_clip("只有形态");
    let keys = [0., 1.].map(|time| Keyframe {
        time,
        value: vec![time],
        in_tangent: vec![],
        out_tangent: vec![],
    });
    clip.push_transform_channel(16, &source.nodes[16].name, "weights", keys.into())
        .unwrap();
    source.clips.push(clip.clone());
    let target = character(true, false);
    let sword = request(Some(0.25));
    for destination in [&target, &source] {
        let error = root_motion::prepare_trial(
            &source,
            destination,
            0,
            30.,
            Some(&sword),
            &AtomicBool::new(false),
        )
        .unwrap_err();
        assert!(error.contains("没有可重定向的骨骼旋转"), "{error}");
    }
    assert_eq!(source.clips, [clip]);
    assert!(target.clips.is_empty());
}

#[test]
fn sword_uses_the_actual_projected_grip_and_outputs_measured_errors() {
    let source = sword_action();
    assert!(
        root_motion::prepare(
            &source,
            &character(true, false),
            0,
            60.,
            &AtomicBool::new(false)
        )
        .is_err()
    );
    for locked in [false, true] {
        let target = character(true, locked);
        let trial = compare(&source, &target, &request(Some(0.25)));
        let view = trial.comparison.as_ref().unwrap();
        assert!(view.report.slip.is_none());
        assert!(view.corrected.channels.iter().all(|c| c.node != 20));
        let wrist = view
            .corrected
            .channels
            .iter()
            .find(|c| c.node == 9)
            .unwrap();
        assert!(wrist.keys.iter().any(|k| k.time == 0.375_f32.next_down()));
        let mut measured = Deviation::default();
        let mut primary = Deviation::default();
        for key in &wrist.keys {
            let original = frame(&source, &source.clips[0], key.time);
            let desired = Quat::from_rotation_y(-0.8)
                * (original.position(17) - original.position(1))
                * (0.94 / 0.84);
            let before = frame(&target, &trial.moving, key.time);
            let after = frame(&target, &view.corrected, key.time);
            let distance = |pose: &RestFrame| {
                pose.position(18)
                    .distance(pose.world[17].transform_point3(Vec3::X * 0.25))
            };
            let to_goal = |pose: &RestFrame| pose.position(17).distance(pose.position(1) + desired);
            measured.observe(distance(&before), distance(&after));
            primary.observe(to_goal(&before), to_goal(&after));
            assert!(
                rotation_of(after.world[17])
                    .unwrap()
                    .dot(Quat::IDENTITY)
                    .abs()
                    > 1. - 1e-5
            );
        }
        let report = &view.report;
        let secondary = report.secondary.unwrap();
        let main = report.primary.unwrap();
        for (got, expected) in [(secondary, measured), (main, primary)] {
            assert!((got.before - expected.before).abs() < 2e-5);
            assert!((got.after - expected.after).abs() < 2e-5);
        }
        assert!(secondary.after < 0.001 && secondary.after < secondary.before);
        if locked {
            assert!(
                report
                    .misses
                    .iter()
                    .any(|m| m.node == 17 && m.limited && m.residual > 0.01)
            );
        } else {
            assert!(main.after < 0.001 && main.after < main.before);
        }
    }
}

#[test]
fn moving_sword_compares_each_palm_relative_to_its_own_hips() {
    let mut source = gait(MotionKind::Walk, false);
    for arm in &sword_action().clips[0].channels {
        // 走路生成器只摆上臂、前臂。剑招还要写入手腕，按原通道追加规则保留编号。
        let clip = &mut source.clips[0];
        if let Some(track) = clip
            .channels
            .iter_mut()
            .find(|c| c.node == arm.node && c.path == arm.path)
        {
            track.keys.clone_from(&arm.keys);
            track.interpolation.clone_from(&arm.interpolation);
        } else {
            clip.push_existing_channel(arm.clone()).unwrap();
        }
    }
    let target = character(true, false);
    let trial = compare(&source, &target, &request(Some(0.25)));
    let view = trial.comparison.as_ref().unwrap();
    assert!(view.report.slip.is_some());
    let mut peak = Deviation::default();
    let mut lift = 0_f32;
    for key in &view.corrected.channels.last().unwrap().keys {
        let original = frame(&source, &source.clips[0], key.time);
        let offset = Quat::from_rotation_y(-0.8)
            * (original.position(17) - original.position(1))
            * (0.94 / 0.84);
        let before = frame(&target, &trial.moving, key.time);
        let after = frame(&target, &view.corrected, key.time);
        lift = lift.max((before.position(1).y - after.position(1).y).abs());
        let error = |pose: &RestFrame| (pose.position(17) - pose.position(1)).distance(offset);
        peak.observe(error(&before), error(&after));
    }
    assert!(lift > 0.01);
    let main = view.report.primary.unwrap();
    assert!((main.before - peak.before).abs() < 2e-5);
    assert!((main.after - peak.after).abs() < 2e-5);
}

#[test]
fn a_missing_secondary_keeps_the_left_arm_and_a_distant_one_is_reported() {
    let source = sword_action();
    let target = character(true, false);
    let single = compare(&source, &target, &request(None));
    let view = single.comparison.as_ref().unwrap();
    assert!(view.report.secondary.is_none());
    for time in [0., 0.5, 1.] {
        let a = frame(&target, &single.moving, time);
        let b = frame(&target, &view.corrected, time);
        assert_eq!(a.local[4..7], b.local[4..7]);
    }
    let remote = compare(&source, &target, &request(Some(3.)));
    let view = remote.comparison.as_ref().unwrap();
    assert!(
        view.report
            .misses
            .iter()
            .any(|m| m.node == 18 && m.clamped && m.residual > 1.)
    );
    assert!(
        view.report
            .misses
            .windows(2)
            .all(|m| m[0].time <= m[1].time)
    );
    assert!(view.report.summary().contains("不可达"));
}

#[test]
fn no_support_and_cancellation_leave_both_documents_unchanged() {
    let source = sword_action();
    let target = character(true, false);
    let before = source.clips[0].clone();
    let error = root_motion::prepare_trial(
        &source,
        &target,
        0,
        30.,
        Some(&ContactRequest::Feet),
        &AtomicBool::new(false),
    )
    .unwrap_err();
    assert!(error.contains("步幅"), "{error}");
    assert!(
        root_motion::prepare_trial(
            &source,
            &target,
            0,
            30.,
            Some(&request(Some(0.2))),
            &AtomicBool::new(true)
        )
        .is_err()
    );
    assert_eq!(before, source.clips[0]);
    assert!(target.clips.is_empty());
}

#[test]
fn same_file_upper_body_holds_the_explicit_end_and_late_event_on_both_versions() {
    use crate::data::{AnimationEventMarker, tests::TemporaryDirectory};
    use crate::types::Command;
    let dir = TemporaryDirectory::new();
    for corrected in [false, true] {
        let path = dir.0.join(format!("片尾停顿-{corrected}.glb"));
        let mut doc = sword_action();
        for c in &mut doc.clips[0].channels {
            c.keys.truncate(2);
        }
        let end = editing::build(
            &doc,
            Command::SetClipEnd {
                id: doc.clips[0].source_index,
                duration: 1.,
            },
        )
        .unwrap();
        end.apply(&mut doc, true).unwrap();
        doc.clips[0].events = [AnimationEventMarker {
            name: "收剑".into(),
            start: 0.375,
            end: Some(0.75),
            params: json!({"hold":true}),
        }]
        .into();
        std::fs::write(&path, doc.encode().unwrap()).unwrap();
        let mut doc = AnimationDocument::load(&path).unwrap();
        let original = doc.clips[0].clone();
        assert_eq!(original.duration(), 0.375);
        assert_eq!(doc.clip_duration(&original), 1.);
        let trial = compare(&doc, &doc, &request(Some(0.25)));
        assert_eq!(trial.trial_clip(corrected).duration(), 1.);
        root_motion::append(&trial, &doc, corrected)
            .unwrap()
            .apply(&mut doc, true)
            .unwrap();
        doc.save(&path).unwrap();
        let reopened = AnimationDocument::load(&path).unwrap();
        assert_eq!(reopened.clips[0], original);
        let copy = &reopened.clips[1];
        assert_eq!(copy.duration(), 1.);
        assert_eq!(copy.events, original.events);
        if !corrected {
            assert!(
                copy.channels
                    .iter()
                    .all(|c| c.interpolation == "STEP" && c.node >= 7)
            );
        }
        let last = frame(&reopened, copy, 1.);
        assert!(frame(&reopened, copy, 0.375).world[17].abs_diff_eq(last.world[17], 1e-5));
    }
}

#[test]
fn same_file_contact_preserves_material_before_new_head_track_on_disk() {
    use crate::data::tests::TemporaryDirectory;
    let dir = TemporaryDirectory::new();
    let path = dir.0.join("材质与抬头.glb");
    let mut doc = sword_action();
    let mut mesh = doc
        .create_pose_tracks(&doc.clips[0], &[(16, PoseProperty::Translation)])
        .unwrap();
    mesh[0].insert_key(0., vec![0.; 3]).unwrap();
    doc.prepare_material_channels(&doc.clips[0].channels, &mut mesh);
    mesh.iter_mut()
        .find(|c| c.path == "roughnessFactor")
        .unwrap()
        .insert_key(0., vec![0.4])
        .unwrap();
    doc.clips[0].channels.extend(mesh);
    let mut head = doc.clips[0].channels[0].clone();
    head.node = 3;
    head.node_name = doc.nodes[3].name.clone();
    doc.clips[0].push_existing_channel(head).unwrap();
    let trial = compare(&doc, &doc, &request(Some(0.25)));
    let fixed = trial.trial_clip(true);
    let index = |node| {
        fixed
            .channels
            .iter()
            .position(|c| c.node == node && c.path == "rotation")
            .unwrap()
    };
    assert!(index(3) > fixed.channels.iter().position(|c| c.is_material()).unwrap());
    root_motion::append(&trial, &doc, true)
        .unwrap()
        .apply(&mut doc, true)
        .unwrap();
    std::fs::write(&path, doc.encode().unwrap()).unwrap();
    let reopened = AnimationDocument::load(&path).unwrap();
    assert_eq!(reopened.clips.len(), 2);
    for clip in &reopened.clips {
        assert_eq!(
            clip.channels.iter().find(|c| c.node == 3).unwrap().keys,
            fixed.channels[index(3)].keys
        );
        assert_eq!(
            clip.channels
                .iter()
                .find(|c| c.path == "roughnessFactor")
                .unwrap()
                .keys[0]
                .value,
            [0.4]
        );
    }
    assert!(
        frame(&reopened, &reopened.clips[1], 0.375).world[18]
            .abs_diff_eq(frame(&doc, fixed, 0.375).world[18], 1e-5)
    );
}

#[test]
fn partially_weighted_spine_is_not_limited_twice_when_baking_the_palms() {
    use crate::data::{RigConstraint, RigEdit, RigKind, tests::TemporaryDirectory};
    let dir = TemporaryDirectory::new();
    let source = sword_action();
    let mut scene = fixture::character(true, false);
    scene["nodes"][2]["extras"] = json!({"feathriseJointLimit":{"axis":"Y","min":90,"max":90}});
    let turn = RigConstraint {
        node: 2,
        target: 0,
        weight: 0.5,
        enabled: true,
        kind: RigKind::Copy {
            translation: false,
            rotation: true,
            scale: false,
        },
    };
    let target = test_scene(&scene)
        .edit_structure(|draft| draft.edit_rig(RigEdit::Add(turn)).map(drop))
        .unwrap();
    let trial = compare(&source, &target, &request(Some(0.25)));
    let reported = trial.comparison.as_ref().unwrap().report.primary.unwrap();
    for corrected in [false, true] {
        let path = dir.0.join(format!("半权重-{corrected}.glb"));
        let mut doc = target.clone();
        root_motion::append(&trial, &target, corrected)
            .unwrap()
            .apply(&mut doc, true)
            .unwrap();
        std::fs::write(&path, doc.encode().unwrap()).unwrap();
        let reopened = AnimationDocument::load(&path).unwrap();
        assert!(reopened.rig_is_baked(0));
        let mut peak = 0_f32;
        for time in [0., 0.375_f32.next_down(), 0.375, 1.] {
            let original = frame(&source, &source.clips[0], time);
            let goal = Quat::from_rotation_y(-0.8)
                * (original.position(17) - original.position(1))
                * (0.94 / 0.84);
            let saved = frame(&reopened, &reopened.clips[0], time);
            let angle = saved.local[2].rotation.to_scaled_axis().y.to_degrees();
            assert!(
                (angle - 45.).abs() < 1e-3,
                "修正后={corrected}，实际脊柱旋转 {angle}°"
            );
            peak = peak.max(saved.position(17).distance(saved.position(1) + goal));
        }
        let expected = if corrected {
            reported.after
        } else {
            reported.before
        };
        assert!(
            (peak - expected).abs() < 2e-5,
            "修正后={corrected}，实测 {peak}，报告 {expected}"
        );
    }
}

fn spring_target(node: Option<usize>, target: usize) -> AnimationDocument {
    use crate::data::{RigConstraint, RigEdit, RigKind};
    let mut scene = fixture::character(true, false);
    let node = node.unwrap_or_else(|| {
        let index = scene["nodes"].as_array().unwrap().len();
        scene["nodes"]
            .as_array_mut()
            .unwrap()
            .push(json!({"name":"剑穗"}));
        scene["scenes"][0]["nodes"]
            .as_array_mut()
            .unwrap()
            .push(json!(index));
        index
    });
    let spring = RigConstraint {
        node,
        target,
        weight: 1.,
        enabled: true,
        kind: RigKind::Spring {
            stiffness: 100.,
            damping: 16.,
        },
    };
    test_scene(&scene)
        .edit_structure(|draft| draft.edit_rig(RigEdit::Add(spring)).map(drop))
        .unwrap()
}

#[test]
fn final_offhand_distances_include_a_spring_that_moves_the_wrist() {
    let source = sword_action();
    let target = spring_target(Some(6), 0);
    let trial = compare(&source, &target, &request(Some(0.25)));
    let report = trial.comparison.as_ref().unwrap().report.secondary.unwrap();
    for (corrected, expected) in [(false, report.before), (true, report.after)] {
        let clip = trial.trial_clip(corrected);
        let mut peak = 0_f32;
        for key in &clip
            .channels
            .iter()
            .find(|c| c.node == 6 && c.path == "translation")
            .unwrap()
            .keys
        {
            let pose = frame(&target, clip, key.time);
            let actual = pose
                .position(18)
                .distance(pose.world[17].transform_point3(Vec3::X * 0.25));
            peak = peak.max(actual);
        }
        assert!(
            (peak - expected).abs() < 2e-5,
            "修正后={corrected}，实测 {peak}，报告 {expected}"
        );
    }
}

#[test]
fn foot_slip_uses_the_final_ankle_even_when_a_spring_overrides_its_position() {
    let source = gait(MotionKind::Walk, false);
    let target = spring_target(Some(12), 0);
    let trial = compare(&source, &target, &ContactRequest::Feet);
    let left = trial.comparison.as_ref().unwrap().report.slip.unwrap()[0];
    for corrected in [false, true] {
        let clip = trial.trial_clip(corrected);
        for time in [0., 0.1, 0.25, 1.] {
            let pose = frame(&target, clip, time);
            assert!(pose.position(12).distance(pose.position(0)) < 1e-5);
        }
    }
    // 两版左脚都被弹簧带回包装根，只剩同样的前进行程，不能把中间 IK 的落点算成改善。
    assert!(left.before > 0.1 && (left.before - left.after).abs() < 1e-5, "{left:?}");
}

#[test]
fn independent_mesh_key_does_not_advance_the_sword_tassel_clock() {
    let mut source = sword_action();
    for channel in &mut source.clips[0].channels {
        channel.interpolation = "LINEAR".into();
    }
    let target = spring_target(None, 17);
    let follower = target.nodes.len() - 1;
    let measure = |doc: &AnimationDocument| {
        let trial = compare(doc, &target, &request(Some(0.25)));
        [false, true].map(|corrected| {
            trial
                .trial_clip(corrected)
                .channels
                .iter()
                .find(|c| c.node == follower && c.path == "translation")
                .unwrap()
                .keys
                .clone()
        })
    };
    let base = measure(&source);
    let mut mesh = source
        .create_pose_tracks(&source.clips[0], &[(16, PoseProperty::Translation)])
        .unwrap();
    mesh[0].insert_key(0.28, vec![0.1, 0., 0.]).unwrap();
    source.clips[0].channels.extend(mesh);
    for (old, new) in base.into_iter().zip(measure(&source)) {
        assert_eq!(old.len(), new.len(), "不相关的网格键改变了积分次数");
        assert_eq!(old, new);
    }
}

#[test]
fn offhand_contact_moves_the_collider_before_the_tassel_is_solved() {
    use crate::data::{BodyCollider, RigEdit};
    let source = sword_action();
    let target = spring_target(None, 18)
        .edit_structure(|draft| draft.edit_rig(RigEdit::AddCollider(
            BodyCollider { start: 18, end: None, radius: 0.06 },
        )).map(drop))
        .unwrap();
    let follower = target.nodes.len() - 1;
    let trial = compare(&source, &target, &request(Some(0.25)));
    let before = frame(&target, trial.trial_clip(false), 0.);
    let after = frame(&target, trial.trial_clip(true), 0.);
    assert!(before.position(18).distance(after.position(18)) > 0.01);
    // 剑穗的目标在副掌球心。两份首帧都应投影到当帧球面，不能复用校正前的碰撞体。
    for pose in [before, after] {
        let distance = pose.position(follower).distance(pose.position(18));
        assert!((distance - 0.06).abs() < 1e-5, "副手与剑穗距离 {distance}");
    }
}

#[test]
fn target_spring_follows_the_actual_offhand_after_contact_and_reopen() {
    use crate::data::tests::TemporaryDirectory;
    let dir = TemporaryDirectory::new();
    let path = dir.0.join("剑穗.glb");
    let source = sword_action();
    let mut target = spring_target(None, 18);
    let follower = target.nodes.len() - 1;
    let trial = compare(&source, &target, &request(Some(0.25)));
    let before = frame(&target, trial.trial_clip(false), 0.);
    let after = frame(&target, trial.trial_clip(true), 0.);
    assert!(before.position(18).distance(after.position(18)) > 0.01);
    for pose in [&before, &after] {
        assert!(pose.position(follower).distance(pose.position(18)) < 1e-5);
    }
    root_motion::append(&trial, &target, true)
        .unwrap()
        .apply(&mut target, true)
        .unwrap();
    std::fs::write(&path, target.encode().unwrap()).unwrap();
    let reopened = AnimationDocument::load(&path).unwrap();
    assert!(reopened.rig_is_baked(0));
    let saved = &reopened.clips[0];
    assert!(
        frame(&reopened, saved, 0.)
            .position(follower)
            .distance(after.position(18))
            < 1e-5
    );
    // 跳变帧有积分滞后。试播或重开重新从静止求解会错误地吸到当前副掌。
    let at_jump = frame(&reopened, saved, 0.375);
    assert!(at_jump.position(follower).distance(at_jump.position(18)) > 0.001);
    let shown = crate::preview::for_input_tests_at(Arc::new(reopened), 0, 0.375, None)
        .published_pose
        .unwrap();
    assert!(shown.world[follower].abs_diff_eq(at_jump.world[follower], 1e-5));
}

#[test]
fn selected_contact_curve_round_trips_through_history_and_disk() {
    use crate::data::{AnimationEventMarker, tests::TemporaryDirectory};
    let dir = TemporaryDirectory::new();
    let path = dir.0.join("接触回归.glb");
    let mut source = sword_action();
    source.clips[0].events = [AnimationEventMarker {
        name: "出剑".into(),
        start: 0.375,
        end: Some(0.75),
        params: json!({"hand":"right"}),
    }]
    .into();
    std::fs::write(&path, character(true, false).encode().unwrap()).unwrap();
    let mut target = AnimationDocument::load(&path).unwrap();
    let trial = compare(&source, &target, &request(Some(0.25)));
    let selected = trial.trial_clip(true);
    let edit = root_motion::append(&trial, &target, true).unwrap();
    edit.apply(&mut target, true).unwrap();
    assert_eq!(target.clips[0], **selected);
    edit.replay(&mut target, false).unwrap();
    assert!(target.clips.is_empty());
    edit.replay(&mut target, true).unwrap();
    target.save(&path).unwrap();
    let reopened = AnimationDocument::load(&path).unwrap();
    assert_eq!(reopened.clips.len(), 1);
    assert_eq!(reopened.clips[0].events, source.clips[0].events);
    for time in [0., 0.375_f32.next_down(), 0.375, 1.] {
        let expected = frame(&target, selected, time);
        let actual = frame(&reopened, &reopened.clips[0], time);
        for node in [17, 18, 19, 20] {
            assert!(actual.world[node].abs_diff_eq(expected.world[node], 2e-5));
        }
    }
}
