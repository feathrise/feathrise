//! 动画采样和手工骨架编辑按同一父链计算世界坐标，静置时只缓存关节所需的父空间。
use super::{Channel, Node, PreviewJoint};
use bevy::prelude::{Mat4, Quat, Transform, Vec3};

/// 通道插值与 glTF 作者面板共用同一实现，防止保存值和预览值使用不同曲线规则。
pub fn sampled_local(nodes: &[Node], channels: &[Channel], time: f32) -> Vec<Transform> {
    let mut local: Vec<_> = nodes.iter().map(Node::rest_transform).collect();
    for channel in channels {
        if !matches!(channel.path.as_str(), "translation" | "scale" | "rotation") { continue; }
        let Some(transform) = local.get_mut(channel.node) else {
            continue;
        };
        sample_channel(transform, channel, time);
    }
    local
}

/// 轨迹只需要祖先链，完整姿势和局部采样仍使用同一通道插值与四元数规则。
pub fn sample_channel(transform: &mut Transform, channel: &Channel, time: f32) {
    let value = channel.sample(time);
    if value.iter().any(|value| !value.is_finite()) { return; }
    match (channel.path.as_str(), value.as_slice()) {
        ("translation", [x, y, z]) => transform.translation = Vec3::new(*x, *y, *z),
        ("scale", [x, y, z]) => transform.scale = Vec3::new(*x, *y, *z),
        ("rotation", [x, y, z, w]) => transform.rotation = normalized_rotation([*x, *y, *z, *w]),
        _ => {}
    }
}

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

/// 直接传入的关节也要属于同一份节点表。仅真正的根关节使用单位父空间。
pub fn rest_parents(nodes: &[Node], joints: &[PreviewJoint]) -> Result<Vec<Mat4>, String> {
    if joints.is_empty() { return Ok(Vec::new()); }
    let local: Vec<_> = nodes.iter().map(Node::rest_transform).collect();
    let world = world_matrices_under(nodes, &local, Mat4::IDENTITY);
    joints.iter().map(|joint| {
        match nodes.get(joint.node).ok_or("关节引用的节点不存在")?.parent {
            Some(parent) => world.get(parent).copied().ok_or_else(|| "关节的父节点不存在".into()),
            None => Ok(Mat4::IDENTITY),
        }
    }).collect()
}

/// 后台按完整父链求解，不要求文件内父节点排在关节前面。
pub fn world_matrices_under(nodes: &[Node], local: &[Transform], root: Mat4) -> Vec<Mat4> {
    feathrise_scene_content::humanoid::retarget::world_matrices_under(|i| nodes[i].parent, &local[..nodes.len()], root)
}
