//! 直接网格候选未就绪时，保留上一作者画面并在交接后有界回收。

use bevy::{ecs::{entity_disabling::Disabled, query::Allow}, prelude::*};
use bevy::world_serialization::{WorldAssetRoot, WorldInstance, WorldInstanceSpawner};
use feathrise_editor_animation_model::media::AssetPreviewRetiredRoot;
use feathrise_scene::ScenePlacementInstance;
use feathrise_scene_content::SceneId;

use crate::authoring::EditorAuthoringSession;
use crate::components::EditorPlacedAsset;

/// 新候选持有唯一的旧视觉根；旧根不再进入摆放实例索引或取得作者写入资格。
#[derive(Component, Clone, Copy)]
pub(crate) struct RetainedVisual(Entity);

/// 同时记录父级，避免实体被别的操作重挂后仍以旧地址移动或回收它。
#[derive(Component, Clone, Copy)]
struct VisualOwner {
    owner: Entity,
    parent: Option<Entity>,
}

fn parent(world: &World, entity: Entity) -> Option<Entity> {
    world.get::<ChildOf>(entity).map(ChildOf::parent)
}

fn is_owned(world: &World, owner: Entity, visual: Entity) -> bool {
    world.get::<VisualOwner>(visual).is_some_and(|identity|
        identity.owner == owner && identity.parent == parent(world, visual))
        && world.get::<ScenePlacementInstance>(visual).is_none()
        && world.get::<EditorPlacedAsset>(visual).is_none()
}

/// 只有仍受当前候选拥有的完整旧画面，才能继续承担正式根遮蔽。
pub(crate) fn has_owned_visual(world: &World, owner: Entity) -> bool {
    world.get::<RetainedVisual>(owner).is_some_and(|visual| is_owned(world, owner, visual.0))
}

/// 沿用资产预览统一的 Last 分帧树回收器，不在输入帧递归销毁大型 GLB。
fn retire_visual(world: &mut World, root: Entity) {
    if let Ok(mut entity) = world.get_entity_mut(root) {
        entity.insert((Visibility::Hidden, AssetPreviewRetiredRoot));
        entity.remove::<WorldAssetRoot>(); // 先停止旧来源热更新，再允许跨帧回收后代。
    }
}

fn retire_owned_visual(world: &mut World, owner: Entity, visual: Entity) {
    if !is_owned(world, owner, visual) { return; }
    world.entity_mut(visual).remove::<VisualOwner>();
    retire_visual(world, visual);
}

/// 成功、候选退役或删除都经过此门；无论什么时候到达都不能触碰已被接管的实体。
pub(crate) fn finish(world: &mut World, owner: Entity) {
    let visual = world.get::<RetainedVisual>(owner).copied();
    if let Some(visual) = visual {
        world.entity_mut(owner).remove::<RetainedVisual>();
        retire_owned_visual(world, owner, visual.0);
    }
}

/// 保存清理会先移除实例身份而不是立即销毁候选；此时同样必须先隐藏旧画面。
pub(crate) fn release_removed_owner(
    event: On<Remove<ScenePlacementInstance>>,
    owners: Query<&RetainedVisual, Allow<Disabled>>,
    mut commands: Commands,
) {
    let Ok(visual) = owners.get(event.entity).copied() else { return; };
    let owner = event.entity;
    commands.queue(move |world: &mut World| {
        if world.get::<RetainedVisual>(owner).is_some_and(|current| current.0 == visual.0) {
            world.entity_mut(owner).remove::<RetainedVisual>();
        }
        retire_owned_visual(world, owner, visual.0);
    });
}

/// 实体被直接销毁时，组件移除顺序不应影响回退的精确释放。
pub(crate) fn release_removed_visual(
    event: On<Remove<RetainedVisual>>,
    owners: Query<&RetainedVisual, Allow<Disabled>>,
    mut commands: Commands,
) {
    let Ok(visual) = owners.get(event.entity).copied() else { return; };
    let owner = event.entity;
    commands.queue(move |world: &mut World| retire_owned_visual(world, owner, visual.0));
}

fn retire_preview(world: &mut World, root: Entity) {
    feathrise_scene::set_builtin_placement_collision_enabled_world(world, root, false);
    feathrise_scene::set_builtin_placement_batch_enabled_world(world, root, false);
    retire_visual(world, root);
    if let Ok(mut entity) = world.get_entity_mut(root) {
        entity.remove::<(ScenePlacementInstance, EditorPlacedAsset)>();
    }
}

fn matches_preview(world: &World, root: Entity, map: &SceneId, id: &str) -> bool {
    world.get::<EditorPlacedAsset>(root).is_some()
        && world.get::<feathrise_scene::StreamedVolumeResident>(root).is_none()
        && world.get::<ScenePlacementInstance>(root).is_some_and(|instance|
            instance.scene_id() == map && instance.id() == id && instance.is_active())
}

fn visual_ready(world: &World, root: Entity) -> bool {
    let Some(instance) = world.get::<ScenePlacementInstance>(root) else { return false; };
    let target = instance.asset_target();
    if target.is_builtin() {
        return feathrise_scene::builtin_placement_visual_ready(world, root);
    }
    if matches!(target, feathrise_scene_content::ScenePlacementAssetTarget::Primitive { .. }
        | feathrise_scene_content::ScenePlacementAssetTarget::Mesh { .. }) {
        return world.get::<super::super::edit::DirectMeshPreviewPending>(root).is_none();
    }
    world.get::<WorldAssetRoot>(root).is_some() && world.get::<WorldInstance>(root).is_some_and(|instance|
        world.get_resource::<WorldInstanceSpawner>().is_some_and(|spawner| spawner.instance_is_ready(**instance)))
}

/// 与候选共用同一父级和局部姿态，支持场景根和真实地形源父；不触碰被外部重挂的根。
fn sync_visual(world: &mut World, owner: Entity, map: &SceneId, id: &str) {
    let Some(visual) = world.get::<RetainedVisual>(owner).copied() else { return; };
    if !is_owned(world, owner, visual.0) {
        world.entity_mut(owner).remove::<RetainedVisual>();
        super::release_preview(world, map, id, owner); // 回退失去归属后，让仍可用的正式根重新显示。
        return;
    }
    let transform = world.get::<Transform>(owner).copied();
    let visibility = world.get::<Visibility>(owner).copied();
    let next_parent = parent(world, owner);
    let previous_parent = parent(world, visual.0);
    let mut entity = world.entity_mut(visual.0);
    if let Some(transform) = transform { entity.insert(transform); }
    if let Some(visibility) = visibility { entity.insert(visibility); }
    if next_parent != previous_parent {
        if let Some(next_parent) = next_parent { entity.insert(ChildOf(next_parent)); }
        else { entity.remove::<ChildOf>(); }
    }
    entity.insert(VisualOwner { owner, parent: next_parent });
}

/// 姿态及显隐更新与候选落地处于同一命令批次；父级始终在执行时读取。
pub(crate) fn sync(commands: &mut Commands, owner: Entity, map: &SceneId, id: &str) {
    let (map, id) = (map.clone(), id.to_owned());
    commands.queue(move |world: &mut World| {
        if matches_preview(world, owner, &map, &id) { sync_visual(world, owner, &map, &id); }
    });
}

/// 对新直接网格候选交接旧画面；连续换源只转移同一个回退，不累积预览链。
pub(crate) fn replace(commands: &mut Commands, old: Entity, new: Entity, map: &SceneId, id: &str) {
    let (map, id) = (map.clone(), id.to_owned());
    commands.queue(move |world: &mut World| {
        // 同一命令队列里后续的根尚未生成时，先按顺序传递旧画面，最后一次交接才持有它。
        // 已经生成的其他所有者仍拒绝这次交接，不能让迟到命令取走它的画面。
        let current = world.get_resource::<EditorAuthoringSession>().is_some_and(|session|
            session.draft.as_ref().is_some_and(|draft| draft.scene_id == map)
                && session.placement_previews.get(&id).is_some_and(|&owner| owner == new
                    || matches!(world.entities().get_spawned(owner),
                        Err(bevy::ecs::entity::EntityNotSpawnedError::ValidButNotSpawned(_)))));
        if !current || !matches_preview(world, new, &map, &id) { return; }
        if !matches_preview(world, old, &map, &id) {
            super::release_preview(world, &map, &id, old);
            return; // 旧地址已被其他场景或实例接管，不能移动或销毁。
        }
        let keep_parent = parent(world, new).is_none()
            && world.get::<ScenePlacementInstance>(old).is_some_and(|instance| !instance.is_terrain_patch())
            && world.get::<ScenePlacementInstance>(new).is_some_and(|instance| !instance.is_terrain_patch());
        if keep_parent && let Some(old_parent) = parent(world, old) {
            world.entity_mut(new).insert(ChildOf(old_parent)); // 粘贴组等普通父级控制整组姿态和显隐。
        } // 地形补丁源父已由公共同步入口预检，跨地形切换不能沿用旧父。
        let retained = world.get::<RetainedVisual>(old).copied()
            .filter(|visual| is_owned(world, old, visual.0));
        let old_pending = world.get::<super::super::edit::DirectMeshPreviewPending>(old).is_some();
        let visual = if let Some(retained) = retained {
            let previous_parent = parent(world, retained.0);
            world.entity_mut(retained.0).insert(VisualOwner { owner: new, parent: previous_parent });
            world.entity_mut(old).remove::<RetainedVisual>();
            retire_preview(world, old);
            Some(retained.0)
        } else if old_pending || !visual_ready(world, old) {
            super::release_preview(world, &map, &id, old);
            retire_preview(world, old);
            None // 原候选尚无完整视觉，不能把空 Scene0 或半套图元当成回退。
        } else {
            // 【需求设计】旧视觉仍可显示，但不再参与选择索引、碰撞或作者写入。
            feathrise_scene::set_builtin_placement_collision_enabled_world(world, old, false);
            feathrise_scene::set_builtin_placement_batch_enabled_world(world, old, false);
            world.entity_mut(old).remove::<(ScenePlacementInstance, EditorPlacedAsset)>();
            let previous_parent = parent(world, old);
            world.entity_mut(old).insert(VisualOwner { owner: new, parent: previous_parent });
            Some(old)
        };
        if let Some(visual) = visual {
            world.entity_mut(new).insert(RetainedVisual(visual));
            sync_visual(world, new, &map, &id);
        }
    });
}

/// 旧直接网格候选换成同步来源时，仍以相同分帧机制回收并通知回退所有者。
pub(crate) fn retire_replaced(commands: &mut Commands, old: Entity, map: &SceneId, id: &str) {
    let (map, id) = (map.clone(), id.to_owned());
    commands.queue(move |world: &mut World| {
        if matches_preview(world, old, &map, &id) { retire_preview(world, old); }
    });
}
