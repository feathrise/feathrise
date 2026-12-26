//! 公共动画工作台的两节 IK。手柄只读按下时的三个关节，区间锁脚与镜像沿用动画后台任务。

use super::{data::{AnimationDocument, Clip, skeleton_mirror}, preview::{sampled_local, world_matrices},
    types::{FootAnchor, PoseDraft, PoseProperty}};
use bevy::prelude::*;
use std::{collections::HashSet, sync::atomic::AtomicBool};

pub(super) use feathrise_editor_animation_model::rig::two_bone::{align, chain, solve, solve_with_pole};

/// 锁脚烘焙覆盖用户帧率、两端精确秒值和所有祖先的区间内原键。只写上腿、小腿、脚掌旋转。
pub(super) fn lock(document: &AnimationDocument, index: usize, anchor: &FootAnchor, end: f32,
    fps: u32) -> Result<Vec<(f32, PoseDraft)>, String>
{
    let (node, start) = (anchor.node, anchor.time);
    if !start.is_finite() || !end.is_finite() || start < 0. || end < 0. || start == end || fps == 0 {
        return Err("请为锁脚选择两个不同的有效帧".into());
    }
    let sample = |document: &AnimationDocument, time| {
        let clip = document.clips.get(index).ok_or("锁脚动作已改变")?;
        let local = sampled_local(&document.nodes, &clip.channels, time);
        let world = world_matrices(&document.nodes, &local);
        chain(document, node, &local, &world, Mat4::IDENTITY)
    };
    let initial = sample(&anchor.document, start)?;
    let clip = document.clips.get(index).ok_or("锁脚动作已改变")?;
    let sole = initial.local.iter().fold(initial.parent, |world, bone| world * bone.to_matrix());
    let target = sole.transform_point3(Vec3::ZERO);
    let orientation = sole.to_scale_rotation_translation().1.normalize();
    let mut ancestors = HashSet::new();
    let mut cursor = Some(node);
    while let Some(index) = cursor {
        if !ancestors.insert(index) { return Err("锁脚目标的骨骼层级成环".into()); }
        cursor = document.nodes.get(index).ok_or("锁脚目标骨骼已变化")?.parent;
    }
    let (left, right) = (start.min(end), start.max(end));
    let times = clip.bake_times(left, right, f64::from(fps), |node| ancestors.contains(&node), &AtomicBool::new(false))?;
    times.into_iter().map(|time| {
        let current = sample(document, time)?;
        let ([upper, middle], outside) = solve(current, target)?;
        if outside { return Err(format!("锁脚目标在 {time:.3} 秒超出两节骨长，请调整骨盆或缩短区间")); }
        let parent = current.parent.to_scale_rotation_translation().1.normalize();
        let mut foot = current.local[2];
        foot.rotation = ((parent * upper.rotation * middle.rotation).inverse() * orientation).normalize();
        let mut draft = PoseDraft::default();
        for (node, transform) in current.nodes.into_iter().zip([upper, middle, foot]) {
            // 锁脚承诺保持原位置和朝向。不能在求解后静默截断角度，造成脚掌滑移。
            let limited = document.constrain_rotation(node, transform.rotation);
            if limited.dot(transform.rotation).abs() < 1. - 1e-6 {
                return Err(format!("锁脚在 {time:.3} 秒与关节旋转限制冲突，整段未写入"));
            }
            draft.set(node, transform, PoseProperty::Rotation);
        }
        Ok((time, draft))
    }).collect()
}

/// 左右同时从同一份未翻转的姿势读取。先减去静置姿势，再在两侧父空间之间反射偏移，
/// 保留左右不同的骨轴、默认关节角和骨长，不依赖模型恰好沿世界 X 轴对称。
pub(super) fn mirror(document: &AnimationDocument, clip: &Clip, time: f32,
    draft: Option<&PoseDraft>) -> Result<PoseDraft, String>
{
    let nodes = &document.nodes;
    let rest = sampled_local(nodes, &[], 0.);
    let bind = world_matrices(nodes, &rest);
    let mut pose = sampled_local(nodes, &clip.channels, time);
    let mut animated: HashSet<_> = clip.channels.iter()
        .filter_map(|c| Some((c.node, PoseProperty::from_path(&c.path)?))).collect();
    if let Some(draft) = draft {
        for (i, value) in draft.iter() {
            *pose.get_mut(i).ok_or("临时姿势的目标骨骼已变化")? = value.transform;
            animated.extend(PoseProperty::ALL.into_iter().filter(|&p| value.contains(p)).map(|p| (i, p)));
        }
    }
    let joints = document.skin_preview_topology();
    let indices: Vec<_> = if joints.is_empty() { (0..nodes.len()).collect() }
        else { joints.iter().map(|joint| joint.node).collect() };
    let pairs = skeleton_mirror(document.source_structure(), indices.iter().map(|&i|
        (i, nodes[i].name.as_str(), bind[i].transform_point3(Vec3::ZERO))), &AtomicBool::new(false))?;
    let (center, axis) = pairs.plane.ok_or("未找到可配对的左右骨骼，请检查 Left/Right 或 .L/.R 名称")?;
    let reflect = |v: Vec3| v - 2. * axis.dot(v) * axis;
    let parent = |node: usize| nodes[node].parent.map_or(Mat4::IDENTITY, |p| bind[p]);
    let mut result = draft.cloned().unwrap_or_default();
    let mut changed = false;
    for (row, &to) in indices.iter().enumerate() {
        let from = match pairs.opposite[row] {
            Some(other) => indices[other],
            // 仅翻转中面上的无配对关节，不误改只存在一侧的饰物。
            None if (bind[to].transform_point3(Vec3::ZERO) - center).dot(axis).abs() <= 1e-5 => to,
            None => continue,
        };
        let mut value = pose[to];
        let (a, b) = (parent(from), parent(to));
        for property in PoseProperty::ALL {
            if !animated.contains(&(from, property)) && !animated.contains(&(to, property)) { continue; }
            if !a.is_finite() || !b.inverse().is_finite() || !a.inverse().is_finite() {
                return Err("镜像骨骼的静置父空间不可逆".into());
            }
            match property {
                PoseProperty::Translation => {
                    let offset = a.transform_vector3(pose[from].translation - rest[from].translation);
                    value.translation = rest[to].translation + b.inverse().transform_vector3(reflect(offset));
                }
                PoseProperty::Rotation => {
                    let source = a.to_scale_rotation_translation().1.normalize();
                    let target = b.to_scale_rotation_translation().1.normalize();
                    let delta = pose[from].rotation * rest[from].rotation.inverse();
                    // 四元数虚部是轴向量，反射时额外取负，使结果保持右手旋转。
                    let vector = -(target.inverse() * reflect(source * delta.xyz()));
                    value.rotation = (Quat::from_xyzw(vector.x, vector.y, vector.z, delta.w) * rest[to].rotation).normalize();
                }
                PoseProperty::Scale => {
                    value.scale = rest[to].scale * (pose[from].scale / rest[from].scale);
                }
            }
            if !value.is_finite() { return Err("镜像姿势包含无效变换".into()); }
            result.set(to, value, property);
            changed = true;
        }
    }
    if !changed { return Err("当前姿势没有可镜像的骨骼通道".into()); }
    Ok(result)
}
