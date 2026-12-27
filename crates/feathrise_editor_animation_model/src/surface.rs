//! 解析真实 GLB 图元及建模表面候选的统一身份，不遍历整棵层级。

mod components;
mod messages;

pub use components::{CandidateSource, NodeSurfaceCandidate, NodeSurfaceGroup};
pub use messages::SurfaceChange;

use crate::types::{EmbeddedNodeIndex, EmbeddedPrimitive};
use bevy::{ecs::system::SystemParam, prelude::*};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SurfaceGroupKind { Original, Candidate }

/// 源索引只在调用方已经核验的文件和实例代次内有效。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct PrimitiveIdentity {
    pub node: Entity,
    pub node_index: usize,
    pub original: Entity,
    pub index: usize,
    pub material: Option<usize>,
    pub inverted: bool,
}

/// 【功能设计】普通、包装和候选图元共用同一来源核验；外部重挂立即失效。
#[derive(SystemParam)]
pub struct SurfaceIdentity<'w, 's> {
    nodes: Query<'w, 's, &'static EmbeddedNodeIndex>,
    parents: Query<'w, 's, &'static ChildOf>,
    groups: Query<'w, 's, (Option<&'static NodeSurfaceGroup>, Option<&'static NodeSurfaceCandidate>)>,
    originals: Query<'w, 's, &'static EmbeddedPrimitive>,
    candidates: Query<'w, 's, &'static CandidateSource>,
}

impl SurfaceIdentity<'_, '_> {
    pub fn node_index(&self, node: Entity) -> Option<usize> { Some(self.nodes.get(node).ok()?.0) }
    pub fn parent(&self, entity: Entity) -> Option<Entity> { Some(self.parents.get(entity).ok()?.parent()) }

    pub fn group_kind(&self, group: Entity, node: Entity) -> Option<SurfaceGroupKind> {
        if self.parent(group) != Some(node) { return None; }
        match self.groups.get(group).ok()? {
            (Some(group), None) if group.node == node => Some(SurfaceGroupKind::Original),
            (None, Some(group)) if group.node == node => Some(SurfaceGroupKind::Candidate),
            _ => None,
        }
    }

    /// 返回真实节点和原图元。直接摆放没有 GLB 编号，仍须核对同一对表面组的实际归属。
    pub fn original_surface(&self, entity: Entity) -> Option<(Entity, Entity)> {
        let parent = self.parent(entity)?;
        if let Ok(candidate) = self.candidates.get(entity) {
            if candidate.group != parent { return None; }
            let (None, Some(group)) = self.groups.get(parent).ok()? else { return None; };
            let node = group.node;
            if self.group_kind(parent, node) != Some(SurfaceGroupKind::Candidate) { return None; }
            let original_parent = self.parent(candidate.original)?;
            if original_parent != node && self.group_kind(original_parent, node) != Some(SurfaceGroupKind::Original) {
                return None;
            }
            return Some((node, candidate.original));
        }
        match self.groups.get(parent).ok()? {
            (None, None) => Some((parent, entity)),
            (Some(group), None) if self.group_kind(parent, group.node) == Some(SurfaceGroupKind::Original) =>
                Some((group.node, entity)),
            _ => None, // 候选组内没有来源标记的实体不能冒充原图元。
        }
    }

    pub fn resolve(&self, entity: Entity) -> Option<PrimitiveIdentity> {
        let (node, original) = self.original_surface(entity)?;
        let primitive = self.originals.get(original).ok()?;
        Some(PrimitiveIdentity { node, node_index: self.node_index(node)?, original,
            index: primitive.index, material: primitive.material, inverted: primitive.inverted })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use bevy::ecs::system::SystemState;

    #[test]
    fn resolves_original_wrapped_and_candidate_but_rejects_stolen_ownership() {
        let mut world = World::new();
        let node = world.spawn(EmbeddedNodeIndex(7)).id();
        let other = world.spawn(EmbeddedNodeIndex(7)).id();
        let original = world.spawn((EmbeddedPrimitive { index: 2, material: Some(3), inverted: true }, ChildOf(node))).id();
        let mut state = SystemState::<SurfaceIdentity>::new(&mut world);
        assert_eq!(state.get(&world).unwrap().resolve(original).unwrap().node, node);

        let group = world.spawn((NodeSurfaceGroup { node }, ChildOf(node))).id();
        world.entity_mut(original).insert(ChildOf(group));
        let candidate_group = world.spawn((NodeSurfaceCandidate { node }, ChildOf(node))).id();
        let candidate = world.spawn((CandidateSource { group: candidate_group, original }, ChildOf(candidate_group))).id();
        let identity = state.get(&world).unwrap().resolve(candidate).unwrap();
        assert_eq!((identity.node, identity.node_index, identity.original, identity.index, identity.material, identity.inverted),
            (node, 7, original, 2, Some(3), true));
        assert_eq!(state.get(&world).unwrap().resolve(original).unwrap(), identity);

        world.entity_mut(candidate_group).insert(ChildOf(other));
        assert!(state.get(&world).unwrap().resolve(candidate).is_none());
        world.entity_mut(candidate_group).insert(ChildOf(node));
        world.entity_mut(original).insert(ChildOf(other));
        assert!(state.get(&world).unwrap().resolve(candidate).is_none());
        assert_eq!(state.get(&world).unwrap().resolve(original).unwrap().node, other);
    }
}
