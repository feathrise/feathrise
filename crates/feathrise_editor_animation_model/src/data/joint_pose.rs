//! 动画采样和手工骨架编辑按同一父链计算世界坐标，静置时只缓存关节所需的父空间。
use super::{Node, PreviewJoint};
use bevy::prelude::{Mat4, Quat, Transform, Vec3};

pub fn normalized_rotation(value: [f32; 4]) -> Quat {
    let quaternion = Quat::from_array(value);
    if quaternion.is_finite() && quaternion.length_squared() > 1e-12 {
        quaternion.normalize()
    } else {
        Quat::IDENTITY
    }
}

impl Node {
    pub fn rest_transform(&self) -> Transform {
        Transform {
            translation: Vec3::from_array(self.translation),
            rotation: normalized_rotation(self.rotation),
            scale: Vec3::from_array(self.scale),
        }
    }
}

pub(super) fn rest_parents(nodes: &[Node], joints: &[PreviewJoint]) -> Vec<Mat4> {
    if joints.is_empty() { return Vec::new(); }
    let local: Vec<_> = nodes.iter().map(Node::rest_transform).collect();
    let world = world_matrices_under(nodes, &local, Mat4::IDENTITY);
    joints.iter().map(|joint| nodes[joint.node].parent.and_then(|i| world.get(i).copied()).unwrap_or(Mat4::IDENTITY)).collect()
}

/// 后台按完整父链求解，不要求文件内父节点排在关节前面。
pub fn world_matrices_under(nodes: &[Node], local: &[Transform], root: Mat4) -> Vec<Mat4> {
    let mut world = vec![Mat4::IDENTITY; nodes.len()];
    let mut state = vec![0u8; nodes.len()];
    let mut chain = Vec::new();
    for start in 0..nodes.len() {
        if state[start] == 2 {
            continue;
        }
        let mut cursor = start;
        loop {
            if state[cursor] != 0 {
                break;
            }
            state[cursor] = 1;
            chain.push(cursor);
            match nodes[cursor].parent.filter(|parent| *parent < nodes.len()) {
                Some(parent) if state[parent] == 0 => cursor = parent,
                _ => break,
            }
        }
        while let Some(index) = chain.pop() {
            let parent = nodes[index]
                .parent
                .filter(|parent| *parent < nodes.len() && state[*parent] == 2);
            world[index] =
                parent.map_or(root, |parent| world[parent]) * local[index].to_matrix();
            state[index] = 2; // 非法环的首个节点安全当作根，读入器仍负责向作者报告源问题。
        }
    }
    world
}
