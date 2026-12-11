//! 关节、形态及刚性附件写入原实例。调用方持有显示门，按父链分批推进和恢复。

use super::model_rest_source::{ModelRestSource, ModelRestWrite};
use bevy::{
    animation::AnimatedBy,
    ecs::change_detection::DetectChanges,
    mesh::morph::MorphWeights,
    prelude::*,
    transform::instance_pose::InstancePosePass,
};
use feathrise_scene_content::gltf_source::EmbeddedNodeIndex;
use std::collections::BTreeMap;

/// 本帧已经通过来源和层级检查的一行，关节与附件按相同顺序传播到原实体。
struct ModelRestNode {
    entity: Entity,
    parent: Entity,
    write: Option<ModelRestWrite>,
}

/// 仅记录真正写过的内容。取消时沿当前仍属于事务的原实体归还这些值。
struct AppliedModelRestNode(ModelRestNode);

/// 由现有实例扫描登记父节点在前的顺序；取消沿同一顺序更新全部附件的世界姿态。
#[derive(Default)]
pub(super) struct ModelRestBatch {
    members: BTreeMap<usize, Member>,
    applied: usize,
    recovered: usize,
}

struct Member {
    entity: Entity,
    parent: Entity,
    player: Option<Entity>,
    applied: Option<AppliedModelRestNode>,
}

impl ModelRestBatch {
    pub(super) fn enroll(&mut self, entity: Entity, parent: Entity, player: Option<Entity>) {
        self.members.insert(self.members.len(), Member { entity, parent, player, applied: None });
    }

    /// 返回 true 只表示已写完 CPU 姿态。蒙皮、边界、形态和显示提交须由调用方继续核对。
    pub(super) fn apply_step(&mut self, source: &ModelRestSource, pass: &InstancePosePass,
        world: &mut World, budget: usize) -> Result<bool, &'static str> {
        let Some(frame) = source.frame(world)? else { return Ok(false); };
        let pending = self.members.range(self.applied..).take(budget).map(|(&index, member)| {
            let write = match member.player {
                Some(player) => frame.node(member.entity, player)?,
                None => None,
            };
            Ok((index, ModelRestNode { entity: member.entity, parent: member.parent, write }))
        }).collect::<Result<Vec<_>, &'static str>>()?;

        for (index, node) in pending {
            let applied = node.apply(world, pass)?;
            self.members.get_mut(&index).expect("姿态成员已登记").applied = Some(applied);
            self.applied += 1;
        }
        Ok(self.applied == self.members.len() && pass.current(world))
    }

    /// 重新开始原生父链归还后归零游标。资产换代不会授权我们写到新的根或节点。
    pub(super) fn restart_recovery(&mut self) { self.recovered = 0; }

    pub(super) fn rollback_step(&mut self, pass: &InstancePosePass, world: &mut World,
        budget: usize) -> Result<bool, &'static str> {
        for (_, member) in self.members.range(self.recovered..).take(budget) {
            if let Some(applied) = &member.applied {
                applied.rollback(world, pass)?;
            } else {
                pass.propagate(world, member.entity, member.parent, None)?;
            }
            self.recovered += 1;
        }
        Ok(self.recovered == self.members.len() && pass.current(world))
    }
}

impl ModelRestNode {
    pub(super) fn apply(self, world: &mut World, pass: &InstancePosePass) -> Result<AppliedModelRestNode, &'static str> {
        let local = match self.write.as_ref() {
            Some(write) => write.check(world, self.entity, false)?,
            None => None,
        };
        pass.propagate(world, self.entity, self.parent, local)?;
        if let Some((_, weights)) = self.write.as_ref().and_then(|write| write.morph.as_ref()) {
            world.get_mut::<MorphWeights>(self.entity).expect("原形态绑定已验证")
                .weights_mut().copy_from_slice(weights);
        }
        Ok(AppliedModelRestNode(self))
    }
}

impl AppliedModelRestNode {
    /// 处理同一实体的最新值。另一系统改过的字段由其继续拥有，避免回滚吞掉外部改动。
    pub(super) fn rollback(&self, world: &mut World, pass: &InstancePosePass) -> Result<(), &'static str> {
        let node = &self.0;
        let local = match node.write.as_ref() {
            Some(write) => write.check(world, node.entity, true)?,
            None => None,
        };
        pass.propagate(world, node.entity, node.parent, local)?;
        if let Some((before, held)) = node.write.as_ref().and_then(|write| write.morph.as_ref()) {
            let mut weights = world.get_mut::<MorphWeights>(node.entity).expect("原形态绑定已验证");
            if weights.weights().iter().zip(held).zip(before).any(|((&live, &held), &before)| live == held && live != before) {
                for ((live, held), before) in weights.weights_mut().iter_mut().zip(held).zip(before) {
                    if *live == *held { *live = *before; }
                }
            }
        }
        Ok(())
    }
}

impl ModelRestWrite {
    /// 在同一次独占写入前复核来源节点和组件，随后原生传播与形态一起完成。
    fn check(&self, world: &World, entity: Entity, rollback: bool) -> Result<Option<Transform>, &'static str> {
        let node = world.get_entity(entity).map_err(|_| "原场景姿态节点已移除")?;
        if entity != self.entity || node.get::<EmbeddedNodeIndex>().is_none_or(|node| node.0 != self.index)
            || node.get::<AnimatedBy>().is_none_or(|owner| owner.0 != self.player)
        {
            return Err("原场景姿态节点的来源或动画所有权已变化");
        }
        if let Some((before, _)) = &self.morph {
            let weights = node.get_ref::<MorphWeights>().ok_or("原形态组件已移除")?;
            let binding = (weights.added(), weights.first_mesh().map(Handle::id));
            if Some(binding) != self.morph_binding || weights.weights().len() != before.len()
                || (!rollback && weights.weights() != before.as_slice())
            {
                return Err("原形态绑定或姿态已变化");
            }
        }
        let Some((before, held)) = self.transform else { return Ok(None); };
        let mut live = *node.get::<Transform>().ok_or("原局部变换已移除")?;
        if !rollback {
            if live != before { return Err("原局部姿态在写入前已变化"); }
            return Ok(Some(held));
        }
        if live.translation == held.translation { live.translation = before.translation; }
        if live.rotation == held.rotation { live.rotation = before.rotation; }
        if live.scale == held.scale { live.scale = before.scale; }
        Ok(Some(live))
    }
}
