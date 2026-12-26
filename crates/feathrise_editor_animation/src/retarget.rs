//! 外部动作按人形部位映射，校正静置姿势和局部轴，保留角色比例并原地播放。

pub(crate) use feathrise_editor_animation_model::retarget::Plan;
use feathrise_editor_animation_model::retarget::CORE_JOINTS;
#[cfg(test)]
mod import_tests;

use super::{
    data::{AnimationDocument, Node},
    preview::world_matrices,
    types::SkeletonMapping,
};
use feathrise_editor_animation_model::{media::AssetPreviewModelBounds, retarget::{JointCorrection, RetargetTarget, RigRetarget}};
use bevy::prelude::*;
use std::{collections::HashMap, sync::Arc};

#[cfg(test)]
const PREFIX: &str = "mixamorig:";

pub(super) struct RestFrame {
    pub(super) local: Vec<Transform>,
    pub(super) world: Vec<Mat4>,
}

impl RestFrame {
    pub(super) fn new(nodes: &[Node]) -> Self {
        let local: Vec<_> = nodes
            .iter()
            .map(|node| Transform {
                translation: Vec3::from_array(node.translation),
                rotation: Quat::from_array(node.rotation),
                scale: Vec3::from_array(node.scale),
            })
            .collect();
        let world = world_matrices(nodes, &local);
        Self { local, world }
    }

    pub(super) fn rotation(&self, index: usize) -> Result<Quat, String> {
        let matrix = self.world[index];
        // 只有正比例且无剪切的骨架能用四元数转换局部轴。拒绝镜像或退化变换，避免产生反向蒙皮。
        let axes = [
            matrix.x_axis.truncate(),
            matrix.y_axis.truncate(),
            matrix.z_axis.truncate(),
        ];
        let lengths = Vec3::new(axes[0].length(), axes[1].length(), axes[2].length());
        let max = lengths.max_element();
        if !lengths.is_finite()
            || lengths.min_element() <= 1e-8
            || max - lengths.min_element() > max * 0.001
            || matrix.determinant() <= 0.0
        {
            return Err("骨架的镜像、非等比缩放或退化变换需要先应用到源模型".into());
        }
        let basis = Mat3::from_cols(
            axes[0] / lengths.x,
            axes[1] / lengths.y,
            axes[2] / lengths.z,
        );
        if basis
            .x_axis
            .dot(basis.y_axis)
            .abs()
            .max(basis.y_axis.dot(basis.z_axis).abs())
            .max(basis.z_axis.dot(basis.x_axis).abs())
            > 0.001
        {
            return Err("骨架含剪切变换，无法安全重定向".into());
        }
        Ok(Quat::from_mat3(&basis).normalize())
    }

    pub(super) fn position(&self, index: usize) -> Vec3 {
        self.world[index].w_axis.truncate()
    }
}

pub(super) fn named_bones(
    nodes: &[Node],
    include: impl Fn(usize) -> bool,
) -> Result<HashMap<String, usize>, String> {
    let names = feathrise_editor_animation_model::retarget::joint_map(
        nodes.iter().enumerate().filter(|(i, _)| include(*i)).map(|(i, n)| (i, n.name.as_str()))
    )?;
    for name in CORE_JOINTS {
        if !names.contains_key(*name) {
            return Err(format!("当前人形骨架缺少 {name}"));
        }
    }
    Ok(names)
}

pub(super) fn lateral<K: std::borrow::Borrow<str> + Eq + std::hash::Hash>(
    rest: &RestFrame, names: &HashMap<K, usize>,
) -> Option<Vec3> {
    let delta = rest.position(names["LeftArm"]) - rest.position(names["RightArm"]);
    Vec3::new(delta.x, 0.0, delta.z).try_normalize()
}

fn facing(
    source: &RestFrame,
    target: &RestFrame,
    source_names: &HashMap<&str, usize>,
    target_names: &HashMap<&str, usize>,
) -> Result<Quat, String> {
    let a = lateral(source, source_names).ok_or("源骨架的两肩无法确定朝向")?;
    let b = lateral(target, target_names).ok_or("角色骨架的两肩无法确定朝向")?;
    // 180° 时仍限定绕 glTF 的竖直轴，不让通用最短弧把角色倒转。
    Ok(Quat::from_rotation_y(a.cross(b).y.atan2(a.dot(b))))
}

pub(super) fn mapping(
    source: &AnimationDocument,
    target: &AnimationDocument,
) -> Result<SkeletonMapping, String> {
    mapped(source, target, &Plan::read(source, target)?)
}

pub(super) fn mapped(source: &AnimationDocument, target: &AnimationDocument, plan: &Plan)
    -> Result<SkeletonMapping, String>
{
    let (_, target_bounds) = target.scene_skin();
    let [source_names, target_names] = plan.resolve()?;
    let s = RestFrame::new(&source.nodes);
    let t = RestFrame::new(&target.nodes);
    let facing = facing(&s, &t, &source_names, &target_names)?;
    let mut offsets = vec![None; source.nodes.len()];
    let mut source_to_target = vec![None; source.nodes.len()];
    let mut names = HashMap::new();
    let mut primary = vec![None; source.nodes.len()];
    let mut matched_target = vec![false; target.nodes.len()];
    for (&name, &index) in &source_names {
        source_to_target[index] = Some(target_names[name]);
        matched_target[target_names[name]] = true;
    }
    // 只比较实际匹配的最近祖先。肩部、脊柱等额外辅助关节保持原层级，静置方向计入前置校正。
    let mut ancestors = vec![None; source.nodes.len()];
    let mut bridges = vec![Vec::new(); source.nodes.len()];
    for (&name, &index) in &source_names {
        let target_index = target_names[name];
        let mut parent = source.nodes[index].parent;
        while let Some(i) = parent.filter(|&i| source_to_target[i].is_none()) {
            bridges[index].push(i);
            parent = source.nodes[i].parent;
        }
        let mut target_parent = target.nodes[target_index].parent;
        while let Some(i) = target_parent.filter(|&i| !matched_target[i]) {
            target_parent = target.nodes[i].parent;
        }
        if parent.and_then(|p| source_to_target[p]) != target_parent {
            return Err(format!("关节 {name} 的父级与动作骨架不兼容"));
        }
        ancestors[index] = parent;
        if let Some(parent) = parent {
            bridges[index].reverse();
            // 省略颈骨的角色仍以头部延续躯干轴，不能因一侧肩膀在文件里排得更早就把整条脊柱转向它。
            let axial = matches!(name, "Spine" | "Spine1" | "Spine2" | "Neck" | "Head"
                | "LeftHandMiddle1" | "RightHandMiddle1");
            let priority = (!axial, name);
            if primary[parent].is_none_or(|(_, _, old)| priority < old) {
                primary[parent] = Some((index, target_names[name], priority));
            }
        } else {
            bridges[index].clear(); // 外包装静置变换已计入朝向，不搬入角色根运动。
        }
    }
    for (&name, &index) in &source_names {
        let target_index = target_names[name];
        let source_rotation = s.rotation(index)?;
        let target_rotation = t.rotation(target_index)?;
        let swing = primary[index]
            .and_then(|(source_child, target_child, _)| {
                let a = (t.position(target_child) - t.position(target_index)).try_normalize()?;
                let b = (s.position(source_child) - s.position(index)).try_normalize()?;
                Some(Quat::from_rotation_arc(a, facing * b))
            })
            .unwrap_or(Quat::IDENTITY);
        // 目标世界转动 = 朝向 × 源世界转动 × 静止偏移。静止关节线校正让 T 姿势
        // 的手臂不把 A 姿势的下垂角重复叠加；骨骼长度仍来自目标的本地位移。
        offsets[index] =
            Some(source_rotation.inverse() * facing.inverse() * swing * target_rotation);
        names.insert(target.nodes[target_index].name.clone(), index);
    }
    let mut corrections = vec![None; source.nodes.len()];
    for (&name, &index) in &source_names {
        let Some(after) = offsets[index] else {
            continue;
        };
        let target_index = target_names[name];
        let source_parent = source.nodes[index].parent;
        let before = if let Some(parent) = ancestors[index] {
            let target_parent = target.nodes[target_index].parent.ok_or("映射关节缺少模型父级")?;
            let target_ancestor = source_to_target[parent].ok_or("映射关节缺少模型祖先")?;
            t.rotation(target_parent)?.inverse() * t.rotation(target_ancestor)?
                * offsets[parent].ok_or("缺少祖先轴向")?.inverse()
        } else {
            let source_parent = source_parent.map_or(Ok(Quat::IDENTITY), |p| s.rotation(p))?;
            let target_parent = target.nodes[target_index]
                .parent
                .map_or(Ok(Quat::IDENTITY), |p| t.rotation(p))?;
            // 包装根只参与坐标基线，忽略其动画位移与缩放。父骨偏移抵消后采样只需两个四元数。
            target_parent.inverse() * facing * source_parent
        };
        corrections[index] = Some(JointCorrection {
            rest: t.local[target_index],
            before,
            after,
        });
    }
    // 同一份贡献表既判断能否试播，也过滤适配粘贴。避免整批动作逐段重建父链索引。
    let mut contributing: Vec<_> = source_to_target.iter().map(Option::is_some).collect();
    for &i in bridges.iter().flatten() { contributing[i] = true; }
    let clips = source
        .clips
        .iter()
        .map(|clip| {
            clip.channels
                .iter()
                .any(|channel| channel.path == "rotation" && !channel.keys.is_empty() && contributing[channel.node])
        })
        .collect::<Vec<_>>();
    if !clips.iter().any(|supports| *supports) {
        return Err("动作文件没有可重定向的人形旋转通道".into());
    }

    let mut minimum = Vec3::splat(f32::INFINITY);
    let mut maximum = Vec3::splat(f32::NEG_INFINITY);
    let mut include = |point: Vec3| {
        if point.is_finite() {
            minimum = minimum.min(point);
            maximum = maximum.max(point);
        }
    };
    for &index in target_names.values() {
        include(t.position(index));
    }
    for (index, lower, upper) in target_bounds {
        for x in [lower.x, upper.x] {
            for y in [lower.y, upper.y] {
                for z in [lower.z, upper.z] {
                    include(t.world[index].transform_point3(Vec3::new(x, y, z)));
                }
            }
        }
    }
    let margin = Vec3::splat(((maximum - minimum).max_element() * 0.06).max(0.005));
    let rig = RigRetarget {
        corrections,
        clips,
        target: Some(RetargetTarget { nodes: target.nodes.clone(), rest: t.local,
            source_to_target, bridges, contributing, omitted: plan.omitted.clone() }),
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

#[cfg(test)]
pub(super) mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn relative_rotation_preserves_target_length_scale_and_calibrates_arm_angle() {
        let rest = Transform::from_translation(Vec3::new(0.65, -0.32, 0.0))
            .with_rotation(Quat::from_rotation_z(-0.45))
            .with_scale(Vec3::splat(1.2));
        let correction = JointCorrection {
            rest,
            before: Quat::IDENTITY,
            // 目标 A 姿势静止轴转到源 T 姿势后，源下垂角只会应用一次。
            after: Quat::from_rotation_z(0.45) * rest.rotation,
        };
        let rig = RigRetarget {
            corrections: vec![None, Some(correction)],
            clips: vec![true, false],
            target: None,
            bounds: AssetPreviewModelBounds {
                minimum: Vec3::ZERO,
                maximum: Vec3::ONE,
            },
        };
        let source = Transform::from_translation(Vec3::X * 3.0)
            .with_rotation(Quat::from_rotation_z(-0.9))
            .with_scale(Vec3::splat(0.01));
        let corrected = rig.sample(&[Transform::IDENTITY, source]);
        assert_eq!(corrected.len(), 1);
        let (source_index, pose) = corrected[0];
        assert_eq!(source_index, 1);
        assert_eq!(pose.translation, rest.translation);
        assert_eq!(pose.scale, rest.scale);
        assert!(pose.rotation.abs_diff_eq(source.rotation, 1e-5));
        assert!(rig.supports(0));
        assert!(!rig.supports(1));
    }

    pub(crate) fn test_rig(scale: f32, yaw: f32, arm_angle: f32) -> AnimationDocument {
        let joint = |name, children: &[usize], at: Vec3, rotation: Quat| {
            json!({
                "name": format!("{PREFIX}{name}"),
                "children": children,
                "translation": (at / scale).to_array(),
                "rotation": rotation.to_array(),
            })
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
        super::super::data::tests::test_scene(&json!({
            "asset": {"version": "2.0"},
            "nodes": nodes,
            "scenes": [{"nodes":[0,16]}],
            "skins": [{"joints": (1..16).collect::<Vec<_>>()}],
            "meshes": [{"primitives":[{"attributes":{"POSITION":0}}]}],
            "accessors": [{"min":[-1.0,0.0,-0.5],"max":[1.0,2.0,0.5]}],
        }))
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
        assert_eq!(rig.target.as_ref().unwrap().source_to_target[4], Some(5));
        let mut local = RestFrame::new(&source.nodes).local;
        local[4].rotation = Quat::from_rotation_z(-0.8);
        let source = Arc::new(source);
        let mut pose = Pose { document: Arc::downgrade(&source), clip: 0, draft: None, time: 0.0,
            world: world_matrices(&source.nodes, &local), local, materials: Default::default(), morph_weights: default(), model_local: None,
            rig: Default::default(), model_world: None, skeleton: Arc::from([]), bounds: rig.bounds };
        apply_retarget(&mut pose, &rig);
        let target_world = pose.model_world.as_ref().unwrap();
        let parent = target.nodes[5].parent.unwrap();
        let corrected = pose.model_local.as_ref().unwrap().iter().find(|(source, _)| *source == 4).unwrap().1;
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
        let mapping = mapping(&source,&target).unwrap().retarget.unwrap();
        let row = [ContentSpan { kind:ContentKind::Animation, first:0, last:0 }];
        let Edit::AppendClips {clips,..} = composition::import(&target,&source,&row,true).unwrap() else { panic!() };
        let exported = &clips[0];
        for time in [0.,0.21,0.57,0.84,1.] {
            let mut local = RestFrame::new(&source.nodes).local;
            local[4].rotation=Quat::from_slice(&source.clips[0].channels[0].sample(time));
            for (i, expected) in mapping.sample(&local) {
                let actual = exported.channels.iter().find(|c| c.node_name == source.nodes[i].name).unwrap().sample(time);
                assert!(Quat::from_slice(&actual).abs_diff_eq(expected.rotation,1e-5));
                assert_eq!(expected.translation.to_array(),target.nodes[i].translation);
            }
        }
    }

    #[test]
    fn mapping_accepts_large_skeleton_with_a_high_index_joint() {
        use super::super::data::Keyframe;

        let mut source = test_rig(1.0, 0.0, 0.0);
        let mut target = test_rig(1.0, 0.0, 0.0);
        let head = source.nodes[3].clone();
        source.nodes[3].name = "FormerHead".into();
        let auxiliary = Node { name: "Auxiliary".into(), parent: None, translation: [0.0; 3],
            rotation: [0.0, 0.0, 0.0, 1.0], scale: [1.0; 3] };
        source.nodes.resize(8194, auxiliary.clone());
        target.nodes.resize(8194, auxiliary);
        let high_joint = source.nodes.len();
        source.nodes.push(head);
        let mut clip = source.new_imported_clip("高编号骨骼动作");
        clip.push_transform_channel(high_joint, &source.nodes[high_joint].name, "rotation", [0.0, 1.0]
            .into_iter().map(|time| Keyframe { time, value: Quat::IDENTITY.to_array().into(),
                in_tangent: vec![], out_tangent: vec![] }).collect()).unwrap();
        source.clips.push(clip);

        let mapped = mapping(&source, &target).unwrap();
        assert_eq!(mapped.names["mixamorig:Head"], high_joint);
        let rig = mapped.retarget.unwrap();
        assert!(rig.corrections[high_joint].is_some());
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
        let corrected = retarget.sample(&sample);
        assert_eq!(corrected[0].0, 1);
        assert_eq!(corrected[0].1.translation, Vec3::Y);
        let mut local = RestFrame::new(&target.nodes).local;
        for (index, corrected) in corrected {
            // 此夹具的两份文档使用同一节点顺序。
            local[index] = corrected;
        }
        let world = world_matrices(&target.nodes, &local);
        let arm = world[5].w_axis.truncate() - world[4].w_axis.truncate();
        assert!(arm.abs_diff_eq(lower_arm * Vec3::X * 0.26, 1e-5));
        assert!(retarget.bounds.maximum.y > 2.0);
        target.nodes[5].parent = Some(2);
        assert!(mapping(&source, &target).is_err());
    }
}
