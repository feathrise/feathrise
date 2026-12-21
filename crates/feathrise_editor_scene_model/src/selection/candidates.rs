//! 场景和模型均按原图元找当前建模表面，避免在帧循环扫描所有实例或候选组。

use bevy::{ecs::{system::SystemParam}, prelude::*};
use feathrise_editor_animation_model::surface::{CandidateSource, SurfaceGroupKind, SurfaceIdentity};
use std::collections::HashMap;

// 候选准备、显示、退役可能短时并存。跟随创建和回收维护原图元的小列表。
#[derive(Default, Resource)]
pub struct Candidates(pub HashMap<Entity, Vec<Entity>>);


#[derive(SystemParam)]
pub struct Displayed<'w, 's> {
    index: Option<Res<'w, Candidates>>,
    candidates: Query<'w, 's, (&'static CandidateSource, &'static InheritedVisibility)>,
    identities: SurfaceIdentity<'w, 's>,
}

impl Displayed<'_, '_> {
    pub fn visible(&self, original: Entity) -> Option<Entity> {
        let entries = self.index.as_ref()?.0.get(&original)?;
        let parent = self.identities.parent(original)?;
        let mut matches = entries.iter().copied().filter(|&entity| {
            let Ok((source, visible)) = self.candidates.get(entity) else { return false; };
            if !visible.get() || source.original != original || self.identities.parent(entity) != Some(source.group) {
                return false;
            }
            let Some(node) = self.identities.parent(source.group) else { return false; };
            self.identities.group_kind(source.group, node) == Some(SurfaceGroupKind::Candidate)
                && (parent == node || self.identities.group_kind(parent, node) == Some(SurfaceGroupKind::Original))
        });
        let current = matches.next()?;
        matches.next().is_none().then_some(current)
    }
}
