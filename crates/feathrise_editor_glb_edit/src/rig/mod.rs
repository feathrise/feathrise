//! 作者适配层保留原入口和文档身份。预览、轨迹、洋葱皮与烘焙均调用 SDK 的同一个计划。
#[cfg(test)]
mod tests;
pub mod two_bone;

use crate::{data::{AnimationDocument, BodyCollider, GlbStructure, JointLimit, Node, RigConstraint, RigKind}, types::PoseProperty};
use bevy::prelude::*;
pub use feathrise_scene_content::rig::Clock;
use feathrise_scene_content::rig::{self, Drive, History, Phase, Plan, Pose, Rule};
use std::{collections::{BTreeMap, HashSet}, sync::{Arc, Weak}};

#[derive(Clone, Debug, Default)]
pub struct RigState {
    source: Weak<GlbStructure>,
    drafts: Arc<BTreeMap<usize, Option<JointLimit>>>,
    plan: Option<Arc<Plan>>,
    history: Arc<History>,
}

fn parents(nodes: &[Node]) -> Vec<Option<usize>> { nodes.iter().map(|n| n.parent).collect() }

fn rules(rows: &[RigConstraint], live: bool) -> Result<Vec<Rule>, String> {
    rows.iter().map(|&c| Rule::from_row(c, live)).collect()
}

pub fn validate(nodes: &[Node], constraints: &[RigConstraint]) -> Result<(), String> {
    validate_with_colliders(nodes, constraints, &[])
}

pub(crate) fn validate_with_colliders(
    nodes: &[Node], constraints: &[RigConstraint], colliders: &[BodyCollider],
) -> Result<(), String> {
    rig::validate_with_colliders(&parents(nodes), &rules(constraints, true)?, colliders)
}

/// 骨骼集合只保护实际写入的关节和末端。沿用 SDK 的驱动链，锁定的目标仍可供约束读取。
pub(crate) fn driven(nodes: &[Node], constraint: RigConstraint) -> Result<Vec<usize>, String> {
    rig::driven(&parents(nodes), Rule::from_row(constraint, true)?)
}

pub(crate) fn preserve_chains(before: &[Node], after: &[Node], constraints: &[RigConstraint]) -> Result<(), String> {
    rig::preserve_chains(&parents(before), &parents(after), &rules(constraints, true)?)
}

pub fn dependencies(nodes: &[Node], constraints: &[RigConstraint], focus: Option<usize>) -> Result<HashSet<usize>, String> {
    dependencies_with_colliders(nodes, constraints, &[], focus)
}

pub fn dependencies_with_colliders(
    nodes: &[Node], constraints: &[RigConstraint], colliders: &[BodyCollider], focus: Option<usize>,
) -> Result<HashSet<usize>, String> {
    rig::dependencies_with_colliders(&parents(nodes), &rules(constraints, false)?, colliders, focus)
}

pub fn channels(nodes: &[Node], constraints: &[RigConstraint]) -> Result<Vec<(usize, PoseProperty)>, String> {
    channels_with_colliders(nodes, constraints, &[])
}

pub fn channels_with_colliders(
    nodes: &[Node], constraints: &[RigConstraint], colliders: &[BodyCollider],
) -> Result<Vec<(usize, PoseProperty)>, String> {
    Ok(rig::channels_with_colliders(&parents(nodes), &rules(constraints, false)?, colliders)?.into_iter()
        .map(|(node, slot)| (node, PoseProperty::ALL[slot])).collect())
}

pub fn solve(
    document: &AnimationDocument,
    constraints: &[RigConstraint],
    local: &mut [Transform],
    state: &mut RigState,
    dt: f32,
) -> Result<(), String> {
    solve_with_clock(document, constraints, local, state, offline_clock(dt)?, None)
}

/// 轨迹和烘焙的零间隔是首样本，必须清速。连续预览则可以显式传入暂停。
pub fn offline_clock(dt: f32) -> Result<Clock, String> {
    if !dt.is_finite() || dt < 0. { return Err("骨骼约束采样间隔必须为非负有限秒数".into()); }
    Ok(if dt == 0. { Clock::Reset } else { Clock::Advance(dt) })
}

/// 接触烘焙在主骨和次级阶段之间写入髋、足和双手。全部成功后才发布本帧与积分历史。
pub fn solve_with_clock(
    document: &AnimationDocument,
    constraints: &[RigConstraint],
    local: &mut [Transform],
    state: &mut RigState,
    clock: Clock,
    contacts: Option<&mut dyn FnMut(&mut [Transform]) -> Result<(), String>>,
) -> Result<(), String> {
    if local.len() != document.nodes.len() { return Err("骨架和姿势的节点数不一致".into()); }
    if constraints.is_empty() {
        *state = RigState::default();
        return contacts.map_or(Ok(()), |apply| apply(local));
    }
    let source = document.rig_source();
    let rows = rules(constraints, true)?;
    let plan = if let Some(old) = &state.plan
        && state.source.ptr_eq(&source) && old.rules() == rows.as_slice()
        && state.drafts.as_ref() == document.limit_drafts()
        && old.skeleton().nodes().iter().map(|n| n.parent).eq(document.nodes.iter().map(|n| n.parent))
    {
        Arc::clone(old)
    } else {
        let (skeleton, _) = crate::retarget::snapshot(document)?;
        let limits = (0..local.len()).map(|i| document.rotation_limit(i)).collect();
        let plan = Plan::with_colliders(skeleton, rows, limits, document.rig().colliders.clone())?;
        plan.check_phases()?;
        // 只检查手柄可写性。骨长与父空间使用当帧采样值验证，不能拿静置长度替代。
        for row in plan.rules().iter().filter(|r| r.enabled && matches!(r.kind,
            RigKind::TwoBoneIk { .. } | RigKind::ChainIk { length: 2 })) {
            let mut node = row.node;
            for depth in 0..3 {
                if !document.can_animate_node(node) { return Err("IK 关节缺少可编辑的局部变换".into()); }
                if depth < 2 { node = document.nodes[node].parent.ok_or("IK 父骨已失效")?; }
            }
        }
        Arc::new(plan)
    };
    let drives: Vec<_> = constraints.iter().copied().map(Drive::from).collect();
    let mut pose = Pose::new(Arc::clone(&plan));
    pose.local.copy_from_slice(local);
    if let Some(apply) = contacts {
        pose.solve(&drives, &state.history, clock, Phase::Primary)?;
        apply(&mut pose.local)?;
        if plan.has_secondary() {
            pose.solve(&drives, &state.history, clock, Phase::Secondary)?;
        }
    } else {
        pose.solve(&drives, &state.history, clock, Phase::Complete)?;
    }
    local.copy_from_slice(&pose.local);
    let mut history = History::default();
    pose.publish(&mut history);
    state.history = Arc::new(history);
    if !state.plan.as_ref().is_some_and(|old| Arc::ptr_eq(old, &plan)) {
        state.drafts = Arc::new(document.limit_drafts().clone());
        state.source = source;
        state.plan = Some(plan);
    }
    Ok(())
}
