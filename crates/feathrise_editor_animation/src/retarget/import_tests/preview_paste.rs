//! 同一时钟对照编辑器试播、适配粘贴后的 GLB 读回与 SDK 外部片段的真实 AnimationClip。
use super::*;
use crate::{data::sampled_local, preview::{apply_retarget, for_input_tests_at}};
use serde_json::json;
use bevy::{
    animation::{AnimationTargetId, animated_field, gltf_curves::CubicRotationCurve},
    curve::UnevenSampleAutoCurve,
};
use feathrise_character::animation_retarget::{Mapping, adapt_clip, step_rotation_curve};

/// 以加载器的三种曲线构造同一来源。只把曲线和文件内路径交给 SDK，独立重做播放判定。
fn external_clip(clip: &Clip, mapping: &Mapping) -> Result<AnimationClip, String> {
    let mut input = AnimationClip::default();
    for channel in &clip.channels {
        let id = mapping.source.path(channel.node).iter().collect();
        let keys = &channel.keys;
        let samples = keys.iter().map(|k| (k.time, Quat::from_slice(&k.value)));
        let field = animated_field!(Transform::rotation);
        match channel.interpolation.as_str() {
            "STEP" => input.add_variable_curve_to_target(id, step_rotation_curve(samples).unwrap()),
            "LINEAR" => input.add_curve_to_target(id, AnimatableCurve::new(
                field, UnevenSampleAutoCurve::new(samples).unwrap(),
            )),
            "CUBICSPLINE" => {
                let values = keys.iter().flat_map(|k| [
                    Vec4::from_slice(&k.in_tangent), Vec4::from_slice(&k.value), Vec4::from_slice(&k.out_tangent),
                ]);
                let curve = CubicRotationCurve::new(keys.iter().map(|k| k.time), values).unwrap();
                input.add_curve_to_target(id, AnimatableCurve::new(field, curve));
            }
            _ => unreachable!("夹具只含 glTF 旋转插值"),
        }
    }
    let targets = mapping.target.nodes().iter().enumerate().filter(|(_, node)| node.skin)
        .map(|(i, _)| {
            let path = mapping.target.path(i);
            let id = path.iter().collect();
            (path, id)
        }).collect::<Vec<_>>();
    adapt_clip(input, &mapping.source, &mapping.target, &targets, false)
}

fn compare_frames(
    source: &Arc<AnimationDocument>, saved: &AnimationDocument, rig: &RigRetarget,
    extra_times: impl IntoIterator<Item = f32>,
) {
    let baked = &saved.clips[0].channels;
    let sdk = external_clip(&source.clips[0], &rig.mapping).unwrap();
    for time in (0..=60).map(|frame| frame as f32 / 60.).chain(extra_times) {
        let runtime = for_input_tests_at(source.clone(), 0, time, None);
        let mut pose = Arc::into_inner(runtime.published_pose.unwrap()).unwrap();
        apply_retarget(&mut pose, rig).unwrap();
        let local = sampled_local(&saved.nodes, baked, time);
        for joint in pose.model_local.unwrap() {
            let id: AnimationTargetId = rig.mapping.target.path(joint.target).iter().collect();
            let runtime = sdk.sample_clamped(animated_field!(Transform::rotation), id, time).unwrap();
            let expected = joint.local.rotation;
            let delta = (runtime - expected).length().min((runtime + expected).length());
            assert!(delta < 1e-5, "SDK 来源 {} → 目标 {}，{time} 秒弦长误差 {delta}", joint.source, joint.target);
            assert!(sdk.sample_clamped(animated_field!(Transform::translation), id, time).is_none());
            assert!(sdk.sample_clamped(animated_field!(Transform::scale), id, time).is_none());
            let actual = local[joint.target];
            assert!(actual.translation.abs_diff_eq(joint.local.translation, 1e-5));
            assert!(actual.scale.abs_diff_eq(joint.local.scale, 1e-5));
            // 沿用辅助链烘焙的 0.1° 局部检查，四元数反号表示同一转动。
            let a = actual.rotation;
            let b = joint.local.rotation;
            let chord = (a - b).length().min((a + b).length());
            assert!(chord <= 2. * (0.1_f32.to_radians() / 4.).sin() + 1e-5,
                "来源 {} → 目标 {}，{time} 秒弦长误差 {chord}", joint.source, joint.target);
        }
    }
}

#[test]
fn preview_reopened_bake_and_runtime_agree_at_every_frame_and_both_sides_of_a_step() {
    let mut raw = test_rig(0.01, 0.65, 0.).source_structure().json().clone();
    raw["nodes"][4]["name"] = json!("ArmMotor");
    raw["nodes"][4]["extras"] = json!({"feathriseJoint": "LeftArm"});
    raw["nodes"][2]["children"] = json!([3, 17, 7]);
    raw["nodes"].as_array_mut().unwrap().push(json!({
        "name": "转臂辅助骨", "children": [4], "rotation": Quat::from_rotation_x(0.17).to_array(),
    }));
    let mut source = crate::data::tests::test_scene(&raw);
    let mut clip = source.new_imported_clip("异名与辅助骨");
    rotate(&mut clip, &source, 4, Vec3::Z);
    rotate(&mut clip, &source, 17, Vec3::Y);
    rotate(&mut clip, &source, 7, Vec3::X);
    clip.channels[1].interpolation = "STEP".into();
    // 非零首键时，跳变前一个 f32 归一化后可能恰好舍入为 1。
    clip.channels[1].keys[0].time = 0.01;
    clip.channels[1].keys[1].time = 0.05;
    let cubic = &mut clip.channels[2];
    cubic.set_interpolation("CUBICSPLINE").unwrap();
    cubic.keys[0].out_tangent = vec![0.3, -0.6, 1.4, 0.2];
    cubic.keys[1].in_tangent = vec![0.25, 0.38, -0.45, -0.22];
    source.clips.push(clip);
    let source = Arc::new(source);

    // 目标文件把左臂与前臂对调。必须调整真实 JSON 父链，让写入后独立重开也保持该顺序。
    let mut raw = test_rig(1., -0.35, -0.45).source_structure().json().clone();
    raw["nodes"].as_array_mut().unwrap().swap(4, 5);
    raw["nodes"][2]["children"] = json!([3, 5, 7]);
    raw["nodes"][5]["children"] = json!([4]);
    let mut target = crate::data::tests::test_scene(&raw);
    let rig = mapping(&source, &target).unwrap().retarget.unwrap();
    assert_eq!(rig.mapping.pair(4).unwrap().target, 5);
    assert_eq!(rig.mapping.pair(4).unwrap().bridges, [17]);

    let edit = composition::import(&target, &source, &rows(0), true).unwrap();
    edit.apply(&mut target, true).unwrap();
    let saved = reopen(&target);
    let baked = &saved.clips[0].channels;
    let right = baked.iter().find(|c| c.node == 7).unwrap();
    assert_eq!(right.interpolation, "CUBICSPLINE");
    let input = &source.clips[0].channels[2];
    for (a, b) in input.keys.iter().zip(&right.keys) {
        for (source, written) in [(&a.in_tangent, &b.in_tangent), (&a.out_tangent, &b.out_tangent)] {
            assert!((Vec4::from_slice(source).length() - Vec4::from_slice(written).length()).abs() < 1e-5);
        }
    }
    let jump = 0.05_f32;
    compare_frames(&source, &saved, &rig, [jump.next_down(), jump, jump.next_up()]);
    edit.apply(&mut target, false).unwrap();
    assert!(target.clips.is_empty());
    edit.apply(&mut target, true).unwrap();
    assert_eq!(reopen(&target).clips, saved.clips);
}

#[test]
fn direct_paste_keeps_matching_trs_and_rejects_the_same_names_in_a_different_rest_pose() {
    let mut source = test_rig(1., 0., 0.);
    let mut clip = source.new_imported_clip("严格直贴");
    rotate(&mut clip, &source, 4, Vec3::Y);
    for (path, value) in [("translation", Vec3::Y * 1.2), ("scale", Vec3::splat(0.75))] {
        clip.push_transform_channel(1, &source.nodes[1].name, path, vec![Keyframe {
            time: 0., value: value.to_array().into(), in_tangent: vec![], out_tangent: vec![],
        }]).unwrap();
    }
    source.clips.push(clip);
    let same = test_rig(1., 0., 0.);
    let Edit::AppendClips { clips, .. } = composition::import(&same, &source, &rows(0), false).unwrap()
        else { panic!() };
    assert_eq!(clips[0].channels, source.clips[0].channels);

    let other = test_rig(1., 0., -0.45);
    let error = composition::import(&other, &source, &rows(0), false).err().unwrap();
    assert!(error.contains("静置"), "{error}");
    let Edit::AppendClips { clips, .. } = composition::import(&other, &source, &rows(0), true).unwrap()
        else { panic!() };
    assert!(clips[0].channels.iter().all(|channel| channel.path == "rotation"));
}

#[test]
fn legacy_and_unprefixed_hand_actions_preview_and_reopen_in_both_directions() {
    use feathrise_editor_animation_model::data::{BONE_LOCKED, BoneCollectionEdit::SetLocked, tests::with_bone_group};
    let legacy = test_rig(1., 0., -0.3);
    let mut raw = legacy.source_structure().json().clone();
    for node in &mut raw["nodes"].as_array_mut().unwrap()[1..=15] {
        let role = node["name"].as_str().unwrap().strip_prefix("mixamorig:").unwrap().to_owned();
        node["name"] = json!(role);
    }
    let plain = crate::data::tests::test_scene(&raw);
    for (from, to) in [(&legacy, &plain), (&plain, &legacy)] {
        let mut source = from.clone();
        let mut clip = source.new_imported_clip("右手");
        rotate(&mut clip, &source, 9, Vec3::X);
        source.clips.push(clip);
        let source = Arc::new(source);
        // 集合锁允许预览、复制新动作；人形定义和已有轨道仍受保护。
        let mut target = with_bone_group(to, &[9], SetLocked { index: 0, locked: true });
        let plan = Plan::definition(&target, true).unwrap();
        let changes = plan.joint_definition(&target).unwrap();
        let mut draft = target.source_structure().clone();
        assert_eq!(draft.set_joint_definition(&plan.choices[1], &changes), Err(BONE_LOCKED.into()));
        assert_eq!(draft.json(), target.source_structure().json());
        let rig = mapping(&source, &target).unwrap().retarget.unwrap();
        let runtime = for_input_tests_at(source.clone(), 0, 0.35, None);
        let mut pose = Arc::into_inner(runtime.published_pose.unwrap()).unwrap();
        apply_retarget(&mut pose, &rig).unwrap();
        let hand = pose.model_local.unwrap().into_iter().find(|p| p.source == 9).unwrap();
        assert_eq!(hand.target, 9);
        assert!(hand.local.rotation.abs_diff_eq(Quat::from_rotation_x(0.35), 1e-5));
        composition::import(&target, &source, &rows(0), true).unwrap().apply(&mut target, true).unwrap();
        let mut saved = reopen(&target);
        assert_eq!(saved.bone_collections(), target.bone_collections());
        assert!(saved.bone_locked(9));
        assert_eq!(saved.skin_preview_topology(), to.skin_preview_topology());
        assert_eq!(saved.source_structure().json()["skins"], to.source_structure().json()["skins"]);
        let (index, channel) = saved.clips[0].channels.iter().enumerate().find(|(_, c)| c.node == 9).unwrap();
        assert_eq!(channel.node_name, to.nodes[9].name);
        assert!(Quat::from_slice(&channel.sample(0.35)).abs_diff_eq(hand.local.rotation, 1e-5));
        let edit = Edit::Interpolation {
            clip: 0, channel: index, before: channel.interpolation.clone(), after: "STEP".into(),
        };
        assert_eq!(edit.apply(&mut saved, true), Err(BONE_LOCKED.into()));
    }
}

#[test]
fn named_wrapper_turn_and_arm_need_the_same_explicit_omission_in_all_three_paths() {
    let mut source = test_rig(1., 0., 0.);
    let target = source.clone();
    let mut clip = source.new_imported_clip("转身抬臂");
    rotate(&mut clip, &source, 0, Vec3::Y);
    rotate(&mut clip, &source, 4, Vec3::Z);
    source.clips.push(clip);
    let source = Arc::new(source);
    let mut plan = Plan::read(&source, &target).unwrap();
    // 无预存方案且两端完全同姿，不能因手臂可以直连就绕过包装根的覆盖检查。
    let error = mapping(&source, &target).err().unwrap();
    assert!(error.contains("Wrapper") && error.contains("留空"), "{error}");
    assert_eq!(composition::import(&target, &source, &rows(0), true).err().unwrap(), error);
    assert_eq!(external_clip(&source.clips[0], &plan.mapping().unwrap()).unwrap_err(), error);

    let row = plan.rows.iter().position(|r| r.chosen[0] == Some(0)).unwrap();
    plan.assign(row, 1, None);
    let profile = plan.profile(&source, &target);
    let mut approved = reopen(&target.edit_structure(|draft| {
        draft.set_humanoid_profile(&plan.key, &profile).map(drop)
    }).unwrap());
    let rig = mapping(&source, &approved).unwrap().retarget.unwrap();
    composition::import(&approved, &source, &rows(0), true).unwrap().apply(&mut approved, true).unwrap();
    compare_frames(&source, &reopen(&approved), &rig, []);
}

#[test]
fn matching_rigs_fold_unskinned_helper_and_spine_in_all_three_paths() {
    let mut raw = test_rig(1., 0., 0.).source_structure().json().clone();
    raw["nodes"][1]["children"][0] = json!(17);
    raw["nodes"].as_array_mut().unwrap().push(json!({"name":"Helper","children":[2]}));
    let mut source = crate::data::tests::test_scene(&raw);
    let mut target = source.clone();
    let mut clip = source.new_imported_clip("同姿辅助父骨");
    rotate(&mut clip, &source, 17, Vec3::Y);
    rotate(&mut clip, &source, 2, Vec3::Z);
    source.clips.push(clip);
    let source = Arc::new(source);
    let rig = mapping(&source, &target).unwrap().retarget.unwrap();
    assert_eq!(rig.mapping.pair(2).unwrap().bridges, [17]);
    composition::import(&target, &source, &rows(0), true).unwrap().apply(&mut target, true).unwrap();
    let saved = reopen(&target);
    compare_frames(&source, &saved, &rig, []);
    // 两条非交换旋转的乘法顺序不能靠三个入口同时漏掉父骨而误过。
    let actual = sampled_local(&saved.nodes, &saved.clips[0].channels, 1.);
    let expected = Quat::from_rotation_y(1.) * Quat::from_rotation_z(1.);
    assert!(actual[2].rotation.abs_diff_eq(expected, 1e-5));
}

#[test]
fn unnamed_skin_joint_needs_a_role_or_an_authorized_pair_even_with_the_same_index() {
    let mut raw = test_rig(1., 0., 0.).source_structure().json().clone();
    raw["nodes"][9]["children"] = json!([17]);
    raw["nodes"].as_array_mut().unwrap().push(json!({"translation":[0.1, 0., 0.]}));
    raw["skins"][0]["joints"].as_array_mut().unwrap().push(json!(17));
    let mut source = crate::data::tests::test_scene(&raw);
    let target = source.clone();
    let mut clip = source.new_imported_clip("无名手指");
    rotate(&mut clip, &source, 17, Vec3::X);
    source.clips.push(clip);
    let mut plan = Plan::read(&source, &target).unwrap();
    let mapping = plan.mapping().unwrap();
    assert!(mapping.pair(17).is_none());
    assert!(mapping.coverage([17]).unwrap_err().contains("映射"));
    assert!(composition::import(&target, &source, &rows(0), true).is_err());
    let row = plan.rows.iter().position(|r| r.chosen[0] == Some(17)).unwrap();
    plan.assign(row, 1, Some(17));
    assert_eq!(plan.mapping().unwrap().pair(17).unwrap().target, 17);
    raw["nodes"][17]["extras"] = json!({"feathriseJoint":"RightHandThumb1"});
    let explicit = crate::data::tests::test_scene(&raw);
    let mapped = Plan::read(&explicit, &explicit).unwrap().mapping().unwrap();
    assert_eq!(mapped.pair(17).unwrap().target, 17);
}
