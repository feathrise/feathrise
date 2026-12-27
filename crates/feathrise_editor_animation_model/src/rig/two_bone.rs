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
    feathrise_scene_content::rig::pose_chain(
        end, local, world, root,
        |i| document.nodes.get(i).and_then(|n| n.parent),
        |i| document.can_animate_node(i),
    )
}
