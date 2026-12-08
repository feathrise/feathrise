//! placement实例根的生命周期索引；网格水连续编辑不得按ID扫描整个场景。

use std::collections::HashMap; // 稳定placement ID直接命中同时存在的活动、候选与退役小集合。

use bevy::{prelude::*, world_serialization::{WorldAssetRoot, WorldInstanceReady}}; // 场景实例来源与加载代次共同撤销旧票据。
use feathrise_scene_content::SceneId; // 同名placement不能跨场景提供作者写入目标。
use feathrise_scene::{DynamicWaterMeshOverrideStatus, ScenePlacementInstance, SubsceneActive, SubsceneInstance}; // 外层活动批次和实例身份与根共同决定可编辑性。
use feathrise_scene_core::residency::SceneInstanceOwner; // placement根的来源域变化只撤销所属来源。

#[derive(Debug)]
struct RootIdentity {
    scene: SceneId,
    placement: String,
    slot: usize,
}

#[derive(Debug)]
struct SourceLocation {
    scene: SceneId,
    path: String,
    slot: usize,
}

#[derive(Debug, Default)]
struct SourceMembers {
    roots: Vec<Entity>,
    revision: u64,
}

/// 全局实例根按稳定placement ID登记；每个ID只会并存少量批次代次。
///
/// 【功能设计】正式场景可有8192条placement，数值左拖每一档都必须O(1)定位目标。
/// 根的Add/Remove生命周期只更新一个HashMap槽，候选与退役根仍留在同ID小数组中，
/// 最终通过`scene_id + is_active + id`三重条件失败关闭。
#[derive(Resource, Debug, Default)]
pub(crate) struct PlacementInstanceIndex {
    roots_by_scene: HashMap<SceneId, HashMap<String, Vec<Entity>>>, // 同图同ID通常不超过活动、候选和少量退役根；跨场景身份独立回收。
    identity_by_root: HashMap<Entity, RootIdentity>, // 反向槽位让同ID根退出时无需遍历集合。
    roots_by_source: HashMap<SceneId, HashMap<String, SourceMembers>>,
    source_by_root: HashMap<Entity, SourceLocation>, // 同源根可能很多，交换删除后直接修正被移动根的槽位。
    next_source_revision: u64, // 来源组清空再重建也必须取得新票据。
    outer_activity_revision: u64, // 子场景活动批次和实例组件换代可影响任意同源根。
    membership_revision: u64, // 成员、作者快照或World来源变化时撤销已有实例清单。
    next_root_revision: u64,
    root_revisions: HashMap<Entity, u64>, // 未保存草稿只认领选中实例，其他同源根变化不影响它。
    next_status_revision: u64, // 全局单调票据为每个场景内placement发布状态边沿。
    status_revisions: HashMap<SceneId, HashMap<String, u64>>, // 嵌套表允许稳定帧按`&SceneId + &str`零分配查询。
}

impl PlacementInstanceIndex {
    pub(crate) fn root_revision(&self, root: Entity) -> Option<u64> {
        self.root_revisions.get(&root).copied()
    }

    /// 所有子场景域共享的外层活动凭据；仅观察组件插入、替换和移除。
    pub(crate) fn outer_activity_revision(&self) -> u64 {
        self.outer_activity_revision
    }

    fn record_outer_activity_change(&mut self) {
        self.outer_activity_revision = self.outer_activity_revision.checked_add(1)
            .expect("子场景活动凭据已耗尽"); // 不回绕成仍可能持有的旧凭据。
    }

    fn record_root_change(&mut self, root: Entity) {
        if !self.identity_by_root.contains_key(&root) { return; }
        self.next_root_revision = self.next_root_revision.wrapping_add(1).max(1);
        self.root_revisions.insert(root, self.next_root_revision);
        if let Some(source) = self.source_by_root.get(&root)
            && let Some(members) = self.roots_by_source.get_mut(&source.scene).and_then(|paths| paths.get_mut(&source.path))
        {
            self.next_source_revision = self.next_source_revision.wrapping_add(1).max(1);
            members.revision = self.next_source_revision;
        }
    }

    /// 同源清单的票据仅覆盖组件生命周期；共享活动门仍须由调用方核对。
    pub(crate) fn source_revision(&self, scene_id: &SceneId, path: &str) -> Option<u64> {
        self.roots_by_source.get(scene_id)?.get(path).map(|members| members.revision)
    }

    /// 按游标逐项读取，无需一次复制或遍历全部同源实例；每帧继续前须复核来源票据。
    pub(crate) fn source_root(&self, scene_id: &SceneId, path: &str, cursor: usize) -> Option<Entity> {
        self.roots_by_source.get(scene_id)?.get(path)?.roots.get(cursor).copied()
    }

    fn register_source(&mut self, root: Entity, scene: &SceneId, path: &str) {
        if self.source_by_root.get(&root).is_some_and(|source| &source.scene == scene && source.path == path) { return; }
        self.remove_source(root);
        self.next_source_revision = self.next_source_revision.wrapping_add(1).max(1);
        let members = self.roots_by_source.entry(scene.clone()).or_default().entry(path.to_owned()).or_default();
        let slot = members.roots.len();
        members.roots.push(root);
        members.revision = self.next_source_revision;
        self.source_by_root.insert(root, SourceLocation { scene: scene.clone(), path: path.to_owned(), slot });
    }

    fn remove_source(&mut self, root: Entity) {
        let Some(source) = self.source_by_root.remove(&root) else { return; };
        let mut moved = None;
        let mut empty_scene = false;
        if let Some(paths) = self.roots_by_source.get_mut(&source.scene) {
            let empty = if let Some(members) = paths.get_mut(&source.path) {
                debug_assert_eq!(members.roots.get(source.slot), Some(&root));
                members.roots.swap_remove(source.slot);
                moved = members.roots.get(source.slot).copied();
                self.next_source_revision = self.next_source_revision.wrapping_add(1).max(1);
                members.revision = self.next_source_revision;
                members.roots.is_empty()
            } else { false };
            if empty { paths.remove(&source.path); }
            empty_scene = paths.is_empty();
        }
        if let Some(moved) = moved && let Some(location) = self.source_by_root.get_mut(&moved) {
            location.slot = source.slot;
        }
        if empty_scene { self.roots_by_source.remove(&source.scene); }
    }

    pub(crate) fn roots_for(&self, scene_id: &SceneId, placement_id: &str) -> &[Entity] {
        self.roots_by_scene.get(scene_id).and_then(|placements| placements.get(placement_id))
            .map_or(&[], Vec::as_slice)
    } // 作者遮蔽同时处理同ID活动/候选代次，不能用仅Active的写入入口遗漏Pending。

    pub(crate) fn membership_revision(&self) -> u64 {
        self.membership_revision // Presentation只比较标量，稳定帧不会枚举根。
    }

    pub(crate) fn status_revision(&self, scene_id: &SceneId, placement_id: &str) -> u64 {
        self.status_revisions
            .get(scene_id)
            .and_then(|placements| placements.get(placement_id))
            .copied()
            .unwrap_or_default() // 当前身份尚无运行时回执时保持零。
    }

    fn record_status_change(&mut self, scene_id: &SceneId, placement_id: &str) {
        self.next_status_revision = self.next_status_revision.wrapping_add(1).max(1);
        self.status_revisions
            .entry(scene_id.clone())
            .or_default()
            .insert(placement_id.to_owned(), self.next_status_revision); // 同ID跨场景拥有独立回执票据，切换场景不会被另一场景唤醒。
    }

    fn register_identity_root(&mut self, root: Entity, scene: &SceneId, placement: &str) {
        let roots = self.roots_by_scene.entry(scene.clone()).or_default()
            .entry(placement.to_owned()).or_default();
        let slot = roots.len();
        roots.push(root);
        self.identity_by_root.insert(root, RootIdentity { scene: scene.clone(), placement: placement.to_owned(), slot });
    }

    /// 同一实体被替换为另一条摆放身份时，也要撤销旧索引；不能只观察 Remove。
    fn remove_identity_root(&mut self, root: Entity, identity: RootIdentity) {
        let mut moved = None;
        let (last_root, empty_scene) = self.roots_by_scene.get_mut(&identity.scene).map(|placements| {
            let last = placements.get_mut(&identity.placement).is_some_and(|roots| {
                debug_assert_eq!(roots.get(identity.slot), Some(&root));
                roots.swap_remove(identity.slot);
                moved = roots.get(identity.slot).copied();
                roots.is_empty()
            });
            if last { placements.remove(&identity.placement); }
            (last, placements.is_empty())
        }).unwrap_or((false, false));
        if let Some(moved) = moved && let Some(location) = self.identity_by_root.get_mut(&moved) {
            location.slot = identity.slot; // 交换后维护反向槽位，不扫描同ID根。
        }
        if empty_scene { self.roots_by_scene.remove(&identity.scene); }
        if last_root {
            let empty = self.status_revisions.get_mut(&identity.scene).is_some_and(|statuses| {
                statuses.remove(&identity.placement);
                statuses.is_empty()
            });
            if empty { self.status_revisions.remove(&identity.scene); }
        } else {
            self.record_status_change(&identity.scene, &identity.placement);
        }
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
            return; // 当前Scene0根尚未生成时保持草稿，运行时状态会继续显示Pending。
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

fn observe_subscene_inserted<T: Component>(_: On<Insert<T>>, mut index: ResMut<PlacementInstanceIndex>) {
    index.record_outer_activity_change(); // 另一域的采用、实例换代也可能改变同源组。
}

fn observe_subscene_removed<T: Component>(_: On<Remove<T>>, mut index: ResMut<PlacementInstanceIndex>) {
    index.record_outer_activity_change(); // 旧批次实体仍在分帧清理时也要立即撤销信用。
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
        index.record_root_change(root); // 仅根自身归属变化影响它的同源组，普通子节点不触发全图扫描。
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
        return; // 防御重复Add，不推进虚假的成员或状态修订。
    }
    let scene_id = instance.scene_id();
    let placement_id = instance.id();
    index.register_identity_root(add.entity, scene_id, placement_id);
    index.register_source(add.entity, scene_id, instance.asset_path());
    index.record_root_change(add.entity);
    index.membership_revision = index.membership_revision.wrapping_add(1); // 新活动候选可能改变当前选择汇总。
    index.record_status_change(scene_id, placement_id); // 即使状态组件稍后Add，根成员变化也先撤销旧显示信用。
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
    index.remove_source(remove.entity);
    index.remove_identity_root(remove.entity, identity);
    index.membership_revision = index.membership_revision.wrapping_add(1); // 当前选择即使失去最后一根也会刷新为Pending。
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
        index.register_identity_root(insert.entity, scene_id, placement_id);
        index.record_status_change(scene_id, placement_id);
    }
    index.register_source(insert.entity, scene_id, instance.asset_path()); // 换源同时撤销旧组和新组票据。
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

/// Pending/Ready/Failed首次插入或替换后，只推进所属场景与placement的状态票据。
pub(crate) fn observe_placement_water_status_inserted(
    insert: On<Insert<DynamicWaterMeshOverrideStatus>>,
    roots: Query<&ScenePlacementInstance>,
    mut index: ResMut<PlacementInstanceIndex>,
) {
    let identity = roots
        .get(insert.entity)
        .map(|instance| (instance.scene_id().clone(), instance.id().to_owned()))
        .ok()
        .or_else(|| index.identity_by_root.get(&insert.entity).map(|identity| (identity.scene.clone(), identity.placement.clone())));
    if let Some((scene_id, placement_id)) = identity {
        index.record_status_change(&scene_id, &placement_id); // observer只做小字符串身份和HashMap更新。
    }
}

/// 状态显式移除或根销毁时撤销当前选择的旧Ready/Failed显示信用。
pub(crate) fn observe_placement_water_status_removed(
    remove: On<Remove<DynamicWaterMeshOverrideStatus>>,
    mut index: ResMut<PlacementInstanceIndex>,
) {
    let identity = index.identity_by_root.get(&remove.entity).map(|identity| (identity.scene.clone(), identity.placement.clone())); // 显式移除状态时根索引仍存在；despawn若已先移除根身份，则成员修订已经完成全部撤销。
    if let Some((scene_id, placement_id)) = identity {
        index.record_status_change(&scene_id, &placement_id); // 存活根失去状态时立即撤销旧Ready/Failed显示信用。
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
            asset_path: "gltf/water.glb".to_owned(),
            asset_target: Default::default(), // 根索引测试沿用完整Scene0。
            building_preset_id: None,         // 根索引夹具是普通摆放。
            courtyard: None,                  // 独立摆放记录不属于任何院落副本。
            translation: [0.0; 3],
            height_mode: feathrise_scene_content::ScenePlacementHeightMode::FixedHeight, // 根索引测试不访问R16。
            terrain_offset: 0.0, // 固定高度不携带离地偏移。
            yaw_degrees: 0.0,
            scale: [1.0; 3],
            water_surfaces: Vec::new(),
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
        index.for_each_active_root(&target.0, "water", &roots, |entity| matches.0.push(entity));
    }

    #[test]
    fn outer_activity_revision_tracks_subscene_insert_replace_remove_and_rebuild() {
        let scene = SceneId::parse("MAP-outer-activity").unwrap();
        let mut app = App::new();
        app.init_resource::<PlacementInstanceIndex>();
        install_placement_instance_lifecycle(&mut app);
        let revision = |app: &App| app.world().resource::<PlacementInstanceIndex>().outer_activity_revision();
        let before = revision(&app);
        let batch = app.world_mut().spawn(SubsceneActive).id();
        let added = revision(&app);
        assert_ne!(before, added);
        app.world_mut().entity_mut(batch).insert(SubsceneActive);
        let replaced = revision(&app);
        assert_ne!(added, replaced); // 替换也撤销已有活动证明。
        app.world_mut().entity_mut(batch).remove::<SubsceneActive>();
        let removed = revision(&app);
        assert_ne!(replaced, removed);
        app.world_mut().entity_mut(batch).insert(SubsceneActive);
        let rebuilt = revision(&app);
        assert_ne!(removed, rebuilt);
        assert_ne!(before, rebuilt);

        let instance = SubsceneInstance {
            path: feathrise_scene_content::SceneInstancePath::root(scene.clone()),
            source_scene_id: scene, generation: 1, batch,
        };
        let owner = app.world_mut().spawn(instance.clone()).id();
        let inserted = revision(&app);
        assert_ne!(rebuilt, inserted);
        app.world_mut().entity_mut(owner).insert(SubsceneInstance { generation: 2, ..instance.clone() });
        let replaced = revision(&app);
        assert_ne!(inserted, replaced);
        app.world_mut().entity_mut(owner).remove::<SubsceneInstance>();
        let removed = revision(&app);
        assert_ne!(replaced, removed);
        app.world_mut().entity_mut(owner).insert(instance);
        let rebuilt = revision(&app);
        assert_ne!(removed, rebuilt);
        app.world_mut().despawn(owner);
        assert_ne!(rebuilt, revision(&app));
    }

    #[test]
    fn placement_owner_lifecycle_invalidates_only_its_source_and_recreated_root() {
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
            (index.root_revision(root).unwrap(), index.root_revision(sibling).unwrap(),
                index.source_revision(&scene, "gltf/water.glb").unwrap(),
                index.source_revision(&scene, "gltf/other.glb").unwrap())
        };
        let initial = snapshot(&app);
        app.world_mut().entity_mut(owner_a).insert(SceneInstanceOwner(owner_b));
        assert_eq!(initial, snapshot(&app)); // 非placement实体的归属不影响来源清单。

        app.world_mut().entity_mut(root).insert(SceneInstanceOwner(owner_a));
        let inserted = snapshot(&app);
        assert_ne!(inserted.0, initial.0);
        assert_ne!(inserted.2, initial.2);
        assert_eq!((inserted.1, inserted.3), (initial.1, initial.3));
        app.world_mut().entity_mut(root).insert(SceneInstanceOwner(owner_b));
        let replaced = snapshot(&app);
        assert_ne!(replaced.0, inserted.0);
        assert_ne!(replaced.2, inserted.2);
        app.world_mut().entity_mut(root).remove::<SceneInstanceOwner>();
        let removed = snapshot(&app);
        assert_ne!(removed.0, replaced.0);
        assert_ne!(removed.2, replaced.2);
        app.world_mut().entity_mut(root).insert(SceneInstanceOwner(owner_a));
        let rebuilt = snapshot(&app);
        assert_ne!(rebuilt.0, removed.0);
        assert_ne!(rebuilt.2, removed.2);
        assert_eq!((rebuilt.1, rebuilt.3), (initial.1, initial.3));

        app.world_mut().despawn(root);
        let replacement = app.world_mut().spawn((ScenePlacementInstance::new(&scene, &record("a")), SceneInstanceOwner(owner_a))).id();
        let index = app.world().resource::<PlacementInstanceIndex>();
        assert_eq!(index.root_revision(root), None);
        assert_ne!(index.root_revision(replacement), Some(rebuilt.0));
        assert_ne!(index.source_revision(&scene, "gltf/water.glb"), Some(rebuilt.2));
        assert_eq!(index.root_revision(sibling), Some(initial.1));
        assert_eq!(index.source_revision(&scene, "gltf/other.glb"), Some(initial.3));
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
            .add_observer(observe_placement_water_status_inserted)
            .add_observer(observe_placement_water_status_removed)
            .add_systems(Update, collect_active_roots);
        let expected = app
            .world_mut()
            .spawn(ScenePlacementInstance::new(&map, &record("water")))
            .id();
        let other = app
            .world_mut()
            .spawn(ScenePlacementInstance::new(&other_scene, &record("water")))
            .id();
        app.update();
        assert_eq!(app.world().resource::<TestMatches>().0, vec![expected]); // 跨场景同名根不能取得写入资格。
        let first_revision = app
            .world()
            .resource::<PlacementInstanceIndex>()
            .status_revision(&map, "water");
        app.world_mut()
            .entity_mut(expected)
            .insert(DynamicWaterMeshOverrideStatus::Pending);
        let pending_revision = app
            .world()
            .resource::<PlacementInstanceIndex>()
            .status_revision(&map, "water");
        assert!(pending_revision > first_revision); // 首次状态插入只推进所属场景与placement票据。
        app.world_mut()
            .entity_mut(expected)
            .insert(DynamicWaterMeshOverrideStatus::Ready);
        assert!(
            app.world()
                .resource::<PlacementInstanceIndex>()
                .status_revision(&map, "water")
                > pending_revision
        ); // 替换状态通过Insert生命周期事件唤醒，不依赖Changed全表查询。

        app.world_mut().despawn(expected);
        app.update();
        assert!(app.world().resource::<TestMatches>().0.is_empty()); // despawn必须立即撤销旧索引信用。
        assert_eq!(
            app.world()
                .resource::<PlacementInstanceIndex>()
                .status_revision(&map, "water"),
            0,
        ); // 另一场景同名根仍存活时，旧图最后一根退出也必须完整清除状态墓碑。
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
    fn source_index_moves_and_deletes_members_without_invalidating_other_groups() {
        let scene = SceneId::parse("MAP-source-members").unwrap();
        let other_scene = SceneId::parse("MAP-source-members-other").unwrap();
        let mut app = App::new();
        app.init_resource::<PlacementInstanceIndex>()
            .add_observer(register_placement_instance_root)
            .add_observer(observe_placement_asset_inserted)
            .add_observer(observe_placement_world_inserted)
            .add_observer(unregister_placement_instance_root);
        let a = app.world_mut().spawn(ScenePlacementInstance::new(&scene, &record("water"))).id();
        let b = app.world_mut().spawn(ScenePlacementInstance::new(&scene, &record("water"))).id();
        let c = app.world_mut().spawn(ScenePlacementInstance::new(&scene, &record("water"))).id();
        let mut other_record = record("other");
        other_record.asset_path = "gltf/other.glb".into();
        let other = app.world_mut().spawn(ScenePlacementInstance::new(&scene, &other_record)).id();
        let remote = app.world_mut().spawn(ScenePlacementInstance::new(&other_scene, &record("remote"))).id();
        let index = app.world().resource::<PlacementInstanceIndex>();
        let initial = index.source_revision(&scene, "gltf/water.glb").unwrap();
        let other_initial = index.source_revision(&scene, "gltf/other.glb").unwrap();
        let remote_initial = index.source_revision(&other_scene, "gltf/water.glb").unwrap();
        assert_eq!((0..4).map(|cursor| index.source_root(&scene, "gltf/water.glb", cursor)).collect::<Vec<_>>(),
            vec![Some(a), Some(b), Some(c), None]); // 可暂停的游标逐项覆盖同源根。

        app.world_mut().entity_mut(remote).insert(WorldAssetRoot(Handle::default()));
        let index = app.world().resource::<PlacementInstanceIndex>();
        assert_eq!(index.source_revision(&scene, "gltf/water.glb"), Some(initial));
        assert_eq!(index.source_revision(&scene, "gltf/other.glb"), Some(other_initial));
        assert_ne!(index.source_revision(&other_scene, "gltf/water.glb"), Some(remote_initial));
        let remote_revision = index.source_revision(&other_scene, "gltf/water.glb").unwrap();

        // 同实体换源会撤销两组票据，中间根退出后需修复被交换根的槽位。
        other_record.id = "water".into();
        app.world_mut().entity_mut(b).insert(ScenePlacementInstance::new(&scene, &other_record));
        let index = app.world().resource::<PlacementInstanceIndex>();
        assert_ne!(index.source_revision(&scene, "gltf/water.glb"), Some(initial));
        assert_ne!(index.source_revision(&scene, "gltf/other.glb"), Some(other_initial));
        assert_eq!(index.source_revision(&other_scene, "gltf/water.glb"), Some(remote_revision));
        assert_eq!(index.source_root(&scene, "gltf/water.glb", 0), Some(a));
        assert_eq!(index.source_root(&scene, "gltf/water.glb", 1), Some(c));
        assert_eq!(index.source_root(&scene, "gltf/other.glb", 0), Some(other));
        assert_eq!(index.source_root(&scene, "gltf/other.glb", 1), Some(b));

        app.world_mut().despawn(a);
        app.world_mut().despawn(c); // 连续删除交换后的根，也覆盖按 placement ID 的反向槽位。
        let index = app.world().resource::<PlacementInstanceIndex>();
        assert_eq!(index.source_revision(&scene, "gltf/water.glb"), None);
        assert_eq!(index.roots_for(&scene, "water"), &[b]);
        let old_source_revision = index.source_revision(&scene, "gltf/other.glb").unwrap();

        app.world_mut().entity_mut(b).insert(ScenePlacementInstance::new(&other_scene, &record("replacement")));
        let index = app.world().resource::<PlacementInstanceIndex>();
        assert_ne!(index.source_revision(&scene, "gltf/other.glb"), Some(old_source_revision));
        assert_ne!(index.source_revision(&other_scene, "gltf/water.glb"), Some(remote_revision));
        assert_eq!(index.source_root(&scene, "gltf/other.glb", 0), Some(other));
        assert!(index.roots_for(&scene, "water").is_empty());
        assert_eq!(index.roots_for(&other_scene, "replacement"), &[b]);
    }

    #[test]
    fn source_revision_tracks_world_lifecycle_and_never_reuses_deleted_group() {
        let scene = SceneId::parse("MAP-source-world").unwrap();
        let mut app = App::new();
        app.init_resource::<PlacementInstanceIndex>()
            .add_observer(register_placement_instance_root)
            .add_observer(observe_placement_asset_inserted)
            .add_observer(observe_placement_world_inserted)
            .add_observer(observe_placement_world_removed)
            .add_observer(observe_placement_world_ready)
            .add_observer(unregister_placement_instance_root);
        let root = app.world_mut().spawn(ScenePlacementInstance::new(&scene, &record("water"))).id();
        let mut revision = app.world().resource::<PlacementInstanceIndex>().source_revision(&scene, "gltf/water.glb").unwrap();

        // 同路径新作者快照、World 插入、换代、完成和移除都撤销同源清单。
        app.world_mut().entity_mut(root).insert(ScenePlacementInstance::new(&scene, &record("water")));
        let next = app.world().resource::<PlacementInstanceIndex>().source_revision(&scene, "gltf/water.glb").unwrap();
        assert_ne!(next, revision);
        revision = next;
        for _ in 0..2 {
            app.world_mut().entity_mut(root).insert(WorldAssetRoot(Handle::default()));
            let next = app.world().resource::<PlacementInstanceIndex>().source_revision(&scene, "gltf/water.glb").unwrap();
            assert_ne!(next, revision);
            revision = next;
        }
        let instance_id = WorldInstanceSpawner::default().spawn(Handle::<WorldAsset>::default());
        app.world_mut().trigger(WorldInstanceReady { entity: root, instance_id });
        let next = app.world().resource::<PlacementInstanceIndex>().source_revision(&scene, "gltf/water.glb").unwrap();
        assert_ne!(next, revision);
        revision = next;
        app.world_mut().entity_mut(root).remove::<WorldAssetRoot>();
        let last = app.world().resource::<PlacementInstanceIndex>().source_revision(&scene, "gltf/water.glb").unwrap();
        assert_ne!(last, revision);

        app.world_mut().despawn(root);
        assert_eq!(app.world().resource::<PlacementInstanceIndex>().source_revision(&scene, "gltf/water.glb"), None);
        let replacement = app.world_mut().spawn(ScenePlacementInstance::new(&scene, &record("water"))).id();
        let index = app.world().resource::<PlacementInstanceIndex>();
        assert_ne!(index.source_revision(&scene, "gltf/water.glb"), Some(last));
        assert_eq!(index.source_root(&scene, "gltf/water.glb", 0), Some(replacement));
    }
}
