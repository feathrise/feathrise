//! 新根首次登记时由场景核对作者预览。换源和退役由摆放插件独立维护。
use bevy::{ecs::{query::QueryEntityError, system::SystemParam}, prelude::*};
use feathrise_scene::{ScenePlacementInstance, SubsceneActive, SubsceneInstance};
use feathrise_scene_content::SceneId;
use feathrise_scene_core::residency::SceneInstanceOwner;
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
    if index.add_root(add.entity, instance.scene_id(), instance.id(), instance.asset_path()) {
        crate::authoring::placement_preview_ownership::reconcile_added_root(&mut commands, add.entity);
    }
}

/// 同一批次的不同归属可能共享最新修订，单看修订号无法撤销原位换归属或换代前的投影。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum OuterActivity {
    Main,
    Subscene { owner: Entity, batch: Entity, generation: u64, revision: u64 },
}

fn active_subscene(
    instance: Option<&SubsceneInstance>,
    active: impl FnOnce(Entity) -> bool,
) -> Option<&SubsceneInstance> {
    instance.filter(|instance| active(instance.batch))
}

/// 只按地址查 ECS。原位修改不会触发插入观察器，写入时必须读取当前归属与活动门。
#[derive(SystemParam)]
pub(crate) struct PlacementRoots<'w, 's> {
    handoff: Option<Res<'w, crate::authoring::WaterFileHandoff>>,
    status: Option<Res<'w, feathrise_scene::ScenePlacementRuntimeStatus>>,
    roots: Query<'w, 's, (&'static ScenePlacementInstance, Option<&'static SceneInstanceOwner>)>,
    instances: Query<'w, 's, &'static SubsceneInstance>,
    active: Query<'w, 's, (), With<SubsceneActive>>,
}

impl PlacementRoots<'_, '_> {
    pub(crate) fn building_handoff_pending(
        &self, scene: &SceneId, record: &feathrise_scene_content::ScenePlacementRecord,
    ) -> bool {
        record.building_preset_id.is_some() && self.handoff.as_ref()
            .is_some_and(|handoff| handoff.building_adoption_pending_for(scene, self.status.as_deref()))
    }

    pub(crate) fn get(&self, root: Entity) -> Result<(Entity, &ScenePlacementInstance), QueryEntityError> {
        self.roots.get(root).map(|(instance, _)| (root, instance))
    }

    pub(crate) fn is_active(&self, root: Entity, scene: &SceneId, id: &str) -> bool {
        self.active_instance(root, scene, id).is_some()
    }

    pub(crate) fn active_instance(&self, root: Entity, scene: &SceneId, id: &str) -> Option<&ScenePlacementInstance> {
        let (instance, owner) = self.roots.get(root).ok()?;
        if instance.scene_id() != scene || instance.id() != id || !instance.is_active() { return None; }
        if let Some(owner) = owner {
            active_subscene(self.instances.get(owner.0).ok(), |batch| self.active.contains(batch))?;
        }
        Some(instance)
    }
}

/// 只检查当前场景同一稳定 ID 的小集合。外层撤回后，仍在队列中等待回收的摆放不能接受写入。
pub(crate) fn for_each_active_root(
    index: &PlacementInstanceIndex,
    scene_id: &SceneId,
    placement_id: &str,
    roots: &PlacementRoots,
    mut visit: impl FnMut(Entity),
) {
    for &entity in index.roots_for(scene_id, placement_id) {
        if roots.is_active(entity, scene_id, placement_id) {
            visit(entity);
        }
    }
}

/// 投影跨帧持有实例，除观察器记录的修订外还要复核同一实体原位更新的真实代次与批次。
pub(crate) fn outer_activity_revision(index: &PlacementInstanceIndex, world: &World, root: Entity) -> Option<OuterActivity> {
    let entity = world.get_entity(root).ok()?;
    let Some(&SceneInstanceOwner(owner)) = entity.get::<SceneInstanceOwner>() else { return Some(OuterActivity::Main); };
    let instance = active_subscene(world.get::<SubsceneInstance>(owner), |batch| world.get::<SubsceneActive>(batch).is_some())?;
    Some(OuterActivity::Subscene {
        owner, batch: instance.batch, generation: instance.generation,
        revision: index.outer_activity_revision(owner, instance.batch)?,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use bevy::world_serialization::{WorldAssetRoot, WorldInstanceReady};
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
        roots: PlacementRoots,
        mut matches: ResMut<TestMatches>,
    ) {
        matches.0.clear();
        for_each_active_root(&index, &target.0, "model", &roots, |entity| matches.0.push(entity));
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
        let revision = |world: &World, root| outer_activity_revision(world.resource(), world, root);
        let before = revision(world, root).unwrap();
        let other = world.spawn(SubsceneActive).id();
        let other_owner = world.spawn(SubsceneInstance { batch: other, ..instance.clone() }).id();
        world.despawn(other);
        world.despawn(other_owner);
        assert_eq!(revision(world, root), Some(before));
        assert_eq!(revision(world, main), Some(OuterActivity::Main));

        // 同一批次激活前登记的两个实例共享批次修订。直接换归属也必须撤销之前的投影。
        let sibling = world.spawn(instance.clone()).id();
        world.entity_mut(batch).insert(SubsceneActive);
        let replaced = revision(world, root).unwrap();
        assert_ne!(replaced, before);
        world.get_mut::<SceneInstanceOwner>(root).unwrap().0 = sibling;
        assert_ne!(revision(world, root).unwrap(), replaced);
        world.get_mut::<SceneInstanceOwner>(root).unwrap().0 = owner;
        assert_eq!(revision(world, root), Some(replaced));
        world.despawn(sibling);
        world.entity_mut(batch).remove::<SubsceneActive>();
        assert_eq!(revision(world, root), None);
        world.entity_mut(batch).insert(SubsceneActive);
        let rebuilt = revision(world, root).unwrap();
        assert_ne!(rebuilt, replaced);
        // 原位写入不会触发 Insert。即便另一个批次也活动，旧票据不能借它继续投影。
        let another = world.spawn(SubsceneActive).id();
        world.get_mut::<SubsceneInstance>(owner).unwrap().batch = another;
        assert_ne!(revision(world, root), Some(rebuilt));
        world.get_mut::<SubsceneInstance>(owner).unwrap().batch = batch;
        world.despawn(another);
        world.get_mut::<SubsceneInstance>(owner).unwrap().generation = 2;
        assert_ne!(revision(world, root), Some(rebuilt));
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
    fn outer_retirement_revokes_writes_before_inner_placement_cleanup() {
        let scene = SceneId::parse("MAP-outer-retirement").unwrap();
        let mut app = App::new();
        app.init_resource::<PlacementInstanceIndex>()
            .insert_resource(TestTarget(scene.clone()))
            .init_resource::<TestMatches>()
            .add_observer(register_placement_instance_root)
            .add_observer(observe_placement_asset_inserted)
            .add_observer(unregister_placement_instance_root)
            .add_systems(Update, collect_active_roots);
        install_placement_instance_lifecycle(&mut app);
        let batch = app.world_mut().spawn_empty().id();
        let owner = app.world_mut().spawn(SubsceneInstance {
            path: feathrise_scene_content::SceneInstancePath::root(scene.clone()),
            source_scene_id: scene.clone(), generation: 1, batch,
        }).id();
        let root = app.world_mut().spawn((
            ScenePlacementInstance::new(&scene, &record("model")), SceneInstanceOwner(owner),
        )).id();
        let check = |app: &mut App, expected: &[Entity]| {
            app.update();
            assert_eq!(app.world().resource::<TestMatches>().0.as_slice(), expected);
            assert!(app.world().get::<ScenePlacementInstance>(root).unwrap().is_active());
        };
        check(&mut app, &[]); // 内层已经可用，外层候选尚未采用。
        app.world_mut().entity_mut(batch).insert(SubsceneActive);
        check(&mut app, &[root]);
        // 原批次仍活动，但当前实例已原位换到未采用的批次。即时写入与跨帧投影须一起拒绝。
        let pending = app.world_mut().spawn_empty().id();
        app.world_mut().get_mut::<SubsceneInstance>(owner).unwrap().batch = pending;
        check(&mut app, &[]);
        assert_eq!(outer_activity_revision(app.world().resource(), app.world(), root), None);
        app.world_mut().get_mut::<SubsceneInstance>(owner).unwrap().batch = batch;
        app.world_mut().despawn(pending);
        check(&mut app, &[root]);
        app.world_mut().entity_mut(batch).remove::<SubsceneActive>();
        check(&mut app, &[]);
        // 旧实体原位换作者版本，也不能绕过已撤回的外层门。
        app.world_mut().entity_mut(root).insert(ScenePlacementInstance::new(&scene, &record("model")));
        check(&mut app, &[]);
        app.world_mut().entity_mut(batch).insert(SubsceneActive);
        check(&mut app, &[root]);
        app.world_mut().despawn(owner);
        check(&mut app, &[]);
        app.world_mut().despawn(batch);
        app.world_mut().despawn(root);
        let index = app.world().resource::<PlacementInstanceIndex>();
        assert_eq!(index.outer_count(), 0);
        assert!(index.roots_for(&scene, "model").is_empty());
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
    fn late_world_ready_does_not_revoke_the_replacement_instance() {
        use bevy::world_serialization::{WorldInstance, world_instance_spawner};
        let mut app = App::new();
        app.init_resource::<PlacementInstanceIndex>()
            .init_resource::<WorldInstanceSpawner>()
            .add_observer(register_placement_instance_root)
            .add_observer(observe_placement_world_ready)
            .add_systems(Update, world_instance_spawner);
        let scene = SceneId::parse("MAP-late-world").unwrap();
        let root = app.world_mut().spawn((
            ScenePlacementInstance::new(&scene, &record("model")), WorldAssetRoot(Handle::default()),
        )).id();
        // 让 Bevy 真正分配并替换 WorldInstance，旧实例的迟到完成不能撤销当前作业。
        app.update();
        let old = **app.world().get::<WorldInstance>(root).unwrap();
        app.world_mut().entity_mut(root).insert(WorldAssetRoot(Handle::default()));
        app.update();
        let current = **app.world().get::<WorldInstance>(root).unwrap();
        assert_ne!(old, current);
        let revision = |app: &App| app.world().resource::<PlacementInstanceIndex>().root_revision(root).unwrap();
        let before = revision(&app);
        app.world_mut().trigger(WorldInstanceReady { entity: root, instance_id: old });
        assert_eq!(revision(&app), before);
        app.world_mut().trigger(WorldInstanceReady { entity: root, instance_id: current });
        assert_ne!(revision(&app), before);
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
