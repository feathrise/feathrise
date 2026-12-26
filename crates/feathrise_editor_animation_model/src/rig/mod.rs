//! 持久骨骼约束只在动画后台姿势中求值。预览和烘焙都基于原始 FK 采样，失败时保留整帧输入。

mod chain;
mod dynamics;
mod graph;
#[cfg(test)]
mod tests;
pub mod two_bone;

use crate::data::{AnimationDocument, GlbStructure, JointLimit, RigConstraint, RigKind};
use bevy::prelude::*;
pub use graph::{channels, dependencies, validate};
pub(crate) use graph::{driven, preserve_chains};
use std::sync::Arc;

/// 主线程交接后台姿势时只复制共享引用。图或文档换代后，弹簧不能接续上一版速度。
#[derive(Clone, Debug, Default)]
pub struct RigState {
    plan: Option<Arc<graph::Plan>>,
    springs: Arc<dynamics::Springs>,
}

/// 首帧、跳帧、换片段或回退传入 dt=0，将弹簧对齐到当帧目标。连续预览和烘焙传入秒数。
pub fn solve(
    document: &AnimationDocument,
    constraints: &[RigConstraint],
    local: &mut [Transform],
    state: &mut RigState,
    dt: f32,
) -> Result<(), String> {
    if !dt.is_finite() || dt < 0. {
        return Err("骨骼约束采样间隔必须为非负有限秒数".into());
    }
    if local.len() != document.nodes.len() {
        return Err("骨架和姿势的节点数不一致".into());
    }
    if constraints.is_empty() {
        *state = RigState::default();
        return Ok(());
    }
    let plan = graph::Plan::prepare(document, constraints, state.plan.as_ref())?;
    let continuous = state.plan.as_ref().is_some_and(|old| Arc::ptr_eq(old, &plan));
    let mut frame = Frame {
        document,
        pose: local.to_vec(),
        world: vec![Mat4::IDENTITY; local.len()],
        rest: &plan.rest,
        previous: &state.springs,
        next: dynamics::Springs::default(),
        dt: if continuous { dt } else { 0. },
    };
    for step in &plan.steps {
        let i = step.node;
        let parent = document.nodes[i].parent.map_or(Mat4::IDENTITY, |p| frame.world[p]);
        for op in &step.operations {
            frame
                .apply(op, constraints[op.row], parent)
                .map_err(|e| format!("第 {} 条约束：{e}", op.row + 1))?;
        }
        frame.world[i] = parent * frame.pose[i].to_matrix();
    }
    local.copy_from_slice(&frame.pose);
    state.springs = Arc::new(frame.next);
    state.plan = Some(plan);
    Ok(())
}

struct Frame<'a> {
    document: &'a AnimationDocument,
    pose: Vec<Transform>,
    world: Vec<Mat4>,
    rest: &'a [Mat4],
    previous: &'a dynamics::Springs,
    next: dynamics::Springs,
    dt: f32,
}

impl Frame<'_> {
    fn apply(&mut self, op: &graph::Operation, c: RigConstraint, parent: Mat4) -> Result<(), String> {
        let target = self.world[c.target];
        let goal = target.w_axis.truncate();
        let node = c.node;
        let mut value = self.pose[node];
        match c.kind {
            RigKind::TwoBoneIk { .. } | RigKind::ChainIk { length: 2 } => {
                let chain = two_bone::chain(self.document, node, &self.pose, &self.world, Mat4::IDENTITY)?;
                let pole = match c.kind {
                    RigKind::TwoBoneIk { pole: Some(i) } => Some(
                        self.world[i].w_axis.truncate() - parent.transform_point3(chain.local[0].translation),
                    ),
                    _ => None,
                };
                let (result, _) = two_bone::solve_with_pole(chain, goal, pole)?;
                for (&i, value) in op.driven.iter().zip(result) {
                    self.write(i, c, value)?;
                }
                return Ok(());
            }
            RigKind::ChainIk { .. } => {
                let rotations =
                    chain::rotations(&op.driven, node, &self.pose, inverse(parent)?.transform_point3(goal))?;
                for (&i, rotation) in op.driven.iter().zip(rotations) {
                    self.write(i, c, Transform::from_rotation(rotation))?;
                }
                return Ok(());
            }
            RigKind::Twist { axis, length } => {
                let axis = axis.normalize();
                let delta = self.document.nodes[c.target].rest_transform().rotation.inverse()
                    * self.pose[c.target].rotation;
                let angle = JointLimit::twist_radians(delta, axis).unwrap_or(0.);
                let short =
                    (angle + std::f32::consts::PI).rem_euclid(std::f32::consts::TAU) - std::f32::consts::PI;
                for &i in &op.driven {
                    let rest = self.document.nodes[i].rest_transform().rotation;
                    let old =
                        JointLimit::twist_radians(rest.inverse() * self.pose[i].rotation, axis).unwrap_or(0.);
                    // 只替换原有扭转分量，保留 FK 的侧摆与弯曲。
                    let rotation =
                        self.pose[i].rotation * Quat::from_axis_angle(axis, short / length as f32 - old);
                    self.write(i, c, Transform::from_rotation(rotation))?;
                }
                return Ok(());
            }
            RigKind::Parent => {
                // 目标变换附加在静置相对矩阵上，绑定时保留原偏移。
                let offset = inverse(self.rest[c.target])? * self.rest[node];
                value = GlbStructure::decompose_node_matrix(inverse(parent)? * target * offset)?;
            }
            RigKind::Copy { rotation: false, scale: false, .. } => {
                value.translation = inverse(parent)?.transform_point3(goal);
            }
            RigKind::Copy { .. } => {
                value = GlbStructure::decompose_node_matrix(inverse(parent)? * target)?;
            }
            RigKind::Aim { axis } => {
                let from = (value.rotation * (value.scale * axis)).try_normalize().ok_or("朝向轴缩放为零")?;
                let to = (inverse(parent)?.transform_point3(goal) - value.translation)
                    .try_normalize()
                    .ok_or("朝向目标与受约束关节位置重合")?;
                value.rotation = (two_bone::align(from, to) * value.rotation).normalize();
            }
            RigKind::Spring { .. } => {
                let position = self.next.follow(self.previous, op.row, c, goal, self.dt)?;
                value.translation = inverse(parent)?.transform_point3(position);
            }
        }
        self.write(node, c, value)
    }

    fn write(&mut self, node: usize, c: RigConstraint, value: Transform) -> Result<(), String> {
        let [translation, rotation, scale] = graph::mask(c.kind);
        let pose = &mut self.pose[node];
        if translation {
            pose.translation = pose.translation.lerp(value.translation, c.weight);
        }
        if scale {
            pose.scale = pose.scale.lerp(value.scale, c.weight);
        }
        if rotation {
            let next = pose.rotation.slerp(value.rotation, c.weight).normalize();
            pose.rotation = self.document.constrain_rotation(node, next);
        }
        if !pose.is_finite() {
            return Err("求解结果包含无效变换".into());
        }
        Ok(())
    }
}

fn inverse(matrix: Mat4) -> Result<Mat4, String> {
    if matrix.is_finite() && matrix.determinant() != 0. {
        let inverse = matrix.inverse();
        if inverse.is_finite() {
            return Ok(inverse);
        }
    }
    Err("约束所需的父空间或目标静置空间不可逆".into())
}
