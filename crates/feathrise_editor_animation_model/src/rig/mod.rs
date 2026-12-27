//! 作者适配层保留原入口和文档身份。预览、轨迹、洋葱皮与烘焙均调用 SDK 的同一个计划。
#[cfg(test)]
mod tests;
pub mod two_bone;

use crate::{data::{AnimationDocument, GlbStructure, JointLimit, Node, RigConstraint, RigKind}, types::PoseProperty};
use bevy::prelude::*;
use feathrise_scene_content::rig::{self, Clock, Drive, History, Phase, Plan, Pose, Rule};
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
    rig::validate(&parents(nodes), &rules(constraints, true)?)
}

/// 骨骼集合只保护实际写入的关节和末端。沿用 SDK 的驱动链，锁定的目标仍可供约束读取。
pub(crate) fn driven(nodes: &[Node], constraint: RigConstraint) -> Result<Vec<usize>, String> {
    rig::driven(&parents(nodes), Rule::from_row(constraint, true)?)
}

pub(crate) fn preserve_chains(before: &[Node], after: &[Node], constraints: &[RigConstraint]) -> Result<(), String> {
    rig::preserve_chains(&parents(before), &parents(after), &rules(constraints, true)?)
}

pub fn dependencies(nodes: &[Node], constraints: &[RigConstraint], focus: Option<usize>) -> Result<HashSet<usize>, String> {
    rig::dependencies(&parents(nodes), &rules(constraints, false)?, focus)
}

pub fn channels(nodes: &[Node], constraints: &[RigConstraint]) -> Result<Vec<(usize, PoseProperty)>, String> {
    Ok(rig::channels(&parents(nodes), &rules(constraints, false)?)?.into_iter()
        .map(|(node, slot)| (node, PoseProperty::ALL[slot])).collect())
}

pub fn solve(
    document: &AnimationDocument,
    constraints: &[RigConstraint],
    local: &mut [Transform],
    state: &mut RigState,
    dt: f32,
) -> Result<(), String> {
    solve_frame(document, constraints, local, state, dt, None)
}

/// 接触烘焙在同一次 SDK 求解的主骨与次级阶段之间写入髋、足和双手。
/// 两阶段及接触都成功后才发布积分历史。普通预览和烘焙保持单次完整求解。
pub fn solve_frame(
    document: &AnimationDocument,
    constraints: &[RigConstraint],
    local: &mut [Transform],
    state: &mut RigState,
    dt: f32,
    contacts: Option<&mut dyn FnMut(&mut [Transform]) -> Result<(), String>>,
) -> Result<(), String> {
    if !dt.is_finite() || dt < 0. { return Err("骨骼约束采样间隔必须为非负有限秒数".into()); }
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
        let plan = Plan::new(skeleton, rows, limits)?;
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
    let clock = if dt == 0. { Clock::Reset } else { Clock::Advance(dt) };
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
