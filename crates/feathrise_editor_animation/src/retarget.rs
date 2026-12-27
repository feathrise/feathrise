//! 外部动作按人形部位映射，校正静置姿势和局部轴，保留角色比例并原地播放。

pub(crate) use feathrise_editor_animation_model::retarget::Plan;
#[cfg(test)]
mod import_tests;

use super::{
    data::{AnimationDocument, Node},
    preview::world_matrices,
    types::SkeletonMapping,
};
use feathrise_editor_animation_model::{
    media::AssetPreviewModelBounds,
    retarget::{RigRetarget, sdk},
};
use bevy::prelude::*;
use std::{collections::HashMap, sync::Arc};

pub(super) struct RestFrame {
    pub(super) local: Vec<Transform>,
    pub(super) world: Vec<Mat4>,
}

impl RestFrame {
    pub(super) fn new(nodes: &[Node]) -> Self {
        let local: Vec<_> = nodes.iter().map(Node::rest_transform).collect();
        let world = world_matrices(nodes, &local);
        Self { local, world }
    }

    pub(super) fn rotation(&self, index: usize) -> Result<Quat, String> {
        sdk::rotation_of(self.world[index])
    }

    pub(super) fn position(&self, index: usize) -> Vec3 {
        self.world[index].w_axis.truncate()
    }
}

pub(super) fn lateral<K: std::borrow::Borrow<str> + Eq + std::hash::Hash>(
    rest: &RestFrame, names: &HashMap<K, usize>,
) -> Option<Vec3> {
    sdk::lateral(rest.position(names["LeftArm"]), rest.position(names["RightArm"]))
}

pub(super) fn mapping(
    source: &AnimationDocument,
    target: &AnimationDocument,
) -> Result<SkeletonMapping, String> {
    let plan = Plan::read(source, target)?;
    let mapping = plan.mapping()?;
    // 一个坏片段不应挡住其余动作。支持状态和实际缺失关节由 SDK 按每段有效旋转轨给出。
    let clips: Vec<_> = source.clips.iter().map(|clip| clip.check_rotation_coverage(&mapping)).collect();
    if !clips.iter().any(Result::is_ok) {
        return Err(clips.into_iter().find_map(Result::err)
            .unwrap_or_else(|| "动作文件没有可重定向的人形旋转通道".into()));
    }
    let target_world = mapping.target.world();
    let mut names = HashMap::with_capacity(mapping.pairs().len());
    let mut minimum = Vec3::splat(f32::INFINITY);
    let mut maximum = Vec3::splat(f32::NEG_INFINITY);
    let mut include = |point: Vec3| {
        if point.is_finite() {
            minimum = minimum.min(point);
            maximum = maximum.max(point);
        }
    };
    for pair in mapping.pairs() {
        names.insert(target.nodes[pair.target].name.clone(), pair.source);
        include(target_world[pair.target].w_axis.truncate());
    }
    for (index, lower, upper) in plan.target_bounds {
        for x in [lower.x, upper.x] {
            for y in [lower.y, upper.y] {
                for z in [lower.z, upper.z] {
                    include(target_world[index].transform_point3(Vec3::new(x, y, z)));
                }
            }
        }
    }
    let margin = Vec3::splat(((maximum - minimum).max_element() * 0.06).max(0.005));
    let rig = RigRetarget {
        mapping,
        clips,
        bounds: AssetPreviewModelBounds {
            minimum: minimum - margin,
            maximum: maximum + margin,
        },
    };
    Ok(SkeletonMapping {
        names,
        retarget: Some(Arc::new(rig)),
        embedded_nodes: Default::default(),
    })
}

/// 单测直接读取骨架，实窗将同一层级与蒙皮槽接入正式 GLB 夹具。
#[cfg(any(test, feature = "validation", feature = "runtime_test_support"))]
pub(crate) fn test_rig_scene(scale: f32, yaw: f32, arm_angle: f32) -> serde_json::Value {
    use serde_json::json;
    let joint = |name, children: &[usize], at: Vec3, rotation: Quat| {
        let mut node = json!({
            "name": format!("mixamorig:{name}"),
            "translation": (at / scale).to_array(),
            "rotation": rotation.to_array(),
        });
        // glTF 的 children 一旦存在就必须至少包含一个子节点。
        if !children.is_empty() { node["children"] = json!(children); }
        node
    };
    let identity = Quat::IDENTITY;
    let nodes = vec![
        json!({"name":"Wrapper", "children":[1], "scale":[scale,scale,scale], "rotation":Quat::from_rotation_y(yaw).to_array()}),
        joint("Hips", &[2, 10, 13], Vec3::Y, identity),
        joint("Spine", &[3, 4, 7], Vec3::Y * 0.4, identity),
        joint("Head", &[], Vec3::Y * 0.4, identity),
        joint(
            "LeftArm",
            &[5],
            Vec3::X * 0.2,
            Quat::from_rotation_z(arm_angle),
        ),
        joint("LeftForeArm", &[6], Vec3::X * 0.34, identity),
        joint("LeftHand", &[], Vec3::X * 0.28, identity),
        joint(
            "RightArm",
            &[8],
            Vec3::NEG_X * 0.2,
            Quat::from_rotation_z(-arm_angle),
        ),
        joint("RightForeArm", &[9], Vec3::NEG_X * 0.34, identity),
        joint("RightHand", &[], Vec3::NEG_X * 0.28, identity),
        joint("LeftUpLeg", &[11], Vec3::X * 0.12, identity),
        joint("LeftLeg", &[12], Vec3::NEG_Y * 0.42, identity),
        joint("LeftFoot", &[], Vec3::NEG_Y * 0.42, identity),
        joint("RightUpLeg", &[14], Vec3::NEG_X * 0.12, identity),
        joint("RightLeg", &[15], Vec3::NEG_Y * 0.42, identity),
        joint("RightFoot", &[], Vec3::NEG_Y * 0.42, identity),
        json!({"name":"Body", "mesh":0, "skin":0}),
    ];
    json!({
        "asset": {"version": "2.0"},
        "nodes": nodes,
        "scenes": [{"nodes":[0,16]}],
        "skins": [{"joints": (1..16).collect::<Vec<_>>()}],
        "meshes": [{"primitives":[{"attributes":{"POSITION":0}}]}],
        "accessors": [{"min":[-1.0,0.0,-0.5],"max":[1.0,2.0,0.5]}],
    })
}

#[cfg(any(test, feature = "runtime_test_support"))]
pub(super) mod tests {
    use super::*;

    #[test]
    fn rig_fixture_omits_children_on_leaf_nodes() {
        let scene = test_rig_scene(0.01, 0.8, 0.);
        for (index, node) in scene["nodes"].as_array().unwrap().iter().enumerate() {
            if matches!(index, 3 | 6 | 9 | 12 | 15 | 16) {
                assert!(node.get("children").is_none());
            } else {
                assert!(!node["children"].as_array().unwrap().is_empty());
            }
        }
    }

    #[test]
    fn relative_rotation_preserves_target_length_scale_and_calibrates_arm_angle() {
        let source = test_rig(1., 0., 0.);
        let mut target = test_rig(1., 0., -0.45);
        target.nodes[4].scale = [1.2; 3];
        let mapping = Plan::read(&source, &target).unwrap().mapping().unwrap();
        let mut local = mapping.source.local().to_vec();
        local[4] = Transform::from_translation(Vec3::X * 3.0)
            .with_rotation(Quat::from_rotation_z(-0.9))
            .with_scale(Vec3::splat(0.01));
        let pose = mapping.sample(&local).unwrap().into_iter().find(|p| p.source == 4).unwrap();
        assert_eq!(pose.target, 4);
        let rest = target.nodes[4].rest_transform();
        assert_eq!(pose.local.translation, rest.translation);
        assert_eq!(pose.local.scale, rest.scale);
        assert!(pose.local.rotation.abs_diff_eq(local[4].rotation, 1e-5));
    }

    pub(crate) fn test_rig(scale: f32, yaw: f32, arm_angle: f32) -> AnimationDocument {
        super::super::data::tests::test_scene(&test_rig_scene(scale, yaw, arm_angle))
    }

    #[test]
    fn retargeted_world_uses_target_node_order_and_rest_ancestors() {
        use super::super::{data::Keyframe, preview::{apply_retarget, world_matrices}};
        use feathrise_editor_animation_model::preview::Pose;
        let mut source = test_rig(0.01, std::f32::consts::PI, 0.0);
        let mut target = test_rig(1.0, 0.0, -0.45);
        // 同一骨架的两个文件可按不同顺序存储节点；父关系也随目标索引重排。
        target.nodes.swap(4, 5);
        for node in &mut target.nodes {
            node.parent = node.parent.map(|parent| match parent { 4 => 5, 5 => 4, other => other });
        }
        let mut clip = source.new_imported_clip("抬臂");
        clip.push_transform_channel(4, &source.nodes[4].name, "rotation", vec![Keyframe {
            time: 0.0, value: Quat::from_rotation_z(-0.8).to_array().into(), in_tangent: vec![], out_tangent: vec![],
        }]).unwrap();
        source.clips.push(clip);
        let rig = mapping(&source, &target).unwrap().retarget.unwrap();
        assert_eq!(rig.mapping.pair(4).unwrap().target, 5);
        assert_eq!(rig.mapping.source_for_target(5), Some(4));
        let mut local = RestFrame::new(&source.nodes).local;
        local[4].rotation = Quat::from_rotation_z(-0.8);
        let source = Arc::new(source);
        let mut pose = Pose { document: Arc::downgrade(&source), clip: 0, draft: None, time: 0.0,
            world: world_matrices(&source.nodes, &local), local, materials: Default::default(), morph_weights: default(), model_local: None,
            rig: Default::default(), model_world: None, skeleton: Arc::from([]), bounds: rig.bounds };
        apply_retarget(&mut pose, &rig).unwrap();
        let target_world = pose.model_world.as_ref().unwrap();
        let parent = target.nodes[5].parent.unwrap();
        let corrected = pose.model_local.as_ref().unwrap().iter().find(|p| p.source == 4).unwrap().local;
        assert!(target_world[5].abs_diff_eq(target_world[parent] * corrected.to_matrix(), 1e-5));
        assert!(!target_world[5].abs_diff_eq(pose.world[5], 1e-3));
    }

    #[test]
    fn exported_cubic_rotation_matches_preview_between_keys_and_preserves_target_pose() {
        use super::super::{composition, data::{ContentKind, ContentSpan, Keyframe}, resources::Edit};
        let mut source = test_rig(0.01, std::f32::consts::PI, 0.0);
        let target = test_rig(1.0, 0.0, -0.45);
        let mut clip = source.new_imported_clip("抬臂");
        let tangent = vec![0.13,-0.19,0.73,0.04];
        clip.push_transform_channel(4, &source.nodes[4].name, "rotation", [0.,1.].into_iter().map(|time|
            Keyframe { time, value: Quat::from_rotation_z(-0.85*time).to_array().into(), in_tangent:tangent.clone(), out_tangent:tangent.clone() }
        ).collect()).unwrap();
        clip.channels[0].interpolation = "CUBICSPLINE".into();
        source.clips.push(clip);
        let rig = mapping(&source,&target).unwrap().retarget.unwrap();
        let row = [ContentSpan { kind:ContentKind::Animation, first:0, last:0 }];
        let Edit::AppendClips {clips,..} = composition::import(&target,&source,&row,true).unwrap() else { panic!() };
        let exported = &clips[0];
        for time in [0.,0.21,0.57,0.84,1.] {
            let mut local = RestFrame::new(&source.nodes).local;
            local[4].rotation=Quat::from_slice(&source.clips[0].channels[0].sample(time));
            for expected in rig.mapping.sample(&local).unwrap() {
                let actual = exported.channels.iter().find(|c| c.node == expected.target).unwrap().sample(time);
                assert!(Quat::from_slice(&actual).abs_diff_eq(expected.local.rotation,1e-5));
                assert_eq!(expected.local.translation.to_array(),target.nodes[expected.target].translation);
            }
        }
    }

    #[test]
    fn mapping_accepts_large_skeleton_with_a_high_index_joint() {
        use super::super::data::Keyframe;
        use serde_json::json;

        // 高编号也必须在原 GLB 中有真实名称、父级和蒙皮引用，不能用内存显示名冒充已命名关节。
        let mut raw = test_rig(1., 0., 0.).source_structure().json().clone();
        let high_joint = 8194;
        raw["nodes"].as_array_mut().unwrap().resize(high_joint + 1, json!({"name":"Auxiliary"}));
        let target = crate::data::tests::test_scene(&raw);
        raw["nodes"].as_array_mut().unwrap().swap(3, high_joint);
        raw["nodes"][2]["children"][0] = json!(high_joint);
        raw["skins"][0]["joints"][2] = json!(high_joint);
        let mut source = crate::data::tests::test_scene(&raw);
        let mut clip = source.new_imported_clip("高编号骨骼动作");
        clip.push_transform_channel(high_joint, &source.nodes[high_joint].name, "rotation", [0.0, 1.0]
            .into_iter().map(|time| Keyframe { time, value: Quat::IDENTITY.to_array().into(),
                in_tangent: vec![], out_tangent: vec![] }).collect()).unwrap();
        source.clips.push(clip);

        let mapped = mapping(&source, &target).unwrap();
        assert_eq!(mapped.names["mixamorig:Head"], high_joint);
        let rig = mapped.retarget.unwrap();
        assert_eq!(rig.mapping.pair(high_joint).unwrap().target, 3);
        assert!(rig.supports(0));
    }

    #[test]
    fn fitted_a_pose_uses_source_t_pose_motion_without_copying_root_motion_or_bone_length() {
        let mut source = test_rig(0.01, std::f32::consts::PI, 0.0);
        let mut target = test_rig(1.0, 0.0, -0.45);
        target.nodes[5].translation[0] = 0.26;
        source.clips = super::super::data::tests::test_document().clips;
        source.clips[0].channels.clear(); // 保留原 GLB 序号，跳过仅含不支持通道的片段。
        let rotation = &mut source.clips[1].channels[0];
        rotation.node = 4;
        rotation.path = "rotation".into();
        let lower_arm = Quat::from_rotation_z(-0.9);
        for key in &mut rotation.keys {
            key.value = lower_arm.to_array().to_vec();
        }
        let mapped = mapping(&source, &target).unwrap();
        let retarget = mapped.retarget.unwrap();
        assert!(!retarget.supports(0) && retarget.supports(1));
        assert_eq!(mapped.names.len(), 15);

        let mut sample = RestFrame::new(&source.nodes).local;
        sample[1].translation.x += 80.0;
        sample[4].rotation = lower_arm;
        sample[5].translation = Vec3::X * 90.0;
        let corrected = retarget.mapping.sample(&sample).unwrap();
        assert_eq!(corrected[0].source, 1);
        assert_eq!(corrected[0].local.translation, Vec3::Y);
        let mut local = retarget.mapping.target.local().to_vec();
        for joint in corrected {
            local[joint.target] = joint.local;
        }
        let world = world_matrices(&target.nodes, &local);
        let arm = world[5].w_axis.truncate() - world[4].w_axis.truncate();
        assert!(arm.abs_diff_eq(lower_arm * Vec3::X * 0.26, 1e-5));
        assert!(retarget.bounds.maximum.y > 2.0);
        target.nodes[5].parent = Some(2);
        assert!(mapping(&source, &target).is_err());
    }
}
