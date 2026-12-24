//! 手柄、步态、锁脚及持久约束共用同一套两节骨链求解。
use crate::{data::AnimationDocument, types::PoseChain};
use bevy::prelude::*;

/// 父空间可包含实例变换。先消去该矩阵再求解，场景内编辑不把摆放变换写进 GLB。
pub fn chain(
    document: &AnimationDocument,
    end: usize,
    local: &[Transform],
    world: &[Mat4],
    root: Mat4,
) -> Result<PoseChain, String> {
    let parent = |node: usize| {
        document.nodes.get(node).and_then(|node| node.parent).ok_or("请选择手腕、脚掌等具有两级父骨的末端")
    };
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
    if !parent.is_finite() || !parent.inverse().is_finite() {
        return Err("IK 父空间不可逆".into());
    }
    let local = nodes.map(|i| local[i]);
    let scale = local[0].scale;
    if scale.min_element() <= 0. || !scale.abs_diff_eq(Vec3::splat(scale.x), scale.x * 1e-5) {
        return Err("两节 IK 要求上段骨骼采用正的均匀缩放".into());
    }
    if (scale * local[1].translation).try_normalize().is_none()
        || (local[1].scale * local[2].translation).try_normalize().is_none()
    {
        return Err("IK 链包含零长度骨骼，请选择另一末端".into());
    }
    Ok(PoseChain { nodes, local, parent })
}

/// 锁脚逐帧可能只修正很小的角度，保留叉积中的角度，避免点积舍入到 1 时直接丢掉微调。
pub fn align(from: Vec3, to: Vec3) -> Quat {
    let cross = from.cross(to);
    if let Some(axis) = cross.try_normalize() {
        Quat::from_axis_angle(axis, cross.length().atan2(from.dot(to)))
    } else {
        Quat::from_rotation_arc(from, to)
    }
}

/// 在可达的两个球面交圈上取弯曲点，双骨和多节骨链共用同一余弦定理。
pub(super) fn bend_point(axis: Vec3, pole: Vec3, distance: f32, a: f32, b: f32) -> Vec3 {
    let along = ((a - b) * (a + b) / distance + distance) * 0.5;
    let height = (a * a - along * along).max(0.).sqrt();
    axis * along + pole * height
}

/// 余弦定理求肘或膝的位置。沿用当前弯曲平面，伸直时取骨骼局部 Z 轴在目标法平面的投影。
/// 超出可达球壳时拖动停在边界，锁脚则明确拒绝整段，不能通过拉长骨骼掩盖打滑。
pub fn solve(chain: PoseChain, goal: Vec3) -> Result<([Transform; 2], bool), String> {
    solve_with_pole(chain, goal, None)
}

/// 由静置姿势生成步态时膝盖可能完全伸直，显式使用角色前方确定弯曲平面。
pub fn solve_with_pole(
    chain: PoseChain,
    goal: Vec3,
    pole: Option<Vec3>,
) -> Result<([Transform; 2], bool), String> {
    let [mut upper, mut middle, end] = chain.local;
    let first = upper.rotation * (upper.scale * middle.translation);
    let lower = middle.rotation * (middle.scale * end.translation);
    let second = upper.rotation * (upper.scale * lower);
    let (a, b) = (first.length(), second.length());
    let target = chain.parent.inverse().transform_point3(goal) - upper.translation;
    let wanted = target.length();
    if !wanted.is_finite() || !(a + b).is_finite() {
        return Err("IK 目标超出浮点范围".into());
    }
    let distance = wanted.clamp((a - b).abs(), a + b);
    let clamped = (wanted - distance).abs() > (a + b) * 1e-5;
    let old_axis = (first + second).try_normalize().unwrap_or_else(|| first.normalize());
    let axis = target.try_normalize().unwrap_or(old_axis);
    let knee = if distance == 0. {
        first
    } else {
        let bend = first.reject_from_normalized(old_axis);
        let pole = if let Some(direction) = pole {
            chain
                .parent
                .inverse()
                .transform_vector3(direction)
                .reject_from_normalized(axis)
                .try_normalize()
                .ok_or("膝盖方向与腿轴重合，请调整步幅或抬脚高度")?
        } else if bend.length_squared() > a * a * 1e-10 {
            align(old_axis, axis) * bend.normalize()
        } else {
            (upper.rotation * Vec3::Z)
                .reject_from_normalized(axis)
                .try_normalize()
                .unwrap_or_else(|| axis.any_orthonormal_vector())
        };
        bend_point(axis, pole, distance, a, b)
    };
    upper.rotation = (align(first.normalize(), knee.normalize()) * upper.rotation).normalize();
    let desired_lower = upper.rotation.inverse() * (axis * distance - knee);
    middle.rotation = (align(lower.normalize(), desired_lower.normalize()) * middle.rotation).normalize();
    if !upper.rotation.is_finite() || !middle.rotation.is_finite() {
        return Err("IK 未求得有效姿势".into());
    }
    Ok(([upper, middle], clamped))
}
