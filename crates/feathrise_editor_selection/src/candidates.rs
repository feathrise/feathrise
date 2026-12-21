//! 候选索引随表面创建与退出维护，描边只查询原图元的小列表。
use bevy::{ecs::{entity_disabling::Disabled, query::Allow}, prelude::*};
use feathrise_editor_animation_model::surface::{CandidateSource};
use feathrise_editor_scene_model::selection::candidates::*;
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
