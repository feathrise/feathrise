//! 手柄、步态、锁脚及持久约束共用同一套两节骨链求解。
use crate::{data::AnimationDocument, types::PoseChain};
use bevy::prelude::*;
pub use feathrise_scene_content::two_bone::{align, bend_point, solve, solve_with_pole, solve_world};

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
    let chain = PoseChain { nodes, local: nodes.map(|i| local[i]), parent };
    chain.validate()?;
    Ok(chain)
}
