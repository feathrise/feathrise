//! 图层眼睛使用独立的可见性票据，不改变正式的作者参与或物理状态。

use bevy::prelude::*;
use feathrise_scene_content::{SceneId, TerrainId};
use std::{collections::{BTreeMap, BTreeSet}, sync::Weak};

#[derive(SystemSet, Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct ApplyLayerVisibility;

#[derive(Resource, Default)]
pub struct LayerMask {
    pub scene: Option<SceneId>,
    pub water: bool,
    pub subscenes: bool,
    /// 只在本帧显隐系统里升级，旧地形集合仍由作者会话交给后台回收。
    pub terrain_hidden: Weak<BTreeSet<TerrainId>>,
}

pub enum Source {
    SplineWater(SceneId),
    Subscene(SceneId),
    Terrain,
}

pub struct DrawRoot {
    pub source: Source,
    pub previous: Option<(Visibility, u32)>,
}

#[derive(Resource, Default)]
pub struct DrawRoots {
    pub index: BTreeMap<Entity, DrawRoot>,
    pub cursor: Option<Entity>,
    pub covered: usize,
}

impl DrawRoots {
    pub fn restored(&self) -> bool { self.covered == 0 }

    pub fn track(&mut self, entity: Entity, source: Source) {
        if let Some(root) = self.index.get_mut(&entity) {
            root.source = source;
        } else {
            self.index.insert(entity, DrawRoot { source, previous: None });
        }
    }

    pub fn remove(&mut self, entity: Entity) -> Option<DrawRoot> {
        let root = self.index.remove(&entity)?;
        self.covered -= usize::from(root.previous.is_some());
        Some(root)
    }
}
