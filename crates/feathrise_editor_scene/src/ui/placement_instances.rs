//! 新根首次登记时由场景核对作者预览。换源和退役由摆放插件独立维护。
use bevy::prelude::*;
use feathrise_scene::ScenePlacementInstance;
pub(crate) use feathrise_editor_scene_model::placement::instances::PlacementInstanceIndex;
#[cfg(test)]
pub(crate) use feathrise_editor_placement::test_support::{
    install_placement_instance_lifecycle, observe_placement_asset_inserted,
    observe_placement_world_inserted, observe_placement_world_ready,
    observe_placement_world_removed, unregister_placement_instance_root,
};

/// 新正式候选、活动批次或作者预览根落地时O(1)登记其稳定ID。
pub(crate) fn register_placement_instance_root(
    add: On<Add<ScenePlacementInstance>>,
    mut commands: Commands,
    roots: Query<&ScenePlacementInstance>,
    mut index: ResMut<PlacementInstanceIndex>,
) {
    let Ok(instance) = roots.get(add.entity) else {
        return; // 防御同帧异常移除；没有完整组件就不建立无身份索引。
    };
    if index.add_root(add.entity, instance) {
        crate::authoring::placement_preview_ownership::reconcile_added_root(&mut commands, add.entity);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use bevy::world_serialization::{WorldAssetRoot, WorldInstanceReady};
    use feathrise_scene::{SubsceneActive, SubsceneInstance};
    use feathrise_scene_content::SceneId;
    use feathrise_scene_core::residency::SceneInstanceOwner;
    use bevy::world_serialization::{WorldAsset, WorldInstanceSpawner};
    use feathrise_scene_content::ScenePlacementRecord;

    fn record(id: &str) -> ScenePlacementRecord {
        ScenePlacementRecord {
            collision_layer: Default::default(), mesh_lod: None,
            terrain_binding: None,
            editor: Default::default(),
            terrain_patch: None,
            id: id.to_owned(),
            asset_path: "gltf/model.glb".to_owned(),
            asset_target: Default::default(), // 根索引测试沿用完整Scene0。
            building_preset_id: None,         // 根索引夹具是普通摆放。
            courtyard: None,                  // 独立摆放记录不属于任何院落副本。
            translation: [0.0; 3],
            height_mode: feathrise_scene_content::ScenePlacementHeightMode::FixedHeight, // 根索引测试不访问R16。
            terrain_offset: 0.0, // 固定高度不携带离地偏移。
            yaw_degrees: 0.0,
            scale: [1.0; 3],
        }
    }

    #[derive(Resource)]
    struct TestTarget(SceneId);

    #[derive(Resource, Default)]
    struct TestMatches(Vec<Entity>);

    fn collect_active_roots(
        index: Res<PlacementInstanceIndex>,
        target: Res<TestTarget>,
        roots: Query<(Entity, &ScenePlacementInstance)>,
        mut matches: ResMut<TestMatches>,
    ) {
        matches.0.clear();
        index.for_each_active_root(&target.0, "model", &roots, |entity| matches.0.push(entity));
    }

    #[test]
    fn outer_activity_tracks_only_the_owning_instance_and_its_active_batch() {
        let scene = SceneId::parse("MAP-outer-activity").unwrap();
        let mut app = App::new();
        app.init_resource::<PlacementInstanceIndex>();
        install_placement_instance_lifecycle(&mut app);
        let world = app.world_mut();
        let main = world.spawn_empty().id();
        let batch = world.spawn(SubsceneActive).id();
        let instance = SubsceneInstance {
            path: feathrise_scene_content::SceneInstancePath::root(scene.clone()),
            source_scene_id: scene, generation: 1, batch,
        };
        let owner = world.spawn(instance.clone()).id();
        let root = world.spawn(SceneInstanceOwner(owner)).id();
        let revision = |world: &World, root| world.resource::<PlacementInstanceIndex>().outer_activity_revision(world, root);
        let before = revision(world, root).unwrap();
        let other = world.spawn(SubsceneActive).id();
        let other_owner = world.spawn(SubsceneInstance { batch: other, ..instance.clone() }).id();
        world.despawn(other);
        world.despawn(other_owner);
        assert_eq!(revision(world, root), Some(before));
        assert_eq!(revision(world, main), Some(0));

        world.entity_mut(batch).insert(SubsceneActive);
        let replaced = revision(world, root).unwrap();
        assert_ne!(replaced, before);
        world.entity_mut(batch).remove::<SubsceneActive>();
        assert_eq!(revision(world, root), None);
        world.entity_mut(batch).insert(SubsceneActive);
        let rebuilt = revision(world, root).unwrap();
        assert_ne!(rebuilt, replaced);
        world.entity_mut(owner).insert(SubsceneInstance { generation: 2, ..instance.clone() });
        let changed = revision(world, root).unwrap();
        assert_ne!(changed, rebuilt);
        world.entity_mut(owner).remove::<SubsceneInstance>();
        assert_eq!(revision(world, root), None);
        world.entity_mut(owner).insert(instance);
        assert_ne!(revision(world, root).unwrap(), changed);
        world.despawn(owner);
        assert_eq!(revision(world, root), None);
        world.despawn(batch);
        assert!(world.resource::<PlacementInstanceIndex>().outer_count() == 0);
    }

    #[test]
    fn placement_owner_lifecycle_invalidates_only_its_root_and_recreated_root() {
        let scene = SceneId::parse("MAP-owner-source").unwrap();
        let mut app = App::new();
        app.init_resource::<PlacementInstanceIndex>()
            .add_observer(register_placement_instance_root)
            .add_observer(unregister_placement_instance_root);
        install_placement_instance_lifecycle(&mut app);
        let root = app.world_mut().spawn(ScenePlacementInstance::new(&scene, &record("a"))).id();
        let sibling = app.world_mut().spawn(ScenePlacementInstance::new(&scene, &record("b"))).id();
        let mut unrelated = record("other");
        unrelated.asset_path = "gltf/other.glb".into();
        app.world_mut().spawn(ScenePlacementInstance::new(&scene, &unrelated));
        let owner_a = app.world_mut().spawn_empty().id();
        let owner_b = app.world_mut().spawn_empty().id();
        let snapshot = |app: &App| {
            let index = app.world().resource::<PlacementInstanceIndex>();
            (index.root_revision(root).unwrap(), index.root_revision(sibling).unwrap())
        };
        let initial = snapshot(&app);
        app.world_mut().entity_mut(owner_a).insert(SceneInstanceOwner(owner_b));
        assert_eq!(initial, snapshot(&app)); // 非 placement 实体的归属不影响实例凭据。

        app.world_mut().entity_mut(root).insert(SceneInstanceOwner(owner_a));
        let inserted = snapshot(&app);
        assert_ne!(inserted.0, initial.0);
        assert_eq!(inserted.1, initial.1);
        app.world_mut().entity_mut(root).insert(SceneInstanceOwner(owner_b));
        let replaced = snapshot(&app);
        assert_ne!(replaced.0, inserted.0);
        app.world_mut().entity_mut(root).remove::<SceneInstanceOwner>();
        let removed = snapshot(&app);
        assert_ne!(removed.0, replaced.0);
        app.world_mut().entity_mut(root).insert(SceneInstanceOwner(owner_a));
        let rebuilt = snapshot(&app);
        assert_ne!(rebuilt.0, removed.0);
        assert_eq!(rebuilt.1, initial.1);

        app.world_mut().despawn(root);
        let replacement = app.world_mut().spawn((ScenePlacementInstance::new(&scene, &record("a")), SceneInstanceOwner(owner_a))).id();
        let index = app.world().resource::<PlacementInstanceIndex>();
        assert_eq!(index.root_revision(root), None);
        assert_ne!(index.root_revision(replacement), Some(rebuilt.0));
        assert_eq!(index.root_revision(sibling), Some(initial.1));
    }

    #[test]
    fn lifecycle_index_finds_only_matching_active_scene_root() {
        let map = SceneId::parse("MAP-root-index").expect("测试场景ID合法");
        let other_scene = SceneId::parse("MAP-root-index-other").expect("另一场景ID合法");
        let mut app = App::new();
        app.init_resource::<PlacementInstanceIndex>()
            .insert_resource(TestTarget(map.clone()))
            .init_resource::<TestMatches>()
            .add_observer(register_placement_instance_root)
            .add_observer(unregister_placement_instance_root)
            .add_systems(Update, collect_active_roots);
        let expected = app
            .world_mut()
            .spawn(ScenePlacementInstance::new(&map, &record("model")))
            .id();
        let other = app
            .world_mut()
            .spawn(ScenePlacementInstance::new(&other_scene, &record("model")))
            .id();
        app.update();
        assert_eq!(app.world().resource::<TestMatches>().0, vec![expected]); // 跨场景同名根不能取得写入资格。
        app.world_mut().despawn(expected);
        app.update();
        assert!(app.world().resource::<TestMatches>().0.is_empty()); // despawn必须立即撤销旧索引信用。
        assert!(app.world().resource::<PlacementInstanceIndex>().roots_for(&map, "model").is_empty());
        assert!(app.world().get_entity(other).is_ok()); // 测试中的另一场景根仍保留。
    }

    #[test]
    fn selected_root_revision_tracks_component_replacements() {
        let scene = SceneId::parse("MAP-source-index").unwrap();
        let other_scene = SceneId::parse("MAP-source-index-other").unwrap();
        let mut app = App::new();
        app.init_resource::<PlacementInstanceIndex>()
            .add_observer(register_placement_instance_root)
            .add_observer(observe_placement_asset_inserted)
            .add_observer(observe_placement_world_inserted)
            .add_observer(observe_placement_world_removed)
            .add_observer(unregister_placement_instance_root);
        let a = app.world_mut().spawn(ScenePlacementInstance::new(&scene, &record("a"))).id();
        let b = app.world_mut().spawn(ScenePlacementInstance::new(&other_scene, &record("b"))).id();
        let index = app.world().resource::<PlacementInstanceIndex>();
        let original = index.root_revision(a).unwrap();

        // 同路径新作者快照或 World 资源替换也会让先前冻结的实例清单失效。
        app.world_mut().entity_mut(a).insert(ScenePlacementInstance::new(&scene, &record("a")));
        let revision = app.world().resource::<PlacementInstanceIndex>().root_revision(a).unwrap();
        assert_ne!(revision, original);
        app.world_mut().entity_mut(a).insert(WorldAssetRoot(Handle::default()));
        let next = app.world().resource::<PlacementInstanceIndex>().root_revision(a).unwrap();
        assert_ne!(next, revision);
        app.world_mut().entity_mut(a).remove::<WorldAssetRoot>();
        let revision = app.world().resource::<PlacementInstanceIndex>().root_revision(a).unwrap();
        assert_ne!(revision, next);

        let mut changed = record("b");
        changed.asset_path = "gltf/other.glb".into();
        app.world_mut().entity_mut(b).insert(ScenePlacementInstance::new(&other_scene, &changed));
        let index = app.world().resource::<PlacementInstanceIndex>();
        assert_eq!(index.root_revision(a), Some(revision)); // 别的摆放即使换源也不能撤销选中实例。

        // 同一实体也可能被另一场景的另一条摆放记录替换，旧身份不能继续命中。
        app.world_mut().entity_mut(b).insert(ScenePlacementInstance::new(&scene, &record("replacement")));
        let index = app.world().resource::<PlacementInstanceIndex>();
        assert!(index.roots_for(&other_scene, "b").is_empty());
        assert_eq!(index.roots_for(&scene, "replacement"), &[b]);

        app.world_mut().despawn(a);
        app.world_mut().despawn(b);
        let index = app.world().resource::<PlacementInstanceIndex>();
        assert_eq!(index.root_revision(a), None);
        assert_eq!(index.root_revision(b), None);
    }

    #[test]
    fn selected_root_revision_ignores_other_instances_and_rejects_recreated_roots() {
        let scene = SceneId::parse("MAP-source-revision").unwrap();
        let mut app = App::new();
        app.init_resource::<PlacementInstanceIndex>()
            .add_observer(register_placement_instance_root)
            .add_observer(observe_placement_asset_inserted)
            .add_observer(observe_placement_world_inserted)
            .add_observer(observe_placement_world_removed)
            .add_observer(unregister_placement_instance_root);
        let first = app.world_mut().spawn(ScenePlacementInstance::new(&scene, &record("first"))).id();
        let original = app.world().resource::<PlacementInstanceIndex>().root_revision(first).unwrap();

        // 即使同源，另一个实例的加载换代也不能打断当前实例。
        let other = app.world_mut().spawn(ScenePlacementInstance::new(&scene, &record("other"))).id();
        app.world_mut().entity_mut(other).insert(WorldAssetRoot(Handle::default()));
        app.world_mut().entity_mut(other).remove::<WorldAssetRoot>();
        assert_eq!(app.world().resource::<PlacementInstanceIndex>().root_revision(first), Some(original));

        // 所选实例作者快照换代、退出及重建均不能复用旧票据。
        app.world_mut().entity_mut(first).insert(ScenePlacementInstance::new(&scene, &record("first")));
        let changed = app.world().resource::<PlacementInstanceIndex>().root_revision(first).unwrap();
        assert_ne!(changed, original);
        app.world_mut().despawn(first);
        assert_eq!(app.world().resource::<PlacementInstanceIndex>().root_revision(first), None);
        let new_root = app.world_mut().spawn(ScenePlacementInstance::new(&scene, &record("first"))).id();
        let recreated = app.world().resource::<PlacementInstanceIndex>().root_revision(new_root).unwrap();
        assert_ne!(recreated, original);
        assert_ne!(recreated, changed);
    }

    #[test]
    fn identity_index_keeps_replaced_and_removed_root_slots_consistent() {
        let scene = SceneId::parse("MAP-source-members").unwrap();
        let other_scene = SceneId::parse("MAP-source-members-other").unwrap();
        let mut app = App::new();
        app.init_resource::<PlacementInstanceIndex>()
            .add_observer(register_placement_instance_root)
            .add_observer(observe_placement_asset_inserted)
            .add_observer(observe_placement_world_inserted)
            .add_observer(unregister_placement_instance_root);
        let a = app.world_mut().spawn(ScenePlacementInstance::new(&scene, &record("model"))).id();
        let b = app.world_mut().spawn(ScenePlacementInstance::new(&scene, &record("model"))).id();
        let c = app.world_mut().spawn(ScenePlacementInstance::new(&scene, &record("model"))).id();
        let mut other_record = record("other");
        other_record.asset_path = "gltf/other.glb".into();
        let other = app.world_mut().spawn(ScenePlacementInstance::new(&scene, &other_record)).id();
        let remote = app.world_mut().spawn(ScenePlacementInstance::new(&other_scene, &record("remote"))).id();
        assert_eq!(app.world().resource::<PlacementInstanceIndex>().roots_for(&scene, "model"), &[a, b, c]);
        let source_revision = app.world().resource::<PlacementInstanceIndex>().source_revision("gltf/model.glb").unwrap();
        assert_eq!(app.world().resource::<PlacementInstanceIndex>().roots_for_source("gltf/model.glb"), &[a, b, c, remote]);

        // 同实体换源保留原身份槽位；中间根退出后需修复被交换根的槽位。
        other_record.id = "model".into();
        app.world_mut().entity_mut(b).insert(ScenePlacementInstance::new(&scene, &other_record));
        let index = app.world().resource::<PlacementInstanceIndex>();
        assert_eq!(index.roots_for(&scene, "model"), &[a, b, c]);
        assert_eq!(index.roots_for(&scene, "other"), &[other]);
        assert_eq!(index.roots_for(&other_scene, "remote"), &[remote]);
        assert_ne!(index.source_revision("gltf/model.glb"), Some(source_revision));
        assert_eq!(index.roots_for_source("gltf/other.glb"), &[other, b]);
        assert!(!index.roots_for_source("gltf/model.glb").contains(&b));

        app.world_mut().despawn(a);
        app.world_mut().despawn(c); // 连续删除交换后的根，也覆盖按 placement ID 的反向槽位。
        let index = app.world().resource::<PlacementInstanceIndex>();
        assert_eq!(index.roots_for(&scene, "model"), &[b]);
        assert_eq!(index.roots_for_source("gltf/model.glb"), &[remote]);

        app.world_mut().entity_mut(b).insert(ScenePlacementInstance::new(&other_scene, &record("replacement")));
        let index = app.world().resource::<PlacementInstanceIndex>();
        assert_eq!(index.roots_for(&scene, "other"), &[other]);
        assert_eq!(index.roots_for(&other_scene, "remote"), &[remote]);
        assert!(index.roots_for(&scene, "model").is_empty());
        assert_eq!(index.roots_for(&other_scene, "replacement"), &[b]);
    }

    #[test]
    fn root_revision_tracks_world_lifecycle_and_never_reuses_deleted_root() {
        let scene = SceneId::parse("MAP-source-world").unwrap();
        let mut app = App::new();
        app.init_resource::<PlacementInstanceIndex>()
            .add_observer(register_placement_instance_root)
            .add_observer(observe_placement_asset_inserted)
            .add_observer(observe_placement_world_inserted)
            .add_observer(observe_placement_world_removed)
            .add_observer(observe_placement_world_ready)
            .add_observer(unregister_placement_instance_root);
        let root = app.world_mut().spawn(ScenePlacementInstance::new(&scene, &record("model"))).id();
        let mut revision = app.world().resource::<PlacementInstanceIndex>().root_revision(root).unwrap();

        // 同路径新作者快照、World 插入、换代、完成和移除都撤销该根的凭据。
        app.world_mut().entity_mut(root).insert(ScenePlacementInstance::new(&scene, &record("model")));
        let next = app.world().resource::<PlacementInstanceIndex>().root_revision(root).unwrap();
        assert_ne!(next, revision);
        revision = next;
        for _ in 0..2 {
            app.world_mut().entity_mut(root).insert(WorldAssetRoot(Handle::default()));
            let next = app.world().resource::<PlacementInstanceIndex>().root_revision(root).unwrap();
            assert_ne!(next, revision);
            revision = next;
        }
        let instance_id = WorldInstanceSpawner::default().spawn(Handle::<WorldAsset>::default());
        app.world_mut().trigger(WorldInstanceReady { entity: root, instance_id });
        let next = app.world().resource::<PlacementInstanceIndex>().root_revision(root).unwrap();
        assert_ne!(next, revision);
        revision = next;
        app.world_mut().entity_mut(root).remove::<WorldAssetRoot>();
        let last = app.world().resource::<PlacementInstanceIndex>().root_revision(root).unwrap();
        assert_ne!(last, revision);

        app.world_mut().despawn(root);
        assert_eq!(app.world().resource::<PlacementInstanceIndex>().root_revision(root), None);
        let replacement = app.world_mut().spawn(ScenePlacementInstance::new(&scene, &record("model"))).id();
        let index = app.world().resource::<PlacementInstanceIndex>();
        assert_ne!(index.root_revision(replacement), Some(last));
        assert_eq!(index.roots_for(&scene, "model"), &[replacement]);
    }
}
