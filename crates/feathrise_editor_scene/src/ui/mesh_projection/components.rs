//! 保留 WorldAsset 源实体与本次实例的对应关系，供作者几何在重载后重新认领。

use bevy::{ecs::entity::{EntityMapper, MapEntities}, prelude::*};

/// 源实体号只在原 World 内有效。同一个 Scene0 的不同实例再用映射后的场景根区分。
#[derive(Component, Reflect)]
#[component(map_entities)]
#[reflect(Component)]
pub(super) struct SceneMember {
    pub source_world: usize,
    pub source: Entity,
    pub root: Entity,
    pub mapped: Option<Entity>,
}

impl MapEntities for SceneMember {
    fn map_entities<M: EntityMapper>(&mut self, mapper: &mut M) {
        // 只接受从源 World 到实际实例的首次映射。之后复制整实体也不能把副本变成原成员。
        if self.mapped.is_none() {
            self.mapped = Some(mapper.get_mapped(self.source));
            self.root = mapper.get_mapped(self.root);
        }
    }
}
