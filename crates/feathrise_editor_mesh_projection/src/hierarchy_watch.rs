//! 实际实例父链与图元的生命周期监听。场景换代、独立文件和权重预览共用一套观察器。

use bevy::{
    camera::visibility::{DynamicSkinnedMeshBounds, NoFrustumCulling, RenderLayers},
    ecs::entity_disabling::Disabled,
    mesh::{morph::MeshMorphWeights, skinning::SkinnedMesh}, prelude::*,
};
use feathrise_editor_animation_model::types::EmbeddedPrimitive;
use feathrise_editor_core::retirement::AuthoringRetirement;
use feathrise_editor_mesh_projection_model::instance_scan::*;
use feathrise_scene_core::placement::ScenePlacementPrimitiveVisual;

fn observe_parent_insert(event: On<Insert<ChildOf>>,
    parents: Query<&ChildOf, bevy::ecs::query::Allow<Disabled>>, mut watch: ResMut<HierarchyWatch>) {
    let watch = &mut *watch;
    for branch in [SceneWatch::Foreground, SceneWatch::Background] {
        let slot = watch.scene_mut(branch);
        slot.parent_event(event.entity, event.trigger().components, true);
    }
    if let Some(slot) = watch.model_slot() {
        slot.parent_event(event.entity, event.trigger().components, true);
    }
    if let Some(slot) = watch.weight_slot() {
        // 权重槽不持有场景写权，同一换父仍会使它失效。
        slot.record_weight_change(event.entity);
        slot.parent_event(event.entity, event.trigger().components, true);
        if parents.get(event.entity).ok().is_some_and(|parent| slot.watches(parent.parent())) {
            slot.invalidate(); // 尚未访问的新子节点也会改变已扫描父节点的完整性。
        }
    }
}

/// 替换 ChildOf 只保证触发 Discard 和 Insert；旧父必须在值被覆盖前读取。
fn observe_weight_parent_discard(event: On<Discard<ChildOf>>,
    parents: Query<&ChildOf, bevy::ecs::query::Allow<Disabled>>, mut watch: ResMut<HierarchyWatch>) {
    if let Some(slot) = watch.model_slot() && slot.watches(event.entity) {
        slot.invalidate();
    }
    if let Some(slot) = watch.weight_slot() {
        if slot.record_weight_change(event.entity) { slot.invalidate(); }
        if parents.get(event.entity).ok().is_some_and(|parent| slot.watches(parent.parent())) {
            slot.invalidate();
        }
    }
}

fn observe_parent_remove(event: On<Remove<ChildOf>>, mut watch: ResMut<HierarchyWatch>) {
    let watch = &mut *watch;
    for branch in [SceneWatch::Foreground, SceneWatch::Background] {
        let slot = watch.scene_mut(branch);
        slot.parent_event(event.entity, event.trigger().components, false);
    }
    if let Some(slot) = watch.model_slot() {
        slot.parent_event(event.entity, event.trigger().components, false);
    }
    if let Some(slot) = watch.weight_slot() {
        slot.record_weight_change(event.entity);
        slot.parent_event(event.entity, event.trigger().components, false);
    }
}

// Bevy 的生命周期组件组按 OR 匹配，两个观察器即可覆盖原图元的完整显示身份。
type PrimitiveDisplay = (Mesh3d, MeshMaterial3d<StandardMaterial>, Transform, Visibility, RenderLayers,
    bevy::camera::primitives::Aabb, NoFrustumCulling, DynamicSkinnedMeshBounds,
    SkinnedMesh, MeshMorphWeights, EmbeddedPrimitive, ScenePlacementPrimitiveVisual,
    bevy::light::NotShadowCaster, bevy::light::NotShadowReceiver);

/// 已核对的早期实例仍在等待其他实例时，其显示组件被替换必须撤销整批证明。
fn observe_primitive_insert(event: On<Insert<PrimitiveDisplay>>, mut watch: ResMut<HierarchyWatch>) {
    watch.scene_mut(SceneWatch::Foreground).primitive_event(event.entity, event.trigger().components, true);
    watch.scene_mut(SceneWatch::Background).primitive_event(event.entity, event.trigger().components, true);
}

fn observe_primitive_remove(event: On<Remove<PrimitiveDisplay>>, mut watch: ResMut<HierarchyWatch>) {
    watch.scene_mut(SceneWatch::Foreground).primitive_event(event.entity, event.trigger().components, false);
    watch.scene_mut(SceneWatch::Background).primitive_event(event.entity, event.trigger().components, false);
}

/// 驻留系统先原位隐藏实体、再插入 Disabled；失效边沿必须覆盖已捕获的祖先与全部图元。
fn invalidate_disabled(watch: &mut HierarchyWatch, entity: Entity) {
    for branch in [SceneWatch::Foreground, SceneWatch::Background] {
        let slot = watch.scene_mut(branch);
        slot.disabled_event(entity);
    }
    if let Some(slot) = watch.model_slot() { slot.disabled_event(entity); }
    if let Some(slot) = watch.weight_slot() {
        slot.record_weight_change(entity);
        slot.disabled_event(entity);
    }
}

fn observe_disabled_insert(event: On<Insert<Disabled>>, mut watch: ResMut<HierarchyWatch>) {
    invalidate_disabled(&mut watch, event.entity);
}

fn observe_disabled_remove(event: On<Remove<Disabled>>, mut watch: ResMut<HierarchyWatch>) {
    invalidate_disabled(&mut watch, event.entity);
}

/// 只在场景交接期间安装观察器，普通加载和运行时不承担逐组件监听。
fn install_primitive_watch(world: &mut World) -> [Entity; 4] {
    [world.add_observer(observe_primitive_insert).id(), world.add_observer(observe_primitive_remove).id(),
        world.add_observer(observe_disabled_insert).id(), world.add_observer(observe_disabled_remove).id()]
}

/// 场景与权重预览使用同一份监听资源和父链观察器。
pub fn install_hierarchy_watch(world: &mut World) {
    world.init_resource::<AuthoringRetirement>();
    world.init_resource::<HierarchyWatch>();
    world.insert_resource(PrimitiveWatchOwners::new(install_primitive_watch));
    world.add_observer(observe_parent_insert);
    world.add_observer(observe_parent_remove);
    world.add_observer(observe_weight_parent_discard);
}

#[cfg(test)]
#[path = "instance_scan_weight_tests.rs"]
mod weight_tests;

#[cfg(test)]
mod tests {
    use super::*;

    fn watched_world() -> World {
        let mut world = World::new();
        world.init_resource::<HierarchyWatch>();
        world.add_observer(observe_parent_insert);
        world.add_observer(observe_parent_remove);
        world
    }

    #[test]
    fn foreground_and_background_watches_are_independent() {
        let mut world = watched_world();
        let root_a = world.spawn_empty().id();
        let root_b = world.spawn_empty().id();
        let other = world.spawn_empty().id();
        {
            let mut watch = world.resource_mut::<HierarchyWatch>();
            watch.scene_mut(SceneWatch::Foreground).watch(root_a);
            watch.scene_mut(SceneWatch::Background).watch(root_b);
        }
        world.entity_mut(root_b).insert(ChildOf(other));
        let mut watch = world.resource_mut::<HierarchyWatch>();
        assert!(!watch.scene(SceneWatch::Foreground).invalidated(), "后台实例换父不能取消前台编辑");
        assert!(watch.scene(SceneWatch::Background).invalidated(), "后台实例的变更必须撤销自己的扫描凭据");
        let retired = watch.scene_mut(SceneWatch::Background).retire();
        assert!(retired.invalidated());
        assert!(watch.scene(SceneWatch::Foreground).watches(root_a));
    }

    #[test]
    fn owned_single_write_allows_only_its_expected_component_events() {
        let mut world = watched_world();
        world.add_observer(observe_primitive_insert);
        world.add_observer(observe_primitive_remove);
        let primitive = world.spawn(Mesh3d::default()).id();
        world.resource_mut::<HierarchyWatch>().scene_mut(SceneWatch::Foreground).watch_primitive(primitive);

        with_owned_primitive_write(&mut world, SceneWatch::Foreground, primitive, |world| {
            world.entity_mut(primitive).insert(Mesh3d::default());
            world.entity_mut(primitive).insert(bevy::camera::primitives::Aabb::from_min_max(Vec3::ZERO, Vec3::ONE));
            Ok(())
        }).unwrap();
        assert!(!world.resource::<HierarchyWatch>().scene(SceneWatch::Foreground).invalidated());

        // 写权结束后，即使是完全相同的组件替换也不能沿用旧证明。
        world.entity_mut(primitive).insert(Mesh3d::default());
        assert!(world.resource::<HierarchyWatch>().scene(SceneWatch::Foreground).invalidated());
    }

    #[test]
    fn controlled_writes_exempt_only_the_requesting_scene_watch() {
        use SceneWatch::{Background, Foreground};
        for (owner, other) in [(Foreground, Background), (Background, Foreground)] {
            let mut world = watched_world();
            world.add_observer(observe_primitive_insert);
            let primitive = world.spawn(Mesh3d::default()).id();
            for slot in [owner, other] {
                world.resource_mut::<HierarchyWatch>().scene_mut(slot).watch_primitive(primitive);
            }
            with_owned_primitive_write(&mut world, owner, primitive, |world| {
                world.entity_mut(primitive).insert(Mesh3d::default());
                Ok(())
            }).unwrap();
            let watch = world.resource::<HierarchyWatch>();
            assert!(!watch.scene(owner).invalidated());
            assert!(watch.scene(other).invalidated(), "第三方写入必须撤销本槽的旧证明");
            assert!(!watch.scene(owner).writing());
        }
    }

    #[test]
    fn reentrant_replacement_during_owned_write_revokes_the_proof() {
        #[derive(Resource, Default)]
        struct Replaced(bool);
        fn replace_once(event: On<Insert<Mesh3d>>, mut replaced: ResMut<Replaced>, mut commands: Commands) {
            if !replaced.0 {
                replaced.0 = true;
                commands.entity(event.entity).insert(Mesh3d::default());
            }
        }

        let mut world = watched_world();
        let primitive = world.spawn(Mesh3d::default()).id();
        world.init_resource::<Replaced>();
        world.add_observer(observe_primitive_insert);
        world.add_observer(replace_once);
        world.resource_mut::<HierarchyWatch>().scene_mut(SceneWatch::Foreground).watch_primitive(primitive);

        let result = with_owned_primitive_write(&mut world, SceneWatch::Foreground, primitive, |world| {
            world.entity_mut(primitive).insert(Mesh3d::default());
            Ok(())
        });
        assert!(result.is_err());
        assert!(world.resource::<HierarchyWatch>().scene(SceneWatch::Foreground).invalidated());
    }

}
