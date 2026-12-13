//! 场景和模型均按原图元找当前建模表面，避免在帧循环扫描所有实例或候选组。

use bevy::{ecs::{entity_disabling::Disabled, query::Allow, system::SystemParam}, prelude::*};
use feathrise_editor_animation_model::surface::{CandidateSource, SurfaceGroupKind, SurfaceIdentity};
use std::collections::HashMap;

// 候选准备、显示、退役可能短时并存。跟随创建和回收维护原图元的小列表。
#[derive(Default, Resource)]
struct Candidates(HashMap<Entity, Vec<Entity>>);

type Sources<'w, 's> = Query<'w, 's, &'static CandidateSource, Allow<Disabled>>;

pub(super) fn install(app: &mut App) {
    app.init_resource::<Candidates>()
        .add_observer(|event: On<Insert<CandidateSource>>, sources: Sources, mut index: ResMut<Candidates>| {
            if let Ok(source) = sources.get(event.entity) {
                index.0.entry(source.original).or_default().push(event.entity);
            }
        })
        .add_observer(|event: On<Discard<CandidateSource>>, sources: Sources, mut index: ResMut<Candidates>| {
            let Ok(source) = sources.get(event.entity) else { return; };
            let Some(entries) = index.0.get_mut(&source.original) else { return; };
            entries.retain(|entity| *entity != event.entity);
            if entries.is_empty() { index.0.remove(&source.original); }
        });
}

#[derive(SystemParam)]
pub(super) struct Displayed<'w, 's> {
    index: Option<Res<'w, Candidates>>,
    candidates: Query<'w, 's, (&'static CandidateSource, &'static InheritedVisibility)>,
    identities: SurfaceIdentity<'w, 's>,
}

impl Displayed<'_, '_> {
    pub(super) fn visible(&self, original: Entity) -> Option<Entity> {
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

#[cfg(test)]
mod tests {
    use super::*;
    use bevy::ecs::system::SystemState;
    use feathrise_editor_animation_model::surface::{NodeSurfaceCandidate, NodeSurfaceGroup};

    #[test]
    fn scene_primitive_keeps_the_visible_candidate_only_under_its_owner() {
        let mut app = App::new();
        install(&mut app);
        let world = app.world_mut();
        let node = world.spawn_empty().id();
        let originals = world.spawn((NodeSurfaceGroup { node }, ChildOf(node))).id();
        let original = world.spawn(ChildOf(originals)).id(); // 场景直接图元无内嵌 GLB 标记。
        let group = world.spawn((NodeSurfaceCandidate { node }, ChildOf(node))).id();
        let shown = world.spawn((CandidateSource { group, original }, ChildOf(group), InheritedVisibility::VISIBLE)).id();
        let next = world.spawn((CandidateSource { group, original }, ChildOf(group), InheritedVisibility::HIDDEN)).id();
        let mut display = SystemState::<Displayed>::new(world);
        assert_eq!(display.get(world).unwrap().visible(original), Some(shown));
        world.entity_mut(next).insert(InheritedVisibility::VISIBLE);
        assert_eq!(display.get(world).unwrap().visible(original), None);
        world.despawn(shown);
        assert_eq!(display.get(world).unwrap().visible(original), Some(next));
        let other = world.spawn_empty().id();
        world.entity_mut(group).insert(ChildOf(other));
        assert_eq!(display.get(world).unwrap().visible(original), None);
        world.despawn(next);
        assert!(world.resource::<Candidates>().0.is_empty());
    }
}
