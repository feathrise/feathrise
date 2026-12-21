//! 释放旧候选组。外部接管的实体保留自己的资产，直到真实销毁才撤销来源。

use bevy::{asset::io::embedded::EmbeddedAssetRegistry, prelude::*};
use feathrise_editor_core::retirement::AuthoringRetirement;
use feathrise_editor_mesh_projection_model::{BUDGET, CandidatePrimitive, CandidateSurface, NodeSurfaceCandidate, VisibilityPair,
    candidate_asset::MeshCandidateAsset, group_watch};
use std::collections::VecDeque;

/// 外部接管的组仍持有候选资产；仅在冲突时登记，组销毁后再释放注册和强句柄。
#[derive(Resource, Default)]
pub(super) struct RetainedGroupAssets {
    pending: VecDeque<(Entity, MeshCandidateAsset)>,
}

fn retain_for_group(world: &mut World, group: Entity, asset: MeshCandidateAsset) {
    world.get_resource_or_init::<RetainedGroupAssets>().pending.push_back((group, asset));
}

/// 只轮询发生冲突的组，避免外部删除标记或观察者后遗留资产；每帧按既有预算推进。
pub(super) fn release_retained_assets(registry: Res<EmbeddedAssetRegistry>,
    mut retained: Option<ResMut<RetainedGroupAssets>>, mut retirement: ResMut<AuthoringRetirement>,
    entities: Query<(), bevy::ecs::query::Allow<bevy::ecs::entity_disabling::Disabled>>) {
    let Some(retained) = retained.as_mut() else { return; };
    for _ in 0..retained.pending.len().min(BUDGET) {
        let (group, asset) = retained.pending.pop_front().expect("已核对待检查资产数");
        // 驻留停用只暂停显示。由外部接管的组仍使用这些句柄，销毁后才能释放。
        if entities.contains(group) {
            retained.pending.push_back((group, asset));
        } else {
            retirement.push(asset.retire(&registry));
        }
    }
}

fn owns_group(world: &World, group: Entity, node: Entity) -> bool {
    world.get::<NodeSurfaceCandidate>(group).is_some_and(|marker| marker.node == node)
        && world.get::<ChildOf>(group).map(ChildOf::parent) == Some(node)
}


/// 先拆监听，再按同一批次的预算回收两类可见性组。未完成时外层候选继续持有文档与资产。
pub(super) fn reclaim(world: &mut World, surface: &mut CandidateSurface, asset: &MeshCandidateAsset,
    parent_cursor: &mut Option<usize>, error: &mut Option<String>, budget: usize) -> Result<bool, String> {
    group_watch::release(world, surface.group, surface.forced_group);
    if !surface.proof.retire(world, budget) { return Ok(false); }
    if let Some(forced) = surface.forced_group {
        if !surface.owns_group(world) {
            // 任一组被接管时，另一组也可能仍在显示这份候选。
            for group in [surface.group, forced] {
                if world.get_entity(group).is_ok() { retain_for_group(world, group, asset.clone()); }
            }
            return Err("候选配对表面已被其他操作接管".into());
        }
        let result = reclaim_group(world, forced, surface.node, parent_cursor, budget);
        if matches!(result, Ok(false)) { return Ok(false); }
        if let Err(reason) = result {
            if world.get_entity(forced).is_ok() { retain_for_group(world, forced, asset.clone()); }
            *error = Some(reason);
        }
        let group = surface.group;
        if owns_group(world, group, surface.node)
            && world.get::<Visibility>(group) == Some(&Visibility::Hidden)
            && world.get::<VisibilityPair>(group).is_some_and(|pair| pair.forced == forced) {
            world.entity_mut(group).remove::<VisibilityPair>();
        }
        surface.forced_group = None;
        *parent_cursor = None;
        return Ok(false);
    }
    let result = reclaim_group(world, surface.group, surface.node, parent_cursor, budget);
    if matches!(result, Ok(false)) { return Ok(false); }
    if result.is_err() && world.get_entity(surface.group).is_ok() {
        // 延续外部持有的强引用；外层只释放自己这一份，不占用唯一退休槽。
        retain_for_group(world, surface.group, asset.clone());
    }
    match error.take() { Some(reason) => Err(reason), None => result }
}

/// 历史交接产生的候选组也复用此有界回收，不得删除外部插入的子实体。
fn reclaim_group(world: &mut World, group: Entity, node: Entity,
    parent_cursor: &mut Option<usize>, budget: usize) -> Result<bool, String> {
    if world.get_entity(group).is_err() { return Ok(true); }
    if !owns_group(world, group, node) { return Err("候选组已被其他操作接管".into()); }
    for _ in 0..budget {
        if !owns_group(world, group, node) { return Err("候选组在回收期间被其他操作接管".into()); }
        if world.get::<Visibility>(group) != Some(&Visibility::Hidden) {
            return Err("候选组的显示状态已被其他操作接管".into());
        }
        let child = world.get::<Children>(group).and_then(|children| children.last()).copied();
        if let Some(child) = child {
            if world.get::<CandidatePrimitive>(child).is_none_or(|marker| marker.group != group)
                || world.get::<ChildOf>(child).map(ChildOf::parent) != Some(group)
                || world.get::<Children>(child).is_some_and(|children| !children.is_empty())
            { return Err("候选组包含外部实体，已保留该组".into()); }
            world.despawn(child);
            continue;
        }
        let Some(mut children) = world.get_mut::<Children>(node) else { return Err("候选组父节点已失效".into()); };
        let end = parent_cursor.unwrap_or(children.len()).min(children.len());
        let start = end.saturating_sub(budget);
        let Some(offset) = children[start..end].iter().rposition(|child| *child == group) else {
            *parent_cursor = Some(if start == 0 { children.len() } else { start });
            return Ok(false);
        };
        let last = children.len() - 1;
        children.swap(start + offset, last);
        drop(children);
        world.despawn(group);
        *parent_cursor = None;
        return Ok(true);
    }
    Ok(false)
}


#[cfg(test)]
mod tests {
    use super::*;
    use bevy::{asset::{AssetApp, AssetPlugin}, gltf::Gltf};
    use feathrise_editor_mesh_projection_model::candidate_lifecycle::{CandidateLifecycle, CandidateSlot};

    #[test]
    fn failed_retirement_transfers_the_asset_until_the_group_is_despawned() {
        let mut app = App::new();
        app.insert_resource(crate::operations());
        app.add_plugins((MinimalPlugins, AssetPlugin::default()))
            .init_asset::<Gltf>()
            .init_resource::<AuthoringRetirement>()
            .add_systems(Update, release_retained_assets);
        let world = app.world_mut();
        let node = world.spawn_empty().id();
        let group = world.spawn((NodeSurfaceCandidate { node }, Transform::IDENTITY,
            Visibility::Hidden, ChildOf(node))).id();
        let owned = world.spawn((CandidatePrimitive { group }, ChildOf(group))).id();
        let foreign = world.spawn(ChildOf(group)).id();
        let bytes = b"candidate asset kept during conflict".to_vec();
        let asset = MeshCandidateAsset::register(world.resource::<EmbeddedAssetRegistry>(),
            world.resource::<AssetServer>(), bytes.clone());
        let path = asset.gltf().unwrap().path().expect("已登记候选路径").path().to_path_buf();
        let mut slot = CandidateSlot::<u64, ()>::default();
        assert!(slot.retire_owned(CandidateLifecycle::from_visible(
            1, asset, group, node, ())).is_ok());

        assert!(slot.retire_step(world, 16).is_err());
        assert!(!slot.retiring()); // 冲突只报告一次，不阻塞下次编辑。
        assert!(world.get_entity(owned).is_ok());
        assert!(world.get_entity(foreign).is_ok());
        assert_eq!(world.resource::<RetainedGroupAssets>().pending.iter()
            .filter(|(entity, _)| *entity == group).count(), 1);
        // 检查真实注册来源仍存在，随后归还它以验证安全回收路径。
        let registry = world.resource::<EmbeddedAssetRegistry>();
        let retained = registry.remove_asset(&path).expect("冲突期间不能撤掉来源");
        assert_eq!(retained.value(), bytes);
        registry.insert_asset(path.clone(), &path, retained.value().to_vec());
        assert!(slot.retire_step(world, 16).unwrap());

        // 外部实体先自行离开；下一次预算检查才释放销毁组的来源和句柄。
        world.entity_mut(foreign).insert(ChildOf(node));
        world.despawn(group);
        assert!(world.get_entity(group).is_err());
        assert!(world.get_entity(foreign).is_ok());
        app.update();
        let world = app.world_mut();
        assert!(world.resource::<RetainedGroupAssets>().pending.is_empty());
        assert!(world.resource::<EmbeddedAssetRegistry>().remove_asset(&path).is_none());
    }

    #[test]
    fn reparented_group_retains_the_candidate_asset_and_releases_its_slot() {
        let mut app = App::new();
        app.insert_resource(crate::operations());
        app.add_plugins((MinimalPlugins, AssetPlugin::default()))
            .init_asset::<Gltf>()
            .init_resource::<AuthoringRetirement>()
            .add_systems(Update, release_retained_assets);
        let world = app.world_mut();
        let node = world.spawn_empty().id();
        let new_owner = world.spawn_empty().id();
        let group = world.spawn((NodeSurfaceCandidate { node }, Transform::IDENTITY,
            Visibility::Inherited, ChildOf(new_owner))).id();
        let asset = MeshCandidateAsset::register(world.resource::<EmbeddedAssetRegistry>(),
            world.resource::<AssetServer>(), b"reparented".to_vec());
        let path = asset.gltf().unwrap().path().unwrap().path().to_path_buf();
        let mut slot = CandidateSlot::<u64, ()>::default();
        assert!(slot.retire_owned(CandidateLifecycle::from_visible(
            1, asset, group, node, ())).is_ok());

        assert!(slot.retire_step(world, 16).is_err());
        assert!(!slot.retiring());
        assert_eq!(world.get::<Visibility>(group), Some(&Visibility::Inherited));
        assert_eq!(world.get::<ChildOf>(group).unwrap().parent(), new_owner);
        // 被接管的实体暂时停用仍应保有内嵌来源。
        world.entity_mut(group).insert(bevy::ecs::entity_disabling::Disabled);
        app.update();
        let world = app.world_mut();
        assert_eq!(world.get::<ChildOf>(group).unwrap().parent(), new_owner);
        assert_eq!(world.resource::<RetainedGroupAssets>().pending.len(), 1);
        let registry = world.resource::<EmbeddedAssetRegistry>();
        let retained = registry.remove_asset(&path).expect("外部持有时不能撤销来源");
        registry.insert_asset(path.clone(), &path, retained.value().to_vec());
        world.despawn(group);
        assert!(world.get_entity(new_owner).is_ok());
        app.update();
        let world = app.world_mut();
        assert!(world.resource::<RetainedGroupAssets>().pending.is_empty());
        assert!(world.resource::<EmbeddedAssetRegistry>().remove_asset(&path).is_none());
    }

    #[test]
    fn stolen_pair_keeps_both_groups_and_their_shared_asset() {
        let mut app = App::new();
        app.insert_resource(crate::operations());
        app.add_plugins((MinimalPlugins, AssetPlugin::default())).init_asset::<Gltf>()
            .init_resource::<AuthoringRetirement>().add_systems(Update, release_retained_assets);
        let world = app.world_mut();
        let node = world.spawn_empty().id();
        let group = world.spawn((NodeSurfaceCandidate { node }, Transform::IDENTITY,
            Visibility::Hidden, ChildOf(node))).id();
        let forced = world.spawn((NodeSurfaceCandidate { node }, Transform::IDENTITY,
            Visibility::Hidden, ChildOf(node))).id();
        world.entity_mut(group).insert(VisibilityPair { forced });
        let child = world.spawn((CandidatePrimitive { group: forced }, ChildOf(forced))).id();
        let asset = MeshCandidateAsset::register(world.resource::<EmbeddedAssetRegistry>(),
            world.resource::<AssetServer>(), b"paired candidate".to_vec());
        let path = asset.gltf().unwrap().path().unwrap().path().to_path_buf();
        let mut slot = CandidateSlot::<(), ()>::default();
        assert!(slot.retire_owned(CandidateLifecycle::from_visible_pair(
            (), asset, group, Some(forced), node, Visibility::Inherited, ())).is_ok());
        world.entity_mut(group).remove::<VisibilityPair>();

        assert!(slot.retire_step(world, 8).is_err());
        assert!(world.get_entity(child).is_ok());
        assert_eq!(world.resource::<RetainedGroupAssets>().pending.len(), 2);
        world.despawn(group);
        app.update();
        assert_eq!(app.world().resource::<RetainedGroupAssets>().pending.len(), 1);
        let registry = app.world().resource::<EmbeddedAssetRegistry>();
        let bytes = registry.remove_asset(&path).expect("另一组存活期间须保留资产");
        registry.insert_asset(path.clone(), &path, bytes.value().to_vec());
        app.world_mut().despawn(forced);
        app.update();
        assert!(app.world().resource::<EmbeddedAssetRegistry>().remove_asset(&path).is_none());
    }

    #[test]
    fn retained_assets_advance_past_live_groups_and_ignore_removed_markers() {
        let mut app = App::new();
        app.insert_resource(crate::operations());
        app.add_plugins((MinimalPlugins, AssetPlugin::default()))
            .init_asset::<Gltf>()
            .init_resource::<AuthoringRetirement>()
            .add_systems(Update, release_retained_assets);
        let world = app.world_mut();
        for _ in 0..BUDGET {
            let group = world.spawn_empty().id();
            retain_for_group(world, group, MeshCandidateAsset::test_asset());
        }
        let node = world.spawn_empty().id();
        let group = world.spawn(NodeSurfaceCandidate { node }).id();
        let asset = MeshCandidateAsset::register(world.resource::<EmbeddedAssetRegistry>(),
            world.resource::<AssetServer>(), b"still owned externally".to_vec());
        let path = asset.gltf().unwrap().path().unwrap().path().to_path_buf();
        retain_for_group(world, group, asset);
        // 冲突方可以移除候选标记，但实体仍在时来源必须继续存在。
        world.entity_mut(group).remove::<NodeSurfaceCandidate>();
        app.update();
        app.update();
        let world = app.world_mut();
        assert!(world.resource::<RetainedGroupAssets>().pending.iter().any(|(entity, _)| *entity == group));
        let registry = world.resource::<EmbeddedAssetRegistry>();
        let bytes = registry.remove_asset(&path).expect("存活的无标记组仍须保留来源");
        registry.insert_asset(path.clone(), &path, bytes.value().to_vec());
        world.despawn(group);
        // 队首长期存活也不能阻塞后续销毁组；按预算轮转即可回收。
        app.update();
        app.update();
        let world = app.world();
        assert!(!world.resource::<RetainedGroupAssets>().pending.iter().any(|(entity, _)| *entity == group));
        assert_eq!(world.resource::<RetainedGroupAssets>().pending.len(), BUDGET);
        assert!(world.resource::<EmbeddedAssetRegistry>().remove_asset(&path).is_none());
    }

    #[test]
    fn multiple_assets_for_one_group_are_released_with_the_same_budget() {
        let mut app = App::new();
        app.insert_resource(crate::operations());
        app.add_plugins((MinimalPlugins, AssetPlugin::default()))
            .init_asset::<Gltf>()
            .init_resource::<AuthoringRetirement>()
            .add_systems(Update, release_retained_assets);
        let world = app.world_mut();
        let group = world.spawn_empty().id();
        for _ in 0..BUDGET {
            retain_for_group(world, group, MeshCandidateAsset::test_asset());
        }
        let last = MeshCandidateAsset::register(world.resource::<EmbeddedAssetRegistry>(),
            world.resource::<AssetServer>(), b"last retained asset".to_vec());
        let path = last.gltf().unwrap().path().unwrap().path().to_path_buf();
        retain_for_group(world, group, last);
        world.despawn(group);
        app.update();
        let world = app.world();
        assert_eq!(world.resource::<RetainedGroupAssets>().pending.len(), 1);
        let registry = world.resource::<EmbeddedAssetRegistry>();
        let bytes = registry.remove_asset(&path).expect("未轮到的资产应继续持有");
        registry.insert_asset(path.clone(), &path, bytes.value().to_vec());
        app.update();
        let world = app.world();
        assert!(world.resource::<RetainedGroupAssets>().pending.is_empty());
        assert!(world.resource::<EmbeddedAssetRegistry>().remove_asset(&path).is_none());
    }

    #[test]
    fn retirement_is_bounded_and_preserves_foreign_children() {
        let mut world = World::new();
        let node = world.spawn_empty().id();
        let group = world.spawn((NodeSurfaceCandidate { node }, Visibility::Hidden, ChildOf(node))).id();
        let foreign = world.spawn(ChildOf(group)).id();
        for _ in 0..3 { world.spawn((CandidatePrimitive { group }, ChildOf(group))); }
        let mut cursor = None;
        assert!(!reclaim_group(&mut world, group, node, &mut cursor, 2).unwrap());
        assert!(reclaim_group(&mut world, group, node, &mut cursor, 2).is_err());
        assert!(world.get_entity(foreign).is_ok());
        assert!(world.get_entity(group).is_ok());
    }

    #[test]
    fn retirement_does_not_delete_a_reparented_group_or_an_owned_child_with_foreign_descendants() {
        let mut world = World::new();
        let node = world.spawn_empty().id();
        let other = world.spawn_empty().id();
        let group = world.spawn((NodeSurfaceCandidate { node }, Visibility::Hidden, ChildOf(node))).id();
        let child = world.spawn((CandidatePrimitive { group }, ChildOf(group))).id();
        let foreign = world.spawn(ChildOf(child)).id();
        let mut cursor = None;
        assert!(reclaim_group(&mut world, group, node, &mut cursor, 4).is_err());
        assert!(world.get_entity(foreign).is_ok());
        world.entity_mut(group).insert(ChildOf(other));
        assert!(reclaim_group(&mut world, group, node, &mut cursor, 4).is_err());
        assert_eq!(world.get::<ChildOf>(group).unwrap().parent(), other);
    }
}
