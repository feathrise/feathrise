//! 每条约束从最上方受驱动关节开始执行。其父空间、目标与极向必须先完成本帧求值。
use crate::{
    data::{
        AnimationDocument, GlbStructure, Node, RigConstraint, RigKind, sampled_local, world_matrices_under,
    },
    types::PoseProperty,
};
use bevy::prelude::Mat4;
use std::{
    collections::HashSet,
    sync::{Arc, Weak},
};

#[derive(Debug)]
pub(super) struct Operation {
    pub row: usize,
    /// 按父到子排列。IK 只改祖先旋转，扭转分配包含选中关节。
    pub driven: Vec<usize>,
}

#[derive(Debug, Default)]
pub(super) struct Step {
    pub node: usize,
    pub operations: Vec<Operation>,
}

/// 连续预览或烘焙同一版骨架时，只编译一次拓扑顺序和父子约束的静置矩阵。
#[derive(Debug)]
pub(super) struct Plan {
    source: Weak<GlbStructure>,
    parents: Vec<Option<usize>>,
    constraints: Vec<RigConstraint>,
    pub steps: Vec<Step>,
    pub rest: Vec<Mat4>,
}

impl Plan {
    pub fn prepare(
        document: &AnimationDocument,
        constraints: &[RigConstraint],
        previous: Option<&Arc<Self>>,
    ) -> Result<Arc<Self>, String> {
        let source = document.rig_source();
        let nodes = &document.nodes;
        let parents = nodes.iter().map(|n| n.parent);
        if let Some(old) = previous
            && source.ptr_eq(&old.source)
            && constraints == old.constraints
            && parents.clone().eq(old.parents.iter().copied())
        {
            return Ok(Arc::clone(old));
        }
        let steps = plan(nodes, constraints)?;
        let rest = if constraints.iter().any(|c| c.enabled && c.weight > 0. && c.kind == RigKind::Parent) {
            world_matrices_under(nodes, &sampled_local(nodes, &[], 0.), Mat4::IDENTITY)
        } else {
            Vec::new()
        };
        Ok(Arc::new(Self {
            source,
            parents: parents.collect(),
            constraints: constraints.to_vec(),
            steps,
            rest,
        }))
    }
}

pub(crate) fn driven(nodes: &[Node], c: RigConstraint) -> Result<Vec<usize>, String> {
    if c.node >= nodes.len() || c.target >= nodes.len() || c.node == c.target {
        return Err("请为约束选择两个不同的有效节点".into());
    }
    if !(0.0..=1.0).contains(&c.weight) {
        return Err("约束权重须在 0 到 1 之间".into());
    }
    match c.kind {
        RigKind::Aim { axis } | RigKind::Twist { axis, .. } if axis.try_normalize().is_none() => {
            return Err("约束的局部轴必须是非零有限向量".into());
        }
        RigKind::Spring { stiffness, damping }
            if !stiffness.is_finite() || stiffness <= 0. || !damping.is_finite() || damping < 0. =>
        {
            return Err("弹簧刚度必须为正，阻尼不能为负".into());
        }
        RigKind::Copy { translation: false, rotation: false, scale: false } => {
            return Err("请至少选择一个要复制的属性".into());
        }
        RigKind::TwoBoneIk { pole: Some(pole) }
            if pole >= nodes.len() || pole == c.target || pole == c.node =>
        {
            return Err("极向节点必须有效，且不能与目标或末端重合".into());
        }
        _ => {}
    }
    let parent = |i: usize| nodes.get(i).and_then(|n| n.parent).filter(|&p| p < nodes.len())
        .ok_or("所选末端的祖先不足，请调整链长");
    let (mut current, count) = match c.kind {
        RigKind::TwoBoneIk { .. } => (parent(c.node)?, 2),
        RigKind::ChainIk { length } => (parent(c.node)?, length),
        RigKind::Twist { length, .. } => (c.node, length),
        _ => (c.node, 1),
    };
    if count == 0 || count > nodes.len() {
        return Err("链长必须在实际骨架范围内".into());
    }
    let mut path = vec![current];
    for _ in 1..count {
        current = parent(current)?;
        path.push(current);
    }
    path.reverse();
    Ok(path)
}

fn plan(nodes: &[Node], constraints: &[RigConstraint]) -> Result<Vec<Step>, String> {
    let mut edges = vec![Vec::new(); nodes.len()];
    let mut incoming = vec![0; nodes.len()];
    let mut steps = Vec::with_capacity(nodes.len());
    for (i, node) in nodes.iter().enumerate() {
        steps.push(Step { node: i, operations: Vec::new() });
        if let Some(parent) = node.parent {
            edges.get_mut(parent).ok_or("骨骼父节点已不存在")?.push(i);
            incoming[i] += 1;
        }
    }
    for (row, &constraint) in constraints.iter().enumerate() {
        let driven = driven(nodes, constraint).map_err(|error| format!("第 {} 条约束：{error}", row + 1))?;
        if !constraint.enabled || constraint.weight == 0. {
            continue;
        }
        let root = driven[0];
        edges[constraint.target].push(root);
        incoming[root] += 1;
        if let RigKind::TwoBoneIk { pole: Some(pole) } = constraint.kind {
            edges[pole].push(root);
            incoming[root] += 1;
        }
        steps[root].operations.push(Operation { row, driven });
    }
    // 父子和控制关系共同排序，能检出间接通过子节点或极向返回自身的反馈。
    let mut ready: Vec<_> = (0..nodes.len()).filter(|&i| incoming[i] == 0).collect();
    let mut ordered = Vec::with_capacity(nodes.len());
    while let Some(i) = ready.pop() {
        ordered.push(std::mem::take(&mut steps[i]));
        for &child in &edges[i] {
            incoming[child] -= 1;
            if incoming[child] == 0 {
                ready.push(child);
            }
        }
    }
    if ordered.len() != nodes.len() {
        return Err("骨架、目标或极向形成循环依赖，请将控制节点移出被驱动的骨链".into());
    }
    Ok(ordered)
}

pub fn validate(nodes: &[Node], constraints: &[RigConstraint]) -> Result<(), String> {
    plan(nodes, constraints).map(drop)
}

/// 层级变化后仅验证链长仍然足够会静默改绑。即使暂时切到 FK，也要保护以后重启的同一条控制链。
pub(crate) fn preserve_chains(before: &[Node], after: &[Node], constraints: &[RigConstraint]) -> Result<(), String> {
    for (row, &c) in constraints.iter().enumerate() {
        if matches!(c.kind, RigKind::TwoBoneIk { .. } | RigKind::ChainIk { .. } | RigKind::Twist { .. })
            && driven(before, c)? != driven(after, c)?
        {
            return Err(format!("操作会改变第 {} 条约束实际驱动的骨骼，请先移除该约束，调整骨架后重新设置", row + 1));
        }
    }
    Ok(())
}

/// 运动轨迹从关注节点回溯。整段烘焙从全部生效的骨链回溯。两者都包含自身、父空间、末端、目标及极向。
pub fn dependencies(
    nodes: &[Node], constraints: &[RigConstraint], focus: Option<usize>,
) -> Result<HashSet<usize>, String> {
    let mut inputs = std::collections::HashMap::<usize, Vec<usize>>::new();
    let mut pending: Vec<_> = focus.into_iter().collect();
    for &c in constraints.iter().filter(|c| c.enabled && c.weight > 0.) {
        // IK 在最高受控骨上求值。即使只查看它的另一个子分支，也要包含该 IK 末端的原键。
        let root = driven(nodes, c)?[0];
        if focus.is_none() { pending.push(root); }
        let sources = inputs.entry(root).or_default();
        sources.extend([c.node, c.target]);
        if let RigKind::TwoBoneIk { pole: Some(pole) } = c.kind { sources.push(pole); }
    }
    let mut required = HashSet::new();
    while let Some(node) = pending.pop() {
        if !required.insert(node) { continue; }
        pending.extend(nodes.get(node).ok_or("约束采样的节点已不存在")?.parent);
        if let Some(sources) = inputs.remove(&node) { pending.extend(sources); }
    }
    Ok(required)
}

/// 预览与烘焙从同一计划取写入范围。同一属性叠加多条约束时只生成一条曲线。
pub fn channels(nodes: &[Node], constraints: &[RigConstraint]) -> Result<Vec<(usize, PoseProperty)>, String> {
    let mut seen = HashSet::new();
    let mut channels = Vec::new();
    for op in plan(nodes, constraints)?.into_iter().flat_map(|s| s.operations) {
        let mask = mask(constraints[op.row].kind);
        for node in op.driven {
            for (property, write) in PoseProperty::ALL.into_iter().zip(mask) {
                if write && seen.insert((node, property)) {
                    channels.push((node, property));
                }
            }
        }
    }
    Ok(channels)
}

pub(super) fn mask(kind: RigKind) -> [bool; 3] {
    match kind {
        RigKind::Parent => [true; 3],
        RigKind::Copy { translation, rotation, scale } => [translation, rotation, scale],
        RigKind::Spring { .. } => [true, false, false],
        _ => [false, true, false],
    }
}
