//! 场景建模还原时借用已加载的原始局部姿态，同一 WorldAsset 换代后旧读数立即失效。

use bevy::{
    animation::AnimatedBy,
    asset::{AssetEvent, AssetId},
    ecs::change_detection::{DetectChanges, Tick},
    mesh::morph::MorphWeights,
    prelude::*,
    world_serialization::{
        InstanceId, WorldAsset, WorldAssetRoot, WorldInstance, WorldInstanceSpawner,
    },
};
use feathrise_scene_content::gltf_source::{EmbeddedNodeIndex, EmbeddedSceneRestPose};
use feathrise_scene_core::mesh_asset_versions::{MeshVersions, WorldAssetVersions};

/// 源节点号只在已收口的 WorldAsset 内容和原实例内有效。
pub(super) struct ModelRestSource {
    root: Entity,
    asset: AssetId<WorldAsset>,
    instance: InstanceId,
    version: MeshVersions,
}

impl ModelRestSource {
    /// 监听和版本认领必须同时完成。调用方在退场时归还本任务的一份监听。
    pub(super) fn capture(world: &mut World, root: Entity) -> Result<Option<Self>, &'static str> {
        let asset = world
            .get::<WorldAssetRoot>(root)
            .ok_or("场景模型缺少来源资产")?
            .0
            .id();
        let Some(instance) = world.get::<WorldInstance>(root).map(|value| **value) else {
            return Ok(None);
        };
        let spawner = world
            .get_resource::<WorldInstanceSpawner>()
            .ok_or("缺少场景模型实例")?;
        if !spawner.instance_is_ready(instance) {
            return Ok(None);
        }
        let Some((_, assets, assets_tick)) = settled_assets(world)? else {
            return Ok(None);
        };
        let source = assets.get(asset).ok_or("场景原始姿态来源已移除")?;
        if EmbeddedSceneRestPose::from_asset(source).is_none() {
            return Err("场景模型缺少已加载的原始姿态索引");
        }
        let version = world
            .resource_mut::<WorldAssetVersions>()
            .watch_caught_up(asset, assets_tick)
            .expect("同次独占访问中已经核对资产事件");
        Ok(Some(Self {
            root,
            asset,
            instance,
            version,
        }))
    }

    /// 每批借用一次源索引。外部换代前未收口时暂停，确定换代后撤销整个计划。
    pub(super) fn frame<'a>(
        &self,
        world: &'a World,
    ) -> Result<Option<ModelRestFrame<'a>>, &'static str> {
        if world
            .get::<WorldAssetRoot>(self.root)
            .is_none_or(|root| root.0.id() != self.asset)
            || world
                .get::<WorldInstance>(self.root)
                .is_none_or(|instance| **instance != self.instance)
            || !world
                .get_resource::<WorldInstanceSpawner>()
                .is_some_and(|spawner| spawner.instance_is_ready(self.instance))
        {
            return Err("场景姿态来源实例已替换");
        }
        let Some((versions, assets, _)) = settled_assets(world)? else {
            return Ok(None);
        };
        if versions.pair(self.asset, self.asset) != Some(self.version) {
            return Err("场景原始姿态来源已变化");
        }
        let source = assets
            .get(self.asset)
            .and_then(EmbeddedSceneRestPose::from_asset)
            .ok_or("场景原始姿态索引已失效")?;
        Ok(Some(ModelRestFrame { source, world }))
    }

    pub(super) fn release(self, world: &mut World) {
        world
            .resource_mut::<WorldAssetVersions>()
            .unwatch(self.asset);
    }
}

fn settled_assets(
    world: &World,
) -> Result<Option<(&WorldAssetVersions, &Assets<WorldAsset>, Tick)>, &'static str> {
    let assets = world
        .get_resource_ref::<Assets<WorldAsset>>()
        .ok_or("缺少原始姿态来源资产")?;
    let events = world
        .get_resource::<Messages<AssetEvent<WorldAsset>>>()
        .ok_or("缺少姿态来源事件")?;
    let versions = world
        .get_resource::<WorldAssetVersions>()
        .ok_or("缺少姿态来源版本")?;
    let tick = assets.last_changed();
    Ok(versions
        .caught_up_notified(tick, events)
        .then(|| (versions, assets.into_inner(), tick)))
}

pub(super) struct ModelRestFrame<'a> {
    source: EmbeddedSceneRestPose<'a>,
    world: &'a World,
}

impl ModelRestFrame<'_> {
    /// 只比较调用方已验证属于原实例的源节点与当前播放器的绑定。
    /// 外部挂接的附件和摆放根可能有自己的局部姿态；其跟随关系由正常变换传播保留。
    pub(super) fn node(
        &self,
        entity: Entity,
        player: Entity,
    ) -> Result<Option<ModelRestWrite>, &'static str> {
        if self
            .world
            .get::<AnimatedBy>(entity)
            .is_none_or(|owner| owner.0 != player)
        {
            return Ok(None);
        }
        let index = self
            .world
            .get::<EmbeddedNodeIndex>(entity)
            .ok_or("动画节点缺少来源身份")?
            .0;
        let source = self
            .source
            .node(index)
            .ok_or("找不到此场景的原始姿态节点")?;
        let current = self
            .world
            .get::<Transform>(entity)
            .ok_or("活动节点缺少局部变换")?;
        let transform = (*current != *source.transform).then_some((*current, *source.transform));
        let live_morph = self.world.get_entity(entity).ok().and_then(|node| node.get_ref::<MorphWeights>());
        let morph = match (live_morph.as_deref().map(MorphWeights::weights), source.morph_weights) {
            (Some(live), Some(rest)) if live.len() == rest.len() => {
                (live != rest).then(|| (live.to_vec(), rest.to_vec()))
            }
            (None, None) => None,
            _ => return Err("活动节点的形态目标已换版"),
        };
        Ok(
            (transform.is_some() || morph.is_some()).then_some(ModelRestWrite {
                entity,
                player,
                index,
                transform,
                morph,
                morph_binding: live_morph.map(|weights| (weights.added(), weights.first_mesh().map(Handle::id))),
            }),
        )
    }
}

/// 差异只可交给已取得整组显示事务的恢复阶段；扫描本身不改动可见实例。
pub(super) struct ModelRestWrite {
    pub entity: Entity,
    pub player: Entity,
    pub index: usize,
    pub transform: Option<(Transform, Transform)>,
    pub morph: Option<(Vec<f32>, Vec<f32>)>,
    pub(super) morph_binding: Option<(Tick, Option<AssetId<Mesh>>)>,
}

#[cfg(test)]
#[path = "model_rest_source_tests.rs"]
mod tests;
