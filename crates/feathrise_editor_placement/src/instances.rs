//! 实例组件替换、外层归属与加载代次变化时，定向撤销该根的几何与选中凭据。
use bevy::{
    prelude::*,
    world_serialization::{WorldAssetRoot, WorldInstance, WorldInstanceReady},
}; // 场景实例来源与加载代次共同撤销旧票据。
use feathrise_editor_scene_model::placement::instances::PlacementInstanceIndex;
use feathrise_scene::{ScenePlacementInstance, SubsceneActive, SubsceneInstance}; // 外层活动批次和实例身份与根共同决定可编辑性。
use feathrise_scene_core::residency::SceneInstanceOwner; // placement根的来源域变化只撤销所属来源。

pub(super) fn install(app: &mut App) {
    install_placement_instance_lifecycle(app);
    app.init_resource::<PlacementInstanceIndex>()
        .add_observer(observe_placement_asset_inserted)
        .add_observer(observe_placement_world_inserted)
        .add_observer(observe_placement_world_removed)
        .add_observer(observe_placement_world_ready)
        .add_observer(unregister_placement_instance_root);
}

/// 安装外层活动及实例归属观察器；每次事件只更新常数个索引槽。
pub fn install_placement_instance_lifecycle(app: &mut App) {
    app.add_observer(observe_subscene_inserted::<SubsceneActive>)
        .add_observer(observe_subscene_removed::<SubsceneActive>)
        .add_observer(observe_subscene_inserted::<SubsceneInstance>)
        .add_observer(observe_subscene_removed::<SubsceneInstance>)
        .add_observer(observe_placement_owner_inserted)
        .add_observer(observe_placement_owner_removed);
}

fn observe_subscene_inserted<T: Component>(
    event: On<Insert<T>>,
    mut index: ResMut<PlacementInstanceIndex>,
) {
    index.update_outer(event.entity);
}

fn observe_subscene_removed<T: Component>(
    event: On<Remove<T>>,
    mut index: ResMut<PlacementInstanceIndex>,
) {
    index.remove_outer(event.entity);
}

fn observe_placement_owner_inserted(
    insert: On<Insert<SceneInstanceOwner>>,
    mut index: ResMut<PlacementInstanceIndex>,
) {
    index.invalidate_root(insert.entity);
}

fn observe_placement_owner_removed(
    remove: On<Remove<SceneInstanceOwner>>,
    mut index: ResMut<PlacementInstanceIndex>,
) {
    index.invalidate_root(remove.entity);
}

/// 根组件移除或实体销毁时从所属ID小集合交换删除。
pub fn unregister_placement_instance_root(
    remove: On<Remove<ScenePlacementInstance>>,
    mut index: ResMut<PlacementInstanceIndex>,
) {
    index.remove_root(remove.entity);
}

/// 同一实体上的组件替换也可能换源或作者版本；旧清单不能继续认领该实例。
pub fn observe_placement_asset_inserted(
    insert: On<Insert<ScenePlacementInstance>>,
    roots: Query<&ScenePlacementInstance>,
    mut index: ResMut<PlacementInstanceIndex>,
) {
    let Ok(instance) = roots.get(insert.entity) else {
        return;
    };
    index.replace_root(insert.entity, instance.scene_id(), instance.id(), instance.asset_path());
}

/// WorldAssetRoot 被替换时，旧场景层级和图元不得借用原先的来源证明。
pub fn observe_placement_world_inserted(
    insert: On<Insert<WorldAssetRoot>>,
    mut index: ResMut<PlacementInstanceIndex>,
) {
    index.invalidate_root(insert.entity);
}

pub fn observe_placement_world_removed(
    remove: On<Remove<WorldAssetRoot>>,
    mut index: ResMut<PlacementInstanceIndex>,
) {
    index.invalidate_root(remove.entity);
}

/// 热重载可能复用同一个根和实例 ID，完成事件也必须使旧的几何认领失效。
pub fn observe_placement_world_ready(
    ready: On<WorldInstanceReady>,
    instances: Query<&WorldInstance>,
    mut index: ResMut<PlacementInstanceIndex>,
) {
    // 同一实体可能已由另一个 World 接管。只丢弃明确来自旧实例的回执，同 ID 热重载仍撤销凭据。
    if instances.get(ready.entity).is_ok_and(|instance| **instance != ready.instance_id) { return; }
    index.invalidate_root(ready.entity);
}
