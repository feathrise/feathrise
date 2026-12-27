//! 跨来源预览、骨链合成、显式映射和多片段落盘必须使用同一组目标关节。
use super::{*, tests::test_rig};
use crate::{composition, data::{Clip, ContentKind, ContentSpan, Keyframe}, resources::Edit};
use std::path::Path;

mod preview_paste;

fn rotate(clip: &mut Clip, doc: &AnimationDocument, i: usize, axis: Vec3) {
    let keys = [0., 1.].map(|time| Keyframe {
        time, value: Quat::from_axis_angle(axis, time).to_array().into(),
        in_tangent: vec![], out_tangent: vec![],
    });
    clip.push_transform_channel(i, &doc.nodes[i].name, "rotation", keys.into()).unwrap();
}

fn rows(last: usize) -> [ContentSpan; 1] {
    [ContentSpan { kind: ContentKind::Animation, first: 0, last }]
}

fn reopen(doc: &AnimationDocument) -> AnimationDocument {
    AnimationDocument::from_glb_bytes(Path::new("导出.glb"), doc.encode().unwrap()).unwrap()
}

#[test]
fn character_definition_survives_reopen_for_motion_ik_mirror_retarget_and_weights() {
    use feathrise_editor_animation_model::retarget::matched_joints;
    let target = test_rig(1., 0., 0.);
    let custom = target.edit_structure(|draft| {
        draft.rename_node(4, "Motor_A")?;
        draft.rename_node(7, "J_Bip_R_UpperArm")
    }).unwrap();
    let mut plan = Plan::definition(&custom, true).unwrap();
    assert!(plan.joint_definition(&custom).unwrap_err().contains("LeftArm"));
    let row = plan.rows.iter().position(|r| r.role == "LeftArm").unwrap();
    plan.assign(row, 1, Some(7));
    assert!(plan.joint_definition(&custom).unwrap_err().contains("RightArm"));
    plan.assign(row, 1, Some(4));
    let right = plan.rows.iter().position(|r| r.role == "RightArm").unwrap();
    plan.assign(right, 1, Some(7));
    let changes = plan.joint_definition(&custom).unwrap();
    let mut source = reopen(&custom.edit_structure(|draft| {
        assert!(draft.set_joint_definition(&plan.choices[1], &changes)?);
        Ok(())
    }).unwrap());
    assert_eq!(source.nodes[4].name, "Motor_A");
    assert_eq!(Plan::definition(&source, true).unwrap().joint_definition(&source).unwrap(), changes);
    assert!(Plan::definition(&source, false).unwrap().joint_definition(&source).is_err());
    // 原动作生成器会校验四肢的两节 IK 拓扑。原始模型和动画通道名称均保持不变。
    crate::motion::generate(&source, Default::default()).unwrap();
    let mut clip = source.new_imported_clip("挥臂");
    rotate(&mut clip, &source, 4, Vec3::Z);
    let mirrored = crate::kinematics::mirror(&source, &clip, 1., None).unwrap();
    assert!(mirrored.get(7).unwrap().transform.rotation.abs_diff_eq(Quat::from_rotation_z(-1.), 1e-5));
    source.clips.push(clip);
    assert_eq!(mapping(&source, &target).unwrap().names["mixamorig:LeftArm"], 4);
    assert_eq!(matched_joints(&source, &target).unwrap()[&4], 4);
    assert_eq!(matched_joints(&target, &source).unwrap()[&4], 4);
}

#[test]
fn standalone_definition_rejects_crossed_limb_chains_but_skips_helper_bones() {
    let mut doc = test_rig(0.01, std::f32::consts::PI, -0.45);
    // 被手臂辅助骨隔开的手腕仍属于同一条父链，判断不依赖角色朝向或站姿。
    let mut helper = doc.nodes[6].clone();
    helper.name = "twist".into();
    doc.nodes[6].parent = Some(doc.nodes.len());
    doc.nodes.push(helper);
    for (other, index) in [("RightHand", 9), ("LeftFoot", 12)] {
        let mut plan = Plan::definition(&doc, true).unwrap();
        assert!(plan.joint_definition(&doc).is_ok());
        let hand = plan.rows.iter().position(|row| row.role == "LeftHand").unwrap();
        let swap = plan.rows.iter().position(|row| row.role == other).unwrap();
        plan.assign(hand, 1, Some(index));
        plan.assign(swap, 1, Some(6));
        let error = plan.joint_definition(&doc).unwrap_err();
        assert!(error.contains("LeftHand") && error.contains("LeftForeArm"), "{error}");
    }
}

#[test]
fn clearing_optional_neck_rechecks_fallback_without_persisting_the_automatic_match() {
    use serde_json::json;
    let mut glb = test_rig(1., 0., 0.).source_structure().json().clone();
    glb["nodes"].as_array_mut().unwrap().push(json!({"name":"Neck"}));
    glb["skins"][0]["joints"].as_array_mut().unwrap().push(json!(17));
    glb["nodes"][4]["children"] = json!([5,17]); // 颈骨误在手臂下。
    let invalid = crate::data::tests::test_scene(&glb);
    let mut plan = Plan::definition(&invalid, true).unwrap();
    let row = plan.rows.iter().position(|row| row.role == "Neck").unwrap();
    plan.assign(row, 1, None);
    assert!(plan.joint_definition(&invalid).unwrap_err().contains("Neck"));
    glb["nodes"][4]["children"] = json!([5]);
    glb["nodes"][2]["children"] = json!([17,4,7]);
    glb["nodes"][17]["children"] = json!([3]);
    let valid = crate::data::tests::test_scene(&glb);
    let mut plan = Plan::definition(&valid, true).unwrap();
    plan.assign(row, 1, None);
    assert_eq!(plan.defined_joints(&valid).unwrap()["Neck"], 17);
    assert!(!plan.joint_definition(&valid).unwrap().contains_key(&17));
}

#[test]
fn partial_skins_preserve_custom_assignments_and_match_non_humanoid_bones() {
    use feathrise_editor_animation_model::retarget::matched_joints;
    let skin = |nodes: serde_json::Value| crate::data::tests::test_scene(&serde_json::json!({
        "asset":{"version":"2.0"}, "nodes":nodes, "scenes":[{"nodes":[0,1,2]}],
        "meshes":[{"primitives":[]}], "skins":[{"joints":[0,1]}]
    }));
    let a = skin(serde_json::json!([
        {"name":"Cape.03"}, {"name":"Aux","extras":{"feathriseJoint":"LeftHandMiddle1"}}, {"mesh":0,"skin":0}
    ]));
    let b = skin(serde_json::json!([
        {"name":"DEF-middle_01.L"}, {"name":"Cape.03"}, {"mesh":0,"skin":0}
    ]));
    for reuse in [true, false] {
        let plan = Plan::definition(&a, reuse).unwrap();
        assert!(plan.rows.iter().any(|r| r.role == "LeftHandMiddle1" && r.chosen[1] == Some(1)));
        assert!(plan.joint_definition(&a).is_err());
    }
    assert_eq!(matched_joints(&a, &b).unwrap(), HashMap::from([(0,1), (1,0)]));
}

#[test]
fn common_names_and_saved_manual_pair_are_shared_by_preview_and_batch_paste() {
    let mut source = test_rig(0.01, 0.8, 0.);
    let target = test_rig(1., 0., -0.45);
    for (i, name) in [(1, "pelvis"), (4, "upperarm_l"), (5, "DEF-forearm.L"), (9, "customWrist")] {
        source.nodes[i].name = name.into();
    }
    for (name, index, axis) in [("起招", 4, Vec3::Z), ("收招", 9, Vec3::Y)] {
        let mut clip = source.new_imported_clip(name);
        rotate(&mut clip, &source, index, axis);
        source.clips.push(clip);
    }
    assert!(mapping(&source, &target).err().unwrap().contains("RightHand"));
    let mut plan = Plan::read(&source, &target).unwrap();
    let row = plan.rows.iter().position(|pair| pair.role == "RightHand").unwrap();
    plan.assign(row, 0, Some(9));
    let changed = target.edit_structure(|structure| {
        let profile = plan.profile(&source, &target);
        assert!(structure.set_humanoid_profile(&plan.key, &profile)?);
        assert!(!structure.set_humanoid_profile(&plan.key, &profile)?);
        Ok(())
    }).unwrap();
    let mut target = reopen(&changed);
    let rig = mapping(&source, &target).unwrap().retarget.unwrap();
    assert!(rig.supports(0) && rig.supports(1));
    let edit = composition::import(&target, &source, &rows(1), true).unwrap();
    edit.apply(&mut target, true).unwrap();
    assert_eq!(target.clips.len(), 2);
    edit.apply(&mut target, false).unwrap();
    assert!(target.clips.is_empty());
    edit.apply(&mut target, true).unwrap();
    let saved = reopen(&target);
    assert!(Plan::read(&source, &saved).unwrap().saved);
    for (clip, index) in [(0, 4), (1, 9)] {
        let actual = saved.clips[clip].channels.iter().find(|c| c.node == index).unwrap();
        assert_eq!(actual.node_name, target.nodes[index].name);
        let mut local = RestFrame::new(&source.nodes).local;
        local[index].rotation = Quat::from_slice(&source.clips[clip].channels[0].sample(0.41));
        let expected = rig.mapping.sample(&local).unwrap().into_iter().find(|p| p.source == index).unwrap().local;
        assert!(Quat::from_slice(&actual.sample(0.41)).abs_diff_eq(expected.rotation, 1e-5));
    }
}

#[test]
fn spine_alignment_uses_head_before_shoulders_regardless_of_node_order() {
    let mut target = test_rig(1., 0., 0.);
    target.nodes[4].translation[1] -= 0.1;
    for swapped in [false, true] {
        let mut source = test_rig(1., 0., 0.);
        // 头和左手都是叶节点，调整它们在文件中的顺序不改变肩、头、脊柱之间的关系。
        if swapped { source.nodes.swap(3, 6); }
        let mut clip = source.new_imported_clip("抬手");
        rotate(&mut clip, &source, 4, Vec3::Z);
        source.clips.push(clip);
        let rig = mapping(&source, &target).unwrap().retarget.unwrap();
        let rest = RestFrame::new(&source.nodes);
        let spine = rig.mapping.sample(&rest.local).unwrap().into_iter().find(|p| p.source == 2).unwrap().local;
        assert!(spine.rotation.abs_diff_eq(Quat::IDENTITY, 1e-5), "{swapped}");
    }
}

#[test]
fn stale_optional_pair_rejects_the_whole_batch_until_explicitly_cleared() {
    let mut source = test_rig(1., 0., 0.);
    let target = test_rig(1., 0., 0.);
    for name in ["正常", "带包装骨"] {
        let mut clip = source.new_imported_clip(name);
        rotate(&mut clip, &source, 3, Vec3::Y);
        if name == "带包装骨" { rotate(&mut clip, &source, 0, Vec3::Z); }
        source.clips.push(clip);
    }
    let plan = Plan::read(&source, &target).unwrap();
    let save = |previous: &str| {
        let mut profile = plan.profile(&source, &target);
        profile.get_mut("Wrapper").unwrap()[1] = previous.into();
        reopen(&target.edit_structure(|draft| draft.set_humanoid_profile(&plan.key, &profile).map(|_| ())).unwrap())
    };
    // 目标关节改名或删除后不能借旧方案吞掉第二个片段的旋转轨。
    let stale = save("已删除的包装骨");
    assert!(composition::import(&stale, &source, &rows(0), true).is_ok());
    let preview = mapping(&source, &stale).unwrap().retarget.unwrap();
    assert!(preview.supports(0) && !preview.supports(1));
    let error = composition::import(&stale, &source, &rows(1), true).err().unwrap();
    assert_eq!(preview.clips[1].as_ref().unwrap_err(), &error);
    assert!(error.contains("Wrapper"), "{error}");
    assert!(stale.clips.is_empty());
    let mut approved = save("");
    assert!(mapping(&source, &approved).unwrap().retarget.unwrap().supports(1));
    let edit = composition::import(&approved, &source, &rows(1), true).unwrap();
    edit.apply(&mut approved, true).unwrap();
    assert_eq!(approved.clips.len(), 2);
    edit.apply(&mut approved, false).unwrap();
    assert!(approved.clips.is_empty());
    let cancelled = std::sync::Weak::new();
    assert!(composition::import_batch(&approved, &source, &rows(1), true, &cancelled).err().unwrap().contains("取消"));
}

#[test]
fn retarget_folds_rotating_spine_helpers_without_changing_the_target_hierarchy() {
    let mut source = test_rig(1., 0., 0.);
    let target = test_rig(1., 0., 0.);
    let mut helper = source.nodes[2].clone();
    helper.name = "胸椎".into();
    helper.parent = Some(2);
    let helper_index = source.nodes.len();
    source.nodes[3].parent = Some(helper_index);
    source.nodes.push(helper);
    let mut clip = source.new_imported_clip("转头");
    rotate(&mut clip, &source, 3, Vec3::Y);
    rotate(&mut clip, &source, helper_index, Vec3::Z);
    source.clips.push(clip);

    let rig = mapping(&source, &target).unwrap().retarget.unwrap();
    for stepped in [false, true] {
        if stepped { source.clips[0].channels[1].interpolation = "STEP".into(); }
        let Edit::AppendClips { clips, .. } = composition::import(&target, &source, &rows(0), true).unwrap() else { panic!() };
        let channel = clips[0].channels.iter().find(|c| c.node == 3).unwrap();
        for t in [0., 0.13, 0.45, 0.52, 0.99, 1.0f32.next_down(), 1.] {
            let mut local = RestFrame::new(&source.nodes).local;
            for c in &source.clips[0].channels { local[c.node].rotation = Quat::from_slice(&c.sample(t)); }
            let expected = rig.mapping.sample(&local).unwrap().into_iter().find(|p| p.source == 3).unwrap().local.rotation;
            let actual = Quat::from_slice(&channel.sample(t));
            assert!((actual - expected).length() < 0.001, "{t} {stepped}");
        }
    }
    assert_eq!(target.nodes[3].parent, Some(2));
    // 删除辅助骨最后一个关键帧后，尚在草稿中的空轨应回到静置值，不能采样空数组。
    source.clips[0].channels[1].keys.clear();
    let Edit::AppendClips { clips, .. } = composition::import(&target, &source, &rows(0), true).unwrap()
        else { panic!() };
    let channel = clips[0].channels.iter().find(|c| c.node == 3).unwrap();
    assert_eq!(channel.keys.len(), 2);
    source.clips[0].channels[0].keys.clear();
    assert!(mapping(&source, &target).is_err());
}
