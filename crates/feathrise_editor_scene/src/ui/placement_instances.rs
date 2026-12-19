//! 场景摆放实例的生命周期索引，按对象、来源和活动批次复核同一显示根。

use std::collections::HashMap; // 稳定placement ID直接命中同时存在的活动、候选与退役小集合。

use bevy::{prelude::*, world_serialization::{WorldAssetRoot, WorldInstanceReady}}; // 场景实例来源与加载代次共同撤销旧票据。
use feathrise_scene_content::SceneId; // 同名placement不能跨场景提供作者写入目标。
use feathrise_scene::{ScenePlacementInstance, SubsceneActive, SubsceneInstance}; // 外层活动批次和实例身份与根共同决定可编辑性。
use feathrise_scene_core::residency::SceneInstanceOwner; // placement根的来源域变化只撤销所属来源。

#[derive(Debug)]
struct RootIdentity {
    scene: SceneId,
    placement: String,
    slot: usize,
    source: String,
    source_slot: usize,
}

/// 全局实例根按稳定placement ID登记；每个ID只会并存少量批次代次。
///
/// 【功能设计】正式场景可有8192条placement，数值左拖每一档都必须O(1)定位目标。
/// 根的Add/Remove生命周期只更新一个HashMap槽，候选与退役根仍留在同ID小数组中，
/// 最终通过`scene_id + is_active + id`三重条件失败关闭。
#[derive(Resource, Debug, Default)]
pub(crate) struct PlacementInstanceIndex {
    roots_by_scene: HashMap<SceneId, HashMap<String, Vec<Entity>>>, // 同图同ID通常不超过活动、候选和少量退役根；跨场景身份独立回收。
    roots_by_source: HashMap<String, Vec<Entity>>, // 同一 GLB 的实时引用直接命中，源编辑不遍历整个场景。
    source_revisions: HashMap<String, u64>,
    next_source_revision: u64,
    identity_by_root: HashMap<Entity, RootIdentity>, // 反向槽位让同ID根退出时无需遍历集合。
    outer_revisions: HashMap<Entity, u64>, // 仅登记尚存的子场景实例与活动批次。
    membership_revision: u64, // 成员、作者快照或World来源变化时撤销已有实例清单。
    next_root_revision: u64,
    root_revisions: HashMap<Entity, u64>, // 未保存草稿只认领选中实例，其他同源根变化不影响它。
}

impl PlacementInstanceIndex {
    pub(crate) fn root_revision(&self, root: Entity) -> Option<u64> {
        self.root_revisions.get(&root).copied()
    }

    /// 每次网格投影只认领一个根。无关子场景的装卸不能中断它正在显示的拖动。
    /// 实例与活动批次共用单调序号，任一方更换都会改变较新的序号，缺失即撤销资格。
    pub(crate) fn outer_activity_revision(&self, world: &World, root: Entity) -> Option<u64> {
        let Some(owner) = world.get::<SceneInstanceOwner>(root) else { return Some(0); };
        let instance = world.get::<SubsceneInstance>(owner.0)?;
        world.get::<SubsceneActive>(instance.batch)?;
        Some(*self.outer_revisions.get(&owner.0)?.max(self.outer_revisions.get(&instance.batch)?))
    }

    fn next_revision(&mut self) -> u64 {
        self.next_root_revision = self.next_root_revision.checked_add(1).expect("场景实例凭据已耗尽");
        self.next_root_revision
    }

    fn record_root_change(&mut self, root: Entity) {
        let Some(source) = self.identity_by_root.get(&root).map(|identity| identity.source.clone()) else { return; };
        let revision = self.next_revision();
        self.root_revisions.insert(root, revision);
        self.record_source_change(&source);
    }

    fn record_source_change(&mut self, source: &str) {
        self.next_source_revision = self.next_source_revision.checked_add(1).expect("场景来源成员凭据已耗尽");
        self.source_revisions.insert(source.to_owned(), self.next_source_revision);
    }

    pub(crate) fn roots_for_source(&self, source: &str) -> &[Entity] {
        self.roots_by_source.get(source).map_or(&[], Vec::as_slice)
    }

    pub(crate) fn source_revision(&self, source: &str) -> Option<u64> {
        self.source_revisions.get(source).copied()
    }

    pub(crate) fn roots_for(&self, scene_id: &SceneId, placement_id: &str) -> &[Entity] {
        self.roots_by_scene.get(scene_id).and_then(|placements| placements.get(placement_id))
            .map_or(&[], Vec::as_slice)
    } // 作者遮蔽同时处理同ID活动/候选代次，不能用仅Active的写入入口遗漏Pending。

    pub(crate) fn membership_revision(&self) -> u64 {
        self.membership_revision // Presentation只比较标量，稳定帧不会枚举根。
    }

    fn register_identity_root(&mut self, root: Entity, scene: &SceneId, placement: &str, source: &str) {
        let roots = self.roots_by_scene.entry(scene.clone()).or_default()
            .entry(placement.to_owned()).or_default();
        let slot = roots.len();
        roots.push(root);
        let source_roots = self.roots_by_source.entry(source.to_owned()).or_default();
        let source_slot = source_roots.len();
        source_roots.push(root);
        self.identity_by_root.insert(root, RootIdentity { scene: scene.clone(), placement: placement.to_owned(), slot,
            source: source.to_owned(), source_slot });
    }

    fn remove_source_root(&mut self, root: Entity, source: &str, slot: usize) {
        let mut moved = None;
        let empty = self.roots_by_source.get_mut(source).is_some_and(|roots| {
            debug_assert_eq!(roots.get(slot), Some(&root));
            roots.swap_remove(slot);
            moved = roots.get(slot).copied();
            roots.is_empty()
        });
        if let Some(moved) = moved && let Some(identity) = self.identity_by_root.get_mut(&moved) {
            identity.source_slot = slot;
        }
        if empty {
            self.roots_by_source.remove(source);
            self.source_revisions.remove(source);
        } else {
            self.record_source_change(source);
        }
    }

    fn change_root_source(&mut self, root: Entity, source: &str) {
        let Some(identity) = self.identity_by_root.get(&root) else { return; };
        if identity.source == source { return; }
        let (old, slot) = (identity.source.clone(), identity.source_slot);
        self.remove_source_root(root, &old, slot);
        let roots = self.roots_by_source.entry(source.to_owned()).or_default();
        let slot = roots.len();
        roots.push(root);
        let identity = self.identity_by_root.get_mut(&root).expect("换源根身份仍在");
        identity.source = source.to_owned();
        identity.source_slot = slot;
    }

    /// 同一实体被替换为另一条摆放身份时，也要撤销旧索引；不能只观察 Remove。
    fn remove_identity_root(&mut self, root: Entity, identity: RootIdentity) {
        self.remove_source_root(root, &identity.source, identity.source_slot);
        let mut moved = None;
        let empty_scene = self.roots_by_scene.get_mut(&identity.scene).is_some_and(|placements| {
            let last = placements.get_mut(&identity.placement).is_some_and(|roots| {
                debug_assert_eq!(roots.get(identity.slot), Some(&root));
                roots.swap_remove(identity.slot);
                moved = roots.get(identity.slot).copied();
                roots.is_empty()
            });
            if last { placements.remove(&identity.placement); }
            placements.is_empty()
        });
        if let Some(moved) = moved && let Some(location) = self.identity_by_root.get_mut(&moved) {
            location.slot = identity.slot; // 交换后维护反向槽位，不扫描同ID根。
        }
        if empty_scene { self.roots_by_scene.remove(&identity.scene); }
    }

    /// 对当前场景和稳定ID的全部活动根执行小集合回调，不枚举其他placement。
    pub(crate) fn for_each_active_root(
        &self,
        scene_id: &SceneId,
        placement_id: &str,
        roots: &Query<(Entity, &ScenePlacementInstance)>,
        mut visit: impl FnMut(Entity),
    ) {
        let Some(candidates) = self
            .roots_by_scene
            .get(scene_id)
            .and_then(|placements| placements.get(placement_id))
        else {
            return; // 当前场景实例尚未生成。
        };
        for &entity in candidates {
            if roots.get(entity).is_ok_and(|(_, instance)| {
                instance.scene_id() == scene_id && instance.id() == placement_id && instance.is_active()
            }) {
                visit(entity); // 正常路径唯一命中；异常重复活动根沿用旧逻辑全部重施。
            }
        }
    }

}

/// 安装外层活动及实例归属观察器；每次事件只更新常数个索引槽。
pub(crate) fn install_placement_instance_lifecycle(app: &mut App) {
    app.add_observer(observe_subscene_inserted::<SubsceneActive>)
        .add_observer(observe_subscene_removed::<SubsceneActive>)
        .add_observer(observe_subscene_inserted::<SubsceneInstance>)
        .add_observer(observe_subscene_removed::<SubsceneInstance>)
        .add_observer(observe_placement_owner_inserted)
        .add_observer(observe_placement_owner_removed);
}

fn observe_subscene_inserted<T: Component>(event: On<Insert<T>>, mut index: ResMut<PlacementInstanceIndex>) {
    let revision = index.next_revision();
    index.outer_revisions.insert(event.entity, revision);
}

fn observe_subscene_removed<T: Component>(event: On<Remove<T>>, mut index: ResMut<PlacementInstanceIndex>) {
    index.outer_revisions.remove(&event.entity);
}

fn observe_placement_owner_inserted(insert: On<Insert<SceneInstanceOwner>>, mut index: ResMut<PlacementInstanceIndex>) {
    record_placement_owner_change(&mut index, insert.entity);
}

fn observe_placement_owner_removed(remove: On<Remove<SceneInstanceOwner>>, mut index: ResMut<PlacementInstanceIndex>) {
    record_placement_owner_change(&mut index, remove.entity);
}

fn record_placement_owner_change(index: &mut PlacementInstanceIndex, root: Entity) {
    if index.identity_by_root.contains_key(&root) {
        index.membership_revision = index.membership_revision.wrapping_add(1);
        index.record_root_change(root); // 仅根自身归属变化撤销自己的凭据，普通子节点不触发全图扫描。
    }
}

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
    if index.identity_by_root.contains_key(&add.entity) {
        return; // 防御重复Add，不推进虚假的成员修订。
    }
    let scene_id = instance.scene_id();
    let placement_id = instance.id();
    index.register_identity_root(add.entity, scene_id, placement_id, instance.asset_path());
    index.record_root_change(add.entity);
    index.membership_revision = index.membership_revision.wrapping_add(1); // 新活动候选可能改变当前选择汇总。
    crate::authoring::placement_preview_ownership::reconcile_added_root(&mut commands, add.entity);
}

/// 根组件移除或实体销毁时从所属ID小集合交换删除。
pub(crate) fn unregister_placement_instance_root(
    remove: On<Remove<ScenePlacementInstance>>,
    mut index: ResMut<PlacementInstanceIndex>,
) {
    index.root_revisions.remove(&remove.entity);
    let Some(identity) = index.identity_by_root.remove(&remove.entity) else {
        return; // 未完成Add登记的异常实体没有可撤销信用。
    };
    index.remove_identity_root(remove.entity, identity);
    index.membership_revision = index.membership_revision.wrapping_add(1);
}

/// 同一实体上的组件替换也可能换源或作者版本；旧清单不能继续认领该实例。
pub(crate) fn observe_placement_asset_inserted(
    insert: On<Insert<ScenePlacementInstance>>,
    roots: Query<&ScenePlacementInstance>,
    mut index: ResMut<PlacementInstanceIndex>,
) {
    let Ok(instance) = roots.get(insert.entity) else { return; };
    let scene_id = instance.scene_id();
    let placement_id = instance.id();
    if !index.identity_by_root.get(&insert.entity)
        .is_some_and(|old| &old.scene == scene_id && old.placement == placement_id)
    {
        if let Some(old) = index.identity_by_root.remove(&insert.entity) {
            index.remove_identity_root(insert.entity, old);
        }
        index.register_identity_root(insert.entity, scene_id, placement_id, instance.asset_path());
    } else {
        index.change_root_source(insert.entity, instance.asset_path());
    }
    // 即使路径相同，正式根可能原位换了作者快照；只比较路径会让旧身份继续有效。
    index.membership_revision = index.membership_revision.wrapping_add(1);
    index.record_root_change(insert.entity);
}

/// WorldAssetRoot 被替换时，旧场景层级和图元不得借用原先的来源证明。
pub(crate) fn observe_placement_world_inserted(
    insert: On<Insert<WorldAssetRoot>>,
    mut index: ResMut<PlacementInstanceIndex>,
) {
    if index.identity_by_root.contains_key(&insert.entity) {
        index.membership_revision = index.membership_revision.wrapping_add(1);
        index.record_root_change(insert.entity);
    }
}

pub(crate) fn observe_placement_world_removed(
    remove: On<Remove<WorldAssetRoot>>,
    mut index: ResMut<PlacementInstanceIndex>,
) {
    if index.identity_by_root.contains_key(&remove.entity) {
        index.membership_revision = index.membership_revision.wrapping_add(1);
        index.record_root_change(remove.entity);
    }
}

/// 热重载可能复用同一个根和实例 ID，完成事件也必须使旧的几何认领失效。
pub(crate) fn observe_placement_world_ready(
    ready: On<WorldInstanceReady>,
    mut index: ResMut<PlacementInstanceIndex>,
) {
    if index.identity_by_root.contains_key(&ready.entity) {
        index.membership_revision = index.membership_revision.wrapping_add(1);
        index.record_root_change(ready.entity);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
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
        assert!(world.resource::<PlacementInstanceIndex>().outer_revisions.is_empty());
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
