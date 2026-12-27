//! 直接采原文件的根髋曲线。比较模型矩阵，避免把节点局部轴误当成角色朝向。
use super::*;
use crate::data::{sampled_local, tests::test_scene, world_matrices_under};
use crate::retarget::tests::test_rig;
use std::f32::consts::{FRAC_PI_2, PI};

fn key(time: f32, value: impl Into<Vec<f32>>) -> Keyframe {
    Keyframe {
        time,
        value: value.into(),
        in_tangent: vec![],
        out_tangent: vec![],
    }
}

pub(super) fn translation_only() -> AnimationDocument {
    let mut doc = test_rig(0.01, PI, 0.);
    let mut clip = doc.new_imported_clip("纯位移冲刺");
    clip.push_transform_channel(
        1,
        &doc.nodes[1].name,
        "translation",
        vec![key(0., [25., 100., 50.]), key(1., [25., 120., 350.])],
    )
    .unwrap();
    doc.clips.push(clip);
    doc
}

fn world(doc: &AnimationDocument, clip: &Clip, time: f32) -> Vec<Mat4> {
    let local = sampled_local(&doc.nodes, &clip.channels, time);
    world_matrices_under(&doc.nodes, &local, Mat4::IDENTITY)
}

fn round_trip(doc: &AnimationDocument, prepared: &PreparedMotion) {
    // P13 的双侧视图与作者时间轴都使用原始秒值，不能按两份动作的帧号分别对齐。
    for sample in prepared.samples.iter() {
        let fixed = world(doc, &prepared.in_place, sample.time);
        let moving = world(doc, &prepared.moving, sample.time);
        let transform = prepared.transform_at(sample.time).unwrap();
        assert!(
            fixed[prepared.target_node]
                .w_axis
                .truncate()
                .abs_diff_eq(prepared.anchor, 2e-4)
        );
        for i in [1, 2, 4, 6, 12, 15] {
            assert!(
                (transform * fixed[i]).abs_diff_eq(moving[i], 2e-4),
                "节点 {i} 在 {} 秒没有还原",
                sample.time
            );
        }
    }
}

#[test]
fn translation_only_uses_real_model_units_and_body_ratio_once() {
    let source = translation_only();
    let mut json = test_rig(1., 0., -0.3).source_structure().json().clone();
    json["nodes"][0]["scale"] = serde_json::json!([1.25, 1.25, 1.25]);
    let target = test_scene(&json);
    let prepared = prepare(&source, &target, 0, 30., &AtomicBool::new(false)).unwrap();
    assert_eq!(prepared.samples[0].translation, Vec3::ZERO);
    assert_eq!(prepared.samples[0].yaw, 0.);
    let delta = Vec3::new(0., 0.25, 3.75);
    for time in [0., 0.375, 1.] {
        let sample = prepared.sample_at(time).unwrap();
        assert!(sample.translation.abs_diff_eq(delta * time, 2e-5));
        assert!(sample.yaw.abs() < 1e-5);
        let hips = world(&target, &prepared.moving, time)[1];
        assert!(
            hips.w_axis
                .truncate()
                .abs_diff_eq(Vec3::Y * 1.25 + delta * time, 2e-5)
        );
    }
    assert!(prepared.sample_at(f32::NAN).is_none());
    assert_eq!(prepared.sample_at(-1.).unwrap().time, 0.);
    assert_eq!(prepared.sample_at(2.).unwrap().time, 1.);
    assert!(target.clips.is_empty());
    round_trip(&target, &prepared);
}

fn turn(doc: &AnimationDocument, clip: &mut Clip, node: usize, values: &[(f32, f32)]) {
    let keys = values
        .iter()
        .map(|&(t, angle)| key(t, Quat::from_rotation_y(angle.to_radians()).to_array()))
        .collect();
    clip.push_transform_channel(node, &doc.nodes[node].name, "rotation", keys)
        .unwrap();
}

#[test]
fn tilted_target_parent_is_inverted_only_when_writing_local_keys() {
    let source = translation_only();
    let mut json = test_rig(1., FRAC_PI_2, 0.)
        .source_structure()
        .json()
        .clone();
    json["nodes"][0]["children"] = serde_json::json!([17]);
    json["nodes"]
        .as_array_mut()
        .unwrap()
        .push(serde_json::json!({
            "name": "髋部辅助父级", "children": [1], "translation": [0.3, 0.2, 0.1],
            "rotation": Quat::from_rotation_x(0.45).to_array()
        }));
    let target = test_scene(&json);
    let prepared = prepare(&source, &target, 0, 24., &AtomicBool::new(false)).unwrap();
    let rest = sampled_local(&target.nodes, &[], 0.);
    let first = world_matrices_under(&target.nodes, &rest, Mat4::IDENTITY)[1];
    let expected = first.w_axis.truncate() + Vec3::new(3., 0.2, 0.);
    let end = world(&target, &prepared.moving, 1.)[1];
    assert!(end.w_axis.truncate().abs_diff_eq(expected, 2e-4));
    round_trip(&target, &prepared);
}

#[test]
fn extracted_chain_does_not_relax_ordinary_paste_or_unrelated_rotations() {
    let mut source = translation_only();
    let target = test_rig(1., 0., 0.);
    let mapping = retarget::Plan::read(&source, &target)
        .unwrap()
        .mapping()
        .unwrap();
    let clip = &source.clips[0];
    assert!(composition::adapted_clip(&target, clip, 1., &mapping, None, || Ok(())).is_err());
    // Body 在根到髋链之外且不属于目标关节。不能因同段含根位移而静默丢掉此旋转。
    let mut clip = source.clips.pop().unwrap();
    turn(&source, &mut clip, 16, &[(0., 0.), (1., 30.)]);
    source.clips.push(clip);
    assert!(prepare(&source, &target, 0, 30., &AtomicBool::new(false)).is_err());
}

#[test]
fn outer_only_turn_unwraps_both_directions_and_multiple_revolutions() {
    for sign in [1., -1.] {
        let mut source = test_rig(1., 0., 0.);
        let mut clip = source.new_imported_clip("包装根转身");
        // 首帧本身朝向 170°。跨越 ±π 两次，总偏航需超过一整圈。
        let angles = [170., -170., -80., 10., 100., -170.];
        let values: Vec<_> = angles
            .into_iter()
            .enumerate()
            .map(|(i, a)| (i as f32, sign * a))
            .collect();
        turn(&source, &mut clip, 0, &values);
        source.clips.push(clip);
        let target = test_rig(0.01, FRAC_PI_2, 0.);
        let prepared = prepare(&source, &target, 0, 12., &AtomicBool::new(false)).unwrap();
        for (time, degrees) in [(0., 0.), (0.5, 10.), (1., 20.), (2., 110.), (5., 380.)] {
            assert!(
                (prepared.sample_at(time).unwrap().yaw - (sign * degrees).to_radians()).abs()
                    < 2e-4
            );
        }
        let heading = world(&target, &prepared.in_place, 5.)[1]
            .transform_vector3(Vec3::Z)
            .normalize();
        assert!(heading.abs_diff_eq(
            Quat::from_rotation_y(FRAC_PI_2 + (sign * 170.).to_radians()) * Vec3::Z,
            2e-4
        ));
        round_trip(&target, &prepared);
    }
}

#[test]
fn parent_and_hips_can_turn_more_than_half_a_turn_inside_one_frame() {
    let mut source = test_rig(1., 0., 0.);
    let mut clip = source.new_imported_clip("同帧转身");
    for node in [0, 1] {
        turn(&source, &mut clip, node, &[(0., 0.), (0.01, 120.)]);
    }
    source.clips.push(clip);
    let target = test_rig(1., 0., 0.);
    let prepared = prepare(&source, &target, 0, 24., &AtomicBool::new(false)).unwrap();
    assert!((prepared.sample_at(0.01).unwrap().yaw - 240f32.to_radians()).abs() < 1e-4);
    assert!(
        prepared
            .samples
            .iter()
            .any(|s| s.time > 0. && s.time < 0.01)
    );
    round_trip(&target, &prepared);
}

#[test]
fn monotone_parent_and_hips_can_reverse_the_composed_heading_inside_one_frame() {
    let mut source = test_rig(1., 0., 0.);
    let mut clip = source.new_imported_clip("父子反向抵消");
    turn(&source, &mut clip, 0, &[(0., 0.), (0.01, 80.)]);
    turn(&source, &mut clip, 1, &[(0., 0.), (0.01, -80.)]);
    clip.channels[1].set_interpolation("CUBICSPLINE").unwrap();
    source.clips.push(clip);
    let target = test_rig(1., 0., 0.);
    // 两条轨道都不折返，但线性和三次缓入缓出只在首帧、中点、末帧相互抵消。
    for dest in [&source, &target] {
        let trial = prepare(&source, dest, 0, 24., &AtomicBool::new(false)).unwrap();
        for (time, sign) in [(0.0025, 1.), (0.0075, -1.)] {
            let original = world(&source, &source.clips[0], time)[1];
            let facing = original.transform_vector3(Vec3::Z);
            let expected = facing.x.atan2(facing.z);
            assert!(sign * expected > 8f32.to_radians());
            assert!((trial.sample_at(time).unwrap().yaw - expected).abs() < 1e-4);
            assert!(world(dest, &trial.moving, time)[1].abs_diff_eq(original, 2e-4));
            let fixed = world(dest, &trial.in_place, time)[1].transform_vector3(Vec3::Z);
            assert!(fixed.abs_diff_eq(Vec3::Z, 2e-4));
        }
        round_trip(dest, &trial);
    }
}

#[test]
fn turning_hips_keep_their_offset_anchor_between_wrapper_keys() {
    // 远端若用世界坐标相减，0.1 米的偏移会被舍入为 0.1015625。
    for (offset, travel) in [(1.0_f32, 0.0), (0.1, 65536.0)] {
        let mut json = test_rig(1., 0., 0.).source_structure().json().clone();
        json["nodes"][1]["translation"] = serde_json::json!([offset, 1., 0.]);
        let mut source = test_scene(&json);
        let mut clip = source.new_imported_clip("偏心转身");
        clip.push_transform_channel(
            0,
            &source.nodes[0].name,
            "translation",
            vec![key(0., [0.; 3]), key(0.01, [travel, 0., 0.])],
        )
        .unwrap();
        turn(&source, &mut clip, 1, &[(0., 0.), (0.01, 120.)]);
        source.clips.push(clip);
        let trial = prepare(&source, &source, 0, 24., &AtomicBool::new(false)).unwrap();
        // 原地版的包装层补偿要沿圆弧运动。只在首尾对齐会让中点偏移半米。
        for i in 0..=100 {
            let time = 0.01 * i as f32 / 100.;
            let fixed = world(&source, &trial.in_place, time)[1];
            assert!(
                fixed.w_axis.truncate().abs_diff_eq(trial.anchor, 2e-4),
                "{time} {fixed:?}"
            );
        }
        if travel == 0. {
            round_trip(&source, &trial);
        }
    }
}

#[test]
fn rotating_wrapper_carries_offset_hips_on_an_arc_across_rigs() {
    let mut json = test_rig(1., 0., 0.).source_structure().json().clone();
    json["nodes"][1]["translation"] = serde_json::json!([1., 1., 0.]);
    let mut source = test_scene(&json);
    let mut clip = source.new_imported_clip("偏心公转");
    turn(&source, &mut clip, 0, &[(0., 0.), (0.01, 120.)]);
    source.clips.push(clip);
    let target = test_rig(1., 0., 0.);
    let trial = prepare(&source, &target, 0, 24., &AtomicBool::new(false)).unwrap();
    for i in 0..=100 {
        let time = 0.01 * i as f32 / 100.;
        let point = world(&source, &source.clips[0], time)[1].w_axis.truncate();
        let delta = point - Vec3::new(1., 1., 0.);
        let moved = world(&target, &trial.moving, time)[1].w_axis.truncate();
        assert!(
            moved.abs_diff_eq(trial.anchor + delta, 2e-4),
            "{time} {moved:?}"
        );
    }
    round_trip(&target, &trial);
}

#[test]
fn one_cubic_rotation_keeps_the_long_turn_inside_one_frame() {
    let target = test_rig(1., 0., 0.);
    for sign in [1., -1.] {
        let mut source = test_rig(1., 0., 0.);
        let mut clip = source.new_imported_clip("单帧三次转身");
        turn(&source, &mut clip, 1, &[(0., 0.), (0.01, sign * 240.)]);
        source.clips.push(clip);
        for (interpolation, end) in [("LINEAR", -120.), ("CUBICSPLINE", 240.)] {
            source.clips[0].channels[0]
                .set_interpolation(interpolation)
                .unwrap();
            let trial = prepare(&source, &target, 0, 24., &AtomicBool::new(false)).unwrap();
            let yaw = sign * f32::to_radians(end);
            assert!((trial.sample_at(0.005).unwrap().yaw - yaw * 0.5).abs() < 1e-4);
            assert!((trial.sample_at(0.01).unwrap().yaw - yaw).abs() < 1e-4);
            let original = world(&source, &source.clips[0], 0.005)[1];
            let moving = world(&target, &trial.moving, 0.005)[1];
            assert!(original.abs_diff_eq(moving, 2e-4));
            round_trip(&target, &trial);
        }
    }
}

#[test]
fn cubic_turn_and_return_is_not_lost_when_the_midpoint_also_matches() {
    let target = test_rig(1., 0., 0.);
    // 三次曲线的两个四分点分别为 ±2 atan(y)。小切线的总行程只有约 164.4°。
    for (slope, y) in [(400., 0.375_f32), (2400., 2.25)] {
        let mut source = test_rig(1., 0., 0.);
        let mut clip = source.new_imported_clip("帧间往返");
        turn(&source, &mut clip, 1, &[(0., 0.), (0.01, 0.)]);
        let rotation = &mut clip.channels[0];
        rotation.set_interpolation("CUBICSPLINE").unwrap();
        rotation.keys[0].out_tangent[1] = slope;
        rotation.keys[1].in_tangent[1] = slope;
        source.clips.push(clip);
        for dest in [&source, &target] {
            let trial = prepare(&source, dest, 0, 24., &AtomicBool::new(false)).unwrap();
            for (time, sign) in [(0.0025, 1.), (0.005, 0.), (0.0075, -1.), (0.01, 0.)] {
                let expected = 2. * y.atan() * sign;
                assert!((trial.sample_at(time).unwrap().yaw - expected).abs() < 1e-4);
                let original = world(&source, &source.clips[0], time)[1];
                assert!(world(dest, &trial.moving, time)[1].abs_diff_eq(original, 2e-4));
            }
            round_trip(dest, &trial);
        }
    }
}

#[test]
fn linear_half_turn_uses_the_signed_midpoint_even_on_one_track() {
    let target = test_rig(1., 0., 0.);
    for sign in [-1., 1.] {
        let mut source = test_rig(1., 0., 0.);
        let mut clip = source.new_imported_clip("半圈");
        // 直接给出 w 为零的端点，避免用三角函数构造时的舍入改变最短弧方向。
        let keys = vec![key(0., [0., 0., 0., 1.]), key(0.01, [0., sign, 0., 0.])];
        clip.push_transform_channel(1, &source.nodes[1].name, "rotation", keys)
            .unwrap();
        source.clips.push(clip);
        for dest in [&source, &target] {
            let trial = prepare(&source, dest, 0, 24., &AtomicBool::new(false)).unwrap();
            assert!((trial.sample_at(0.005).unwrap().yaw - sign * FRAC_PI_2).abs() < 1e-4);
            assert!((trial.sample_at(0.01).unwrap().yaw - sign * PI).abs() < 1e-4);
            let middle = world(dest, &trial.moving, 0.005)[1].transform_vector3(Vec3::Z);
            assert!(middle.abs_diff_eq(sign * Vec3::X, 2e-4));
            round_trip(dest, &trial);
        }
    }
}

#[test]
fn one_file_rotates_around_first_hips_and_keeps_step_and_other_channels() {
    let mut source = translation_only();
    let mut clip = source.clips.pop().unwrap();
    clip.channels[0].interpolation = "STEP".into();
    turn(
        &source,
        &mut clip,
        0,
        &[(0., 135.), (0.275, 178.), (1., -158.)],
    );
    turn(&source, &mut clip, 6, &[(0., 0.), (1., 40.)]);
    source.clips.push(clip.clone());
    let prepared = prepare(&source, &source, 0, 8., &AtomicBool::new(false)).unwrap();
    assert_eq!(source.clips[0], clip);
    assert_eq!(prepared.moving.channels, clip.channels);
    assert_eq!(prepared.in_place.channels[2], clip.channels[2]);
    assert!(prepared.anchor.x.abs() + prepared.anchor.z.abs() > 0.1);
    assert!(prepared.samples.iter().any(|s| s.time == 0.275));
    assert!(prepared.samples.iter().any(|s| s.time == 1f32.next_down()));
    assert!(
        prepared
            .sample_at(1.)
            .unwrap()
            .translation
            .distance(prepared.sample_at(1f32.next_down()).unwrap().translation)
            > 2.9
    );
    round_trip(&source, &prepared);
}

#[test]
fn bad_source_or_cancel_never_publish_partial_keys() {
    let mut source = translation_only();
    let target = test_rig(1., 0., 0.);
    let run = |doc: &AnimationDocument| prepare(doc, &target, 0, 30., &AtomicBool::new(false));
    assert!(prepare(&source, &target, 0, 30., &AtomicBool::new(true)).is_err());
    let duplicate = source.clips[0].channels[0].clone();
    source.clips[0].push_existing_channel(duplicate).unwrap();
    assert!(run(&source).unwrap_err().contains("重复"));
    source.clips[0].channels.pop();
    source.clips[0].channels[0].node = 6;
    assert!(run(&source).is_err());
    let mut json = target.source_structure().json().clone();
    json["nodes"][11]["translation"] = serde_json::json!([0., 0., 0.]);
    let short = test_scene(&json);
    assert!(prepare(&translation_only(), &short, 0, 30., &AtomicBool::new(false)).is_err());
    assert!(target.clips.is_empty());
}

#[test]
fn duplicate_rotation_tracks_on_consumed_wrapper_or_hips_are_rejected() {
    let target = test_rig(1., 0., 0.);
    for node in [0, 1] {
        let mut source = test_rig(1., 0., 0.);
        let mut clip = source.new_imported_clip("重复转向");
        for end in [30., -20.] {
            turn(&source, &mut clip, node, &[(0., 0.), (1., end)]);
        }
        source.clips.push(clip);
        for destination in [&source, &target] {
            let err = prepare(&source, destination, 0, 24., &AtomicBool::new(false)).unwrap_err();
            assert!(err.contains("重复") && err.contains("rotation"), "{err}");
        }
    }
    assert!(target.clips.is_empty());
}

#[test]
fn feet_recover_contact_boundaries_between_frames_and_across_the_loop() {
    use crate::data::stride::Contact;
    let mut source = translation_only();
    let travel = Vec3::new(0., 20., 300.);
    let mut clip = source.clips.pop().unwrap();
    // 与现有 gait 模块使用同一支撑相位约定。右脚跨过接缝，结束相位可大于 1。
    let contacts = [
        (
            12,
            Contact {
                start: 0.1875,
                end: 0.53125,
            },
        ),
        (
            15,
            Contact {
                start: 0.8125,
                end: 1.09375,
            },
        ),
    ];
    for (node, c) in &contacts {
        let rest = Vec3::from_array(source.nodes[*node].translation);
        let planted = |time: f32, phase: f32| key(time, (rest - travel * phase).to_array());
        let keys = if c.end <= 1. {
            vec![planted(c.start, c.start), planted(c.end, c.end)]
        } else {
            vec![
                planted(0., 1.),
                planted(c.end.fract(), c.end),
                planted(c.start, c.start),
                planted(1., 1.),
            ]
        };
        clip.push_transform_channel(*node, &source.nodes[*node].name, "translation", keys)
            .unwrap();
    }
    source.clips.push(clip);
    let prepared = prepare(&source, &source, 0, 10., &AtomicBool::new(false)).unwrap();
    let stride = prepared.sample_at(1.).unwrap().translation;
    for (node, c) in contacts {
        let original = world(&source, &source.clips[0], c.start)[node]
            .w_axis
            .truncate();
        for phase in [
            c.start,
            c.start.next_up(),
            c.start.midpoint(c.end),
            c.end.next_down(),
            c.end,
        ] {
            let t = phase.fract();
            let fixed = world(&source, &prepared.in_place, t)[node];
            let restored = prepared.transform_at(t).unwrap() * fixed;
            let foot = restored.w_axis.truncate() + stride * phase.floor();
            assert!(
                foot.abs_diff_eq(original, 2e-4),
                "脚 {node} 在相位 {phase} 离开支撑点"
            );
        }
    }
}
