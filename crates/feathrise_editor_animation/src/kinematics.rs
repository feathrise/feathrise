//! 公共动画工作台的两节 IK。手柄只读按下时的三个关节，区间锁脚与镜像沿用动画后台任务。

use super::{data::{AnimationDocument, Clip, skeleton_mirror}, preview::{sampled_local, world_matrices},
    types::{FootAnchor, PoseChain, PoseDraft, PoseProperty}};
use bevy::prelude::*;
use std::{collections::HashSet, sync::atomic::AtomicBool};

/// 父空间可包含实例变换。先消去该矩阵再求解，场景内编辑不把摆放变换写进 GLB。
pub(super) fn chain(document: &AnimationDocument, end: usize, local: &[Transform],
    world: &[Mat4], root: Mat4) -> Result<PoseChain, String>
{
    let parent = |node: usize| document.nodes.get(node).and_then(|node| node.parent)
        .ok_or("请选择手腕、脚掌等具有两级父骨的末端");
    let middle = parent(end)?;
    let upper = parent(middle)?;
    let nodes = [upper, middle, end];
    if nodes.iter().any(|&i| !document.can_animate_node(i) || i >= local.len()) {
        return Err("IK 关节缺少可编辑的局部变换".into());
    }
    let parent = match document.nodes[upper].parent {
        Some(i) => *world.get(i).ok_or("IK 上段的父空间缺失")?,
        None => root,
    };
    if !parent.is_finite() || !parent.inverse().is_finite() { return Err("IK 父空间不可逆".into()); }
    let local = nodes.map(|i| local[i]);
    let scale = local[0].scale;
    if scale.min_element() <= 0. || !scale.abs_diff_eq(Vec3::splat(scale.x), scale.x * 1e-5) {
        return Err("两节 IK 要求上段骨骼采用正的均匀缩放".into());
    }
    if (scale * local[1].translation).try_normalize().is_none()
        || (local[1].scale * local[2].translation).try_normalize().is_none() {
        return Err("IK 链包含零长度骨骼，请选择另一末端".into());
    }
    Ok(PoseChain { nodes, local, parent })
}

/// 锁脚逐帧可能只修正很小的角度，保留叉积中的角度，避免点积舍入到 1 时直接丢掉微调。
pub(super) fn align(from: Vec3, to: Vec3) -> Quat {
    let cross = from.cross(to);
    if let Some(axis) = cross.try_normalize() {
        Quat::from_axis_angle(axis, cross.length().atan2(from.dot(to)))
    } else {
        Quat::from_rotation_arc(from, to)
    }
}

/// 余弦定理求肘或膝的位置。沿用当前弯曲平面，伸直时取骨骼局部 Z 轴在目标法平面的投影。
/// 超出可达球壳时拖动停在边界，锁脚则明确拒绝整段，不能通过拉长骨骼掩盖打滑。
pub(super) fn solve(chain: PoseChain, goal: Vec3) -> Result<([Transform; 2], bool), String> {
    solve_with_pole(chain, goal, None)
}

/// 由静置姿势生成步态时膝盖可能完全伸直，显式使用角色前方确定弯曲平面。
pub(super) fn solve_with_pole(chain: PoseChain, goal: Vec3, pole: Option<Vec3>) -> Result<([Transform; 2], bool), String> {
    let [mut upper, mut middle, end] = chain.local;
    let first = upper.rotation * (upper.scale * middle.translation);
    let lower = middle.rotation * (middle.scale * end.translation);
    let second = upper.rotation * (upper.scale * lower);
    let (a, b) = (first.length(), second.length());
    let target = chain.parent.inverse().transform_point3(goal) - upper.translation;
    let wanted = target.length();
    if !wanted.is_finite() || !(a + b).is_finite() { return Err("IK 目标超出浮点范围".into()); }
    let distance = wanted.clamp((a - b).abs(), a + b);
    let clamped = (wanted - distance).abs() > (a + b) * 1e-5;
    let old_axis = (first + second).try_normalize().unwrap_or_else(|| first.normalize());
    let axis = target.try_normalize().unwrap_or(old_axis);
    let knee = if distance == 0. {
        first
    } else {
        let bend = first.reject_from_normalized(old_axis);
        let pole = if let Some(direction) = pole {
            chain.parent.inverse().transform_vector3(direction).reject_from_normalized(axis)
                .try_normalize().ok_or("膝盖方向与腿轴重合，请调整步幅或抬脚高度")?
        } else if bend.length_squared() > a * a * 1e-10 {
            align(old_axis, axis) * bend.normalize()
        } else {
            (upper.rotation * Vec3::Z).reject_from_normalized(axis).try_normalize()
                .unwrap_or_else(|| axis.any_orthonormal_vector())
        };
        let along = ((a - b) * (a + b) / distance + distance) * 0.5;
        let height = (a * a - along * along).max(0.).sqrt();
        axis * along + pole * height
    };
    upper.rotation = (align(first.normalize(), knee.normalize()) * upper.rotation).normalize();
    let desired_lower = upper.rotation.inverse() * (axis * distance - knee);
    middle.rotation = (align(lower.normalize(), desired_lower.normalize()) * middle.rotation).normalize();
    if !upper.rotation.is_finite() || !middle.rotation.is_finite() { return Err("IK 未求得有效姿势".into()); }
    Ok(([upper, middle], clamped))
}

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
    let first = (left as f64 * fps as f64).ceil() as usize;
    let last = (right as f64 * fps as f64).floor() as usize;
    let mut times = vec![left, right];
    times.try_reserve(last.saturating_sub(first).saturating_add(1)).map_err(|_| "无法分配锁脚帧表")?;
    times.extend((first..=last).map(|frame| (frame as f64 / fps as f64) as f32));
    for channel in &clip.channels {
        if ancestors.contains(&channel.node) && PoseProperty::from_path(&channel.path).is_some() {
            times.extend(channel.keys.iter().map(|key| key.time).filter(|&t| t > left && t < right));
        }
    }
    times.sort_unstable_by(f32::total_cmp);
    times.dedup();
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
    let pairs = skeleton_mirror(indices.iter().map(|&i|
        (nodes[i].name.as_str(), bind[i].transform_point3(Vec3::ZERO))), &AtomicBool::new(false))?;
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
