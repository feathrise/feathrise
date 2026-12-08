//! 文件和场景共用的候选生命周期；来源身份和发布前证明由各入口提供。

use std::collections::HashMap;

use bevy::{asset::io::embedded::EmbeddedAssetRegistry,
    camera::{primitives::Aabb, visibility::{DynamicSkinnedMeshBounds, NoFrustumCulling, RenderLayers}},
    ecs::change_detection::DetectChanges,
    ecs::lifecycle::DespawnEvent,
    mesh::{morph::MeshMorphWeights, skinning::SkinnedMesh},
    prelude::*, tasks::{Task, futures::check_ready}};

use crate::authoring::AuthoringRetirement;
use super::{CandidateSource, CandidateSurface, NodeSurfaceCandidate, NodeSurfaceGroup, NodeSurfaces,
    candidate_asset::{MeshCandidateAsset, PreparedMeshAsset}, mesh_asset_versions::MeshAssetVersions,
    mesh_equivalence::MeshVersions, primitive_copy::CandidatePrimitive};

pub(crate) enum CandidateProgress { Pending, Ready, Unchanged }

/// 单图元在真实创建前冻结来源、网格和边界；资产观察一直保留到候选退休。
pub(super) struct SinglePrimitiveEvidence {
    pub source: Entity,
    pub child: Option<Entity>,
    pub index: usize,
    pub mesh: Handle<Mesh>,
    pub bounds: Aabb,
    pub versions: MeshVersions,
}

/// 同一节点只保留一个在途候选和一个可见候选；旧画面直到新画面取得发布权才退休。
pub(crate) struct CandidateSlot<I, M> {
    pub(super) loading: Option<CandidateLifecycle<I, M>>,
    pub(super) visible: Option<CandidateLifecycle<I, M>>,
    pub(super) retiring: Option<CandidateLifecycle<I, M>>,
}

impl<I, M> Default for CandidateSlot<I, M> {
    fn default() -> Self { Self { loading: None, visible: None, retiring: None } }
}

impl<I: Send + Sync + 'static, M: Send + Sync + 'static> CandidateSlot<I, M> {
    pub(crate) fn loading(&self) -> Option<&CandidateLifecycle<I, M>> { self.loading.as_ref() }
    pub(crate) fn loading_mut(&mut self) -> Option<&mut CandidateLifecycle<I, M>> { self.loading.as_mut() }
    pub(crate) fn visible(&self) -> Option<&CandidateLifecycle<I, M>> { self.visible.as_ref() }
    pub(crate) fn retiring(&self) -> bool { self.retiring.is_some() }
    pub(crate) fn take_visible(&mut self) -> Option<CandidateLifecycle<I, M>> { self.visible.take() }

    pub(crate) fn start_with(&mut self, make: impl FnOnce() -> CandidateLifecycle<I, M>) -> bool {
        if self.loading.is_some() || self.retiring.is_some() { return false; }
        self.loading = Some(make());
        true
    }

    pub(crate) fn retire_loading(&mut self) -> bool {
        if self.retiring.is_some() { return false; }
        self.retiring = self.loading.take();
        true
    }

    pub(crate) fn retire_visible(&mut self) -> bool {
        if self.retiring.is_some() { return false; }
        self.retiring = self.visible.take();
        true
    }

    pub(crate) fn retire_owned(&mut self, candidate: CandidateLifecycle<I, M>)
        -> Result<(), CandidateLifecycle<I, M>> {
        if self.retiring.is_some() { return Err(candidate); }
        self.retiring = Some(candidate);
        Ok(())
    }

    pub(crate) fn retire_step(&mut self, world: &mut World, budget: usize) -> Result<bool, String> {
        let Some(candidate) = self.retiring.as_mut() else { return Ok(true); };
        let result = candidate.retire_step(world, budget);
        if matches!(result, Ok(false)) { return Ok(false); }
        let candidate = self.retiring.take().expect("已核对退休候选");
        world.resource_mut::<AuthoringRetirement>().push(candidate);
        result
    }

    /// 同一帧切换旧画面并保留其资产；调用方须先在独占 World 下完成来源证明。
    pub(crate) fn publish(&mut self, world: &mut World, fallback: Entity) -> Result<(), String> {
        if self.retiring.is_some() { return Err("上一候选仍在回收".into()); }
        let node = self.loading.as_ref().and_then(|candidate| candidate.body.as_ref())
            .map(|body| body.surface.node).ok_or("候选表面尚未准备")?;
        // 发布前必须证明旧组仍属于同一节点；否则不能隐藏外部接管的画面。
        let previous = if let Some(visible) = &self.visible {
            let body = visible.body.as_ref().ok_or("已显示候选已失效")?;
            if body.surface.node != node || !owns_group(world, body.surface.group, node) {
                return Err("已显示候选已被接管".into());
            }
            body.surface.group
        } else { fallback };
        if !owns_surface(world, previous, node)
            || world.get::<Transform>(previous) != Some(&Transform::IDENTITY)
            || world.get::<Visibility>(previous) != Some(&Visibility::Inherited)
        { return Err("原画面已变化或被接管".into()); }
        self.loading.as_mut().ok_or("候选表面尚未准备")?.reveal(world, previous)?;
        self.retiring = self.visible.take();
        self.visible = self.loading.take();
        Ok(())
    }

    /// 取消时恢复原表面；调用方先证明该表面仍归属于原实例。
    pub(crate) fn restore(&mut self, world: &mut World, fallback: Entity) -> Result<(), String> {
        let Some(visible) = self.visible.as_ref() else { return Ok(()); };
        let body = visible.body.as_ref().ok_or("已显示候选已失效")?;
        if !owns_group(world, body.surface.group, body.surface.node)
            || !owns_surface(world, fallback, body.surface.node)
            || world.get::<Transform>(body.surface.group) != Some(&Transform::IDENTITY)
            || world.get::<Transform>(fallback) != Some(&Transform::IDENTITY)
            || world.get::<Visibility>(body.surface.group) != Some(&Visibility::Inherited)
            || world.get::<Visibility>(fallback) != Some(&Visibility::Hidden)
        { return Err("已显示候选或原表面已被接管".into()); }
        *world.get_mut::<Visibility>(body.surface.group).unwrap() = Visibility::Hidden;
        *world.get_mut::<Visibility>(fallback).unwrap() = Visibility::Inherited;
        Ok(())
    }
}

struct CandidateBody<M> {
    surface: CandidateSurface,
    asset: MeshCandidateAsset,
    metadata: M,
}

/// 【功能设计】一次候选从后台编码、加载、显示到回收始终由同一对象持有。
/// 调用方必须在 reveal 前核对自己的来源、实例、姿态及资产版本。
pub(crate) struct CandidateLifecycle<I, M> {
    identity: I,
    task: Option<Task<Result<Option<(PreparedMeshAsset, M)>, String>>>,
    body: Option<CandidateBody<M>>,
    unchanged: bool,
    retiring_parent_cursor: Option<usize>,
}

impl<I: Send + Sync + 'static, M: Send + Sync + 'static> CandidateLifecycle<I, M> {
    pub(crate) fn new(identity: I, task: Task<Result<Option<(PreparedMeshAsset, M)>, String>>) -> Self {
        Self { identity, task: Some(task), body: None, unchanged: false, retiring_parent_cursor: None }
    }

    /// 历史交接已准备并显示的组继续进入同一退休流程。
    pub(crate) fn from_visible(identity: I, asset: MeshCandidateAsset, group: Entity, node: Entity, metadata: M) -> Self {
        Self { identity, task: None, body: Some(CandidateBody {
            surface: CandidateSurface::from_visible(group, node), asset, metadata,
        }), unchanged: false, retiring_parent_cursor: None }
    }

    pub(crate) fn identity(&self) -> &I { &self.identity }
    pub(crate) fn group(&self) -> Option<Entity> { self.body.as_ref().map(|body| body.surface.group) }
    pub(crate) fn asset(&self) -> Option<&MeshCandidateAsset> { self.body.as_ref().map(|body| &body.asset) }
    pub(crate) fn metadata(&self) -> Option<&M> { self.body.as_ref().map(|body| &body.metadata) }
    pub(crate) fn ready(&self) -> bool { self.body.as_ref().is_some_and(|body| body.surface.ready()) }

    /// 静态单图元核对候选与已验证来源；实例和作者快照仍由调用方在同一独占操作中证明。
    pub(crate) fn single_primitive(&self, world: &World, base: &NodeSurfaces) -> Option<(Entity, Aabb)> {
        let body = self.body.as_ref()?;
        let surface = &body.surface;
        let evidence = surface.single.as_ref()?;
        let child = evidence.child?;
        let meshes = world.get_resource_ref::<Assets<Mesh>>()?;
        let versions = world.get_resource::<MeshAssetVersions>()?;
        if !surface.ready() || surface.node != base.node || !owns_group(world, surface.group, surface.node)
            || !base.owns_group(world) || world.get::<Transform>(base.group) != Some(&Transform::IDENTITY)
            || world.get::<Visibility>(base.group).is_none()
            || world.get::<Transform>(surface.group) != Some(&Transform::IDENTITY)
            || world.get::<Visibility>(surface.group) != Some(&Visibility::Hidden)
            || surface.bounds.as_slice() != [evidence.bounds] || evidence.index != 0
            || base.originals.len() != 1 || base.originals.get(&evidence.index) != Some(&evidence.source)
            || meshes.get(&evidence.mesh).is_none() || !versions.caught_up(meshes.last_changed())
            || versions.pair(evidence.mesh.id(), evidence.mesh.id()) != Some(evidence.versions)
        {
            return None;
        }
        let originals = world.get::<Children>(base.group)?;
        let candidates = world.get::<Children>(surface.group)?;
        if originals.len() != 1 || originals[0] != evidence.source
            || candidates.len() != 1 || candidates[0] != child { return None; }
        if world.get::<CandidatePrimitive>(child).is_none_or(|marker| marker.group != surface.group)
            || world.get::<CandidateSource>(child).is_none_or(|marker| marker.group != surface.group || marker.original != evidence.source)
            || world.get::<ChildOf>(child).map(ChildOf::parent) != Some(surface.group)
            || world.get::<Children>(child).is_some_and(|children| !children.is_empty())
            || world.get::<ChildOf>(evidence.source).map(ChildOf::parent) != Some(base.group)
        { return None; }
        let source = world.get_entity(evidence.source).ok()?;
        let candidate = world.get_entity(child).ok()?;
        let source_material = source.get::<MeshMaterial3d<StandardMaterial>>()?;
        let candidate_material = candidate.get::<MeshMaterial3d<StandardMaterial>>()?;
        if candidate.get::<Mesh3d>().is_none_or(|mesh| mesh.0 != evidence.mesh)
            || candidate.get::<Aabb>() != Some(&evidence.bounds)
            || candidate_material.0 != source_material.0
            || source.get::<Transform>().is_none() || candidate.get::<Transform>() != source.get::<Transform>()
            || source.get::<Visibility>().is_none() || candidate.get::<Visibility>() != source.get::<Visibility>()
            || candidate.get::<RenderLayers>() != source.get::<RenderLayers>()
            || source.contains::<SkinnedMesh>() || candidate.contains::<SkinnedMesh>()
            || source.contains::<MeshMorphWeights>() || candidate.contains::<MeshMorphWeights>()
            || candidate.contains::<NoFrustumCulling>() != source.contains::<NoFrustumCulling>()
            || candidate.contains::<DynamicSkinnedMeshBounds>() != source.contains::<DynamicSkinnedMeshBounds>()
            || candidate.contains::<bevy::light::NotShadowCaster>() != source.contains::<bevy::light::NotShadowCaster>()
            || candidate.contains::<bevy::light::NotShadowReceiver>() != source.contains::<bevy::light::NotShadowReceiver>()
        { return None; }
        Some((child, evidence.bounds))
    }

    /// 后台结果注册后逐帧复制图元；没有变化不生成或显示临时组。
    pub(crate) fn advance(&mut self, world: &mut World, base: &NodeSurfaces,
        node: usize, entity: Entity, budget: usize) -> Result<CandidateProgress, String> {
        if let Some(task) = self.task.as_mut() {
            let Some(result) = check_ready(task) else { return Ok(CandidateProgress::Pending); };
            self.task = None;
            let Some((prepared, metadata)) = result? else {
                self.unchanged = true;
                return Ok(CandidateProgress::Unchanged);
            };
            let asset = MeshCandidateAsset::register(world.resource::<EmbeddedAssetRegistry>(),
                world.resource::<AssetServer>(), prepared.bytes);
            let surface = CandidateSurface::new(world, entity, prepared.bounds);
            self.body = Some(CandidateBody { surface, asset, metadata });
        }
        if self.unchanged { return Ok(CandidateProgress::Unchanged); }
        let Some(body) = self.body.as_mut() else { return Err("候选生命周期已失效".into()); };
        body.surface.prepare(world, base, &body.asset, node, entity, budget)?;
        Ok(if body.surface.ready() { CandidateProgress::Ready } else { CandidateProgress::Pending })
    }

    /// 两组必须仍归属原节点；原入口在同一独占 World 操作中先核对完整身份。
    pub(crate) fn reveal(&mut self, world: &mut World, previous: Entity) -> Result<(), String> {
        let body = self.body.as_ref().ok_or("候选表面尚未就绪")?;
        let group = body.surface.group;
        if !body.surface.ready() || group == previous || !owns_group(world, group, body.surface.node)
            || world.get::<Transform>(group) != Some(&Transform::IDENTITY)
            || world.get::<Visibility>(group) != Some(&Visibility::Hidden)
            || world.get::<Visibility>(previous).is_none()
        { return Err("候选表面或原画面已变化".into()); }
        *world.get_mut::<Visibility>(previous).unwrap() = Visibility::Hidden;
        *world.get_mut::<Visibility>(group).unwrap() = Visibility::Inherited;
        Ok(())
    }

    /// 任务完成前不能丢弃其大字节；图元组只回收本次创建且仍归属本组的实体。
    pub(crate) fn retire_step(&mut self, world: &mut World, budget: usize) -> Result<bool, String> {
        if let Some(task) = self.task.as_mut() {
            let Some(result) = check_ready(task) else { return Ok(false); };
            self.task = None;
            world.resource_mut::<AuthoringRetirement>().push(result);
        }
        let Some(body) = self.body.as_ref() else { return Ok(true); };
        let result = reclaim_group(world, body.surface.group, body.surface.node,
            &mut self.retiring_parent_cursor, budget);
        if matches!(result, Ok(false)) { return Ok(false); }
        let body = self.body.take().expect("已核对候选表面");
        if let Some(single) = &body.surface.single {
            world.resource_mut::<MeshAssetVersions>().unwatch(single.mesh.id());
        }
        if result.is_err() && world.get_entity(body.surface.group).is_ok() {
            // 外部接管后不再改动该组；资产随组持有，不占用编辑器唯一退休槽。
            retain_for_group(world, body.surface.group, body.asset);
            world.resource_mut::<AuthoringRetirement>().push((body.surface, body.metadata));
        } else {
            let asset = body.asset.retire(world.resource::<EmbeddedAssetRegistry>());
            world.resource_mut::<AuthoringRetirement>().push((body.surface, body.metadata, asset));
        }
        result
    }
}

/// 外部接管的组仍持有候选资产；仅在冲突时登记，组销毁后再释放注册和强句柄。
#[derive(Resource, Default)]
struct RetainedGroupAssets(HashMap<Entity, Vec<MeshCandidateAsset>>);

fn retain_for_group(world: &mut World, group: Entity, asset: MeshCandidateAsset) {
    let first = {
        let mut retained = world.get_resource_or_init::<RetainedGroupAssets>();
        let assets = retained.0.entry(group).or_default();
        let first = assets.is_empty();
        assets.push(asset);
        first
    };
    if first {
        world.entity_mut(group).observe(release_group_assets);
    }
}

fn release_group_assets(event: On<DespawnEvent>, registry: Res<EmbeddedAssetRegistry>,
    mut retained: ResMut<RetainedGroupAssets>, mut retirement: ResMut<AuthoringRetirement>) {
    if let Some(assets) = retained.0.remove(&event.entity) {
        for asset in assets { retirement.push(asset.retire(&registry)); }
    }
}

fn owns_group(world: &World, group: Entity, node: Entity) -> bool {
    world.get::<NodeSurfaceCandidate>(group).is_some_and(|marker| marker.node == node)
        && world.get::<ChildOf>(group).map(ChildOf::parent) == Some(node)
}

/// 旧画面可能是原图元组，也可能是同一节点已经发布的候选组。
fn owns_surface(world: &World, group: Entity, node: Entity) -> bool {
    (world.get::<NodeSurfaceGroup>(group).is_some_and(|marker| marker.node == node)
        || world.get::<NodeSurfaceCandidate>(group).is_some_and(|marker| marker.node == node))
        && world.get::<ChildOf>(group).map(ChildOf::parent) == Some(node)
}

/// 历史交接产生的候选组也复用此有界回收，不得删除外部插入的子实体。
pub(super) fn reclaim_group(world: &mut World, group: Entity, node: Entity,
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
    use bevy::{asset::{AssetApp, AssetEvent, AssetPlugin}, gltf::Gltf};

    fn single_fixture() -> (App, NodeSurfaces, CandidateLifecycle<(), ()>, Entity, Entity) {
        let mut app = App::new();
        app.init_resource::<Assets<Mesh>>().init_resource::<MeshAssetVersions>()
            .add_message::<AssetEvent<Mesh>>()
            .add_systems(Update, (super::super::mesh_asset_versions::before_flush,
                super::super::mesh_asset_versions::collect).chain());
        let mesh = app.world_mut().resource_mut::<Assets<Mesh>>().add(Mesh::from(Cuboid::default()));
        app.update();
        let world = app.world_mut();
        world.resource_mut::<MeshAssetVersions>().watch(mesh.id());
        let versions = world.resource::<MeshAssetVersions>().pair(mesh.id(), mesh.id()).unwrap();
        let node = world.spawn_empty().id();
        let source = world.spawn((Mesh3d::default(), MeshMaterial3d::<StandardMaterial>::default(),
            Transform::IDENTITY, Visibility::Inherited, ChildOf(node))).id();
        let mut base = NodeSurfaces::begin_direct(world, node, source, 0).unwrap();
        assert!(base.wrap_step(world).unwrap());
        let bounds = Aabb::from_min_max(Vec3::ZERO, Vec3::ONE);
        let mut surface = CandidateSurface::new(world, node, vec![bounds]);
        let child = world.spawn((Mesh3d(mesh.clone()), MeshMaterial3d::<StandardMaterial>::default(),
            Transform::IDENTITY, Visibility::Inherited, bounds,
            CandidatePrimitive { group: surface.group }, CandidateSource { group: surface.group, original: source },
            ChildOf(surface.group))).id();
        surface.prepared = true;
        surface.single = Some(SinglePrimitiveEvidence {
            source, child: Some(child), index: 0, mesh, bounds, versions,
        });
        let candidate = CandidateLifecycle { identity: (), task: None,
            body: Some(CandidateBody { surface, asset: MeshCandidateAsset::test_asset(), metadata: () }),
            unchanged: false, retiring_parent_cursor: None };
        (app, base, candidate, source, child)
    }

    #[test]
    fn single_candidate_rejects_changed_components_ownership_or_bounds() {
        for change in 0..21 {
            let (mut app, base, candidate, source, child) = single_fixture();
            let world = app.world_mut();
            let group = candidate.group().unwrap();
            let other = world.spawn_empty().id();
            assert!(candidate.single_primitive(world, &base).is_some());
            match change {
                0 => { world.entity_mut(child).insert(Mesh3d::default()); }
                1 => {
                    let handle = Assets::<StandardMaterial>::default().reserve_handle();
                    world.entity_mut(child).insert(MeshMaterial3d(handle));
                }
                2 => { world.entity_mut(child).insert(Transform::from_xyz(1.0, 0.0, 0.0)); }
                3 => { world.entity_mut(child).insert(Visibility::Hidden); }
                4 => { world.entity_mut(child).insert(Aabb::from_min_max(-Vec3::ONE, Vec3::ONE)); }
                5 => { world.entity_mut(child).insert(ChildOf(other)); }
                6 => { world.entity_mut(group).insert(ChildOf(other)); }
                7 => { world.entity_mut(group).insert(Visibility::Inherited); }
                8 => { world.entity_mut(group).insert(Transform::from_xyz(1.0, 0.0, 0.0)); }
                9 => { world.spawn(ChildOf(group)); }
                10 => { world.spawn(ChildOf(child)); }
                11 => { world.entity_mut(child).insert(SkinnedMesh::default()); }
                12 => { world.entity_mut(child).insert(RenderLayers::layer(2)); }
                13 => { world.entity_mut(group).insert(NodeSurfaceCandidate { node: other }); }
                14 => { world.entity_mut(source).insert(ChildOf(other)); }
                15 => { world.spawn(ChildOf(base.group)); }
                16 => { world.entity_mut(child).insert(CandidatePrimitive { group: other }); }
                17 => { world.entity_mut(child).insert(bevy::light::NotShadowCaster); }
                18 => { world.entity_mut(child).insert(CandidateSource { group: other, original: source }); }
                19 => { world.entity_mut(child).insert(CandidateSource { group, original: other }); }
                _ => { world.entity_mut(child).remove::<CandidateSource>(); }
            }
            assert!(candidate.single_primitive(world, &base).is_none(), "变化 {change} 必须撤销候选证明");
            assert!(world.get_entity(child).is_ok());
        }
    }

    #[test]
    fn single_candidate_rejects_in_place_mesh_asset_write_after_capture() {
        let (mut app, base, candidate, _, child) = single_fixture();
        let world = app.world_mut();
        let mesh = world.get::<Mesh3d>(child).unwrap().0.clone();
        assert!(candidate.single_primitive(world, &base).is_some());
        world.increment_change_tick();
        world.resource_mut::<Assets<Mesh>>().get_mut(&mesh).unwrap()
            .insert_attribute(Mesh::ATTRIBUTE_POSITION, vec![[2.0, 3.0, 4.0]]);
        assert!(candidate.single_primitive(world, &base).is_none());
    }

    #[test]
    fn candidate_slot_keeps_old_picture_until_new_candidate_is_published() {
        let mut world = World::new();
        let node = world.spawn_empty().id();
        let original = world.spawn(Visibility::Hidden).id();
        let old = world.spawn((NodeSurfaceCandidate { node }, Transform::IDENTITY,
            Visibility::Inherited, ChildOf(node))).id();
        let next = world.spawn((NodeSurfaceCandidate { node }, Transform::IDENTITY,
            Visibility::Hidden, ChildOf(node))).id();
        let mut slot = CandidateSlot { loading: Some(CandidateLifecycle::from_visible(2_u64,
            MeshCandidateAsset::test_asset(), next, node, "next")),
            visible: Some(CandidateLifecycle::from_visible(1_u64,
                MeshCandidateAsset::test_asset(), old, node, "old")), retiring: None };
        assert_eq!(world.get::<Visibility>(old), Some(&Visibility::Inherited));
        assert_eq!(world.get::<Visibility>(next), Some(&Visibility::Hidden));
        slot.publish(&mut world, original).unwrap();
        assert_eq!(world.get::<Visibility>(old), Some(&Visibility::Hidden));
        assert_eq!(world.get::<Visibility>(next), Some(&Visibility::Inherited));
        assert_eq!(slot.visible().unwrap().identity(), &2);
        assert_eq!(slot.visible().unwrap().metadata(), Some(&"next"));
        assert!(slot.retiring());
    }

    #[test]
    fn failed_candidate_publication_does_not_hide_the_old_picture() {
        let mut world = World::new();
        let node = world.spawn_empty().id();
        let foreign_parent = world.spawn_empty().id();
        let original = world.spawn((NodeSurfaceGroup { node }, Transform::IDENTITY,
            Visibility::Inherited, ChildOf(node))).id();
        let next = world.spawn((NodeSurfaceCandidate { node }, Transform::IDENTITY,
            Visibility::Hidden, ChildOf(foreign_parent))).id();
        let mut slot = CandidateSlot::<u64, ()> { loading: Some(CandidateLifecycle::from_visible(1,
            MeshCandidateAsset::test_asset(), next, node, ())), ..default() };
        assert!(slot.publish(&mut world, original).is_err());
        assert_eq!(world.get::<Visibility>(original), Some(&Visibility::Inherited));
        assert!(slot.loading().is_some());
        assert!(slot.visible().is_none());
    }

    #[test]
    fn publishing_refuses_a_reparented_or_changed_visible_group() {
        for change in 0..4 {
            let mut world = World::new();
            let node = world.spawn_empty().id();
            let other = world.spawn_empty().id();
            let old = world.spawn((NodeSurfaceCandidate { node }, Transform::IDENTITY,
                Visibility::Inherited, ChildOf(node))).id();
            let next = world.spawn((NodeSurfaceCandidate { node }, Transform::IDENTITY,
                Visibility::Hidden, ChildOf(node))).id();
            let mut slot = CandidateSlot { loading: Some(CandidateLifecycle::from_visible(2_u64,
                MeshCandidateAsset::test_asset(), next, node, ())),
                visible: Some(CandidateLifecycle::from_visible(1_u64,
                    MeshCandidateAsset::test_asset(), old, node, ())), retiring: None };
            match change {
                0 => { world.entity_mut(old).insert(ChildOf(other)); }
                1 => { world.entity_mut(old).insert(NodeSurfaceCandidate { node: other }); }
                2 => { world.entity_mut(old).insert(Transform::from_xyz(1.0, 0.0, 0.0)); }
                _ => { world.entity_mut(old).insert(Visibility::Hidden); }
            }
            let before = *world.get::<Visibility>(old).unwrap();
            assert!(slot.publish(&mut world, other).is_err());
            assert_eq!(world.get::<Visibility>(old), Some(&before));
            assert_eq!(world.get::<Visibility>(next), Some(&Visibility::Hidden));
            assert_eq!(slot.visible().unwrap().identity(), &1);
            assert_eq!(slot.loading().unwrap().identity(), &2);
            assert!(!slot.retiring());
        }
    }

    #[test]
    fn publishing_refuses_a_fallback_owned_by_another_node() {
        let mut world = World::new();
        let node = world.spawn_empty().id();
        let other = world.spawn_empty().id();
        let original = world.spawn((NodeSurfaceGroup { node: other }, Transform::IDENTITY,
            Visibility::Inherited, ChildOf(other))).id();
        let next = world.spawn((NodeSurfaceCandidate { node }, Transform::IDENTITY,
            Visibility::Hidden, ChildOf(node))).id();
        let mut slot = CandidateSlot::<u64, ()> { loading: Some(CandidateLifecycle::from_visible(1,
            MeshCandidateAsset::test_asset(), next, node, ())), ..default() };
        assert!(slot.publish(&mut world, original).is_err());
        assert_eq!(world.get::<Visibility>(original), Some(&Visibility::Inherited));
        assert_eq!(world.get::<Visibility>(next), Some(&Visibility::Hidden));
    }

    #[test]
    fn failed_retirement_transfers_the_asset_until_the_group_is_despawned() {
        let mut app = App::new();
        app.add_plugins((MinimalPlugins, AssetPlugin::default()))
            .init_asset::<Gltf>()
            .init_resource::<AuthoringRetirement>();
        let world = app.world_mut();
        let node = world.spawn_empty().id();
        let group = world.spawn((NodeSurfaceCandidate { node }, Transform::IDENTITY,
            Visibility::Hidden, ChildOf(node))).id();
        let owned = world.spawn((CandidatePrimitive { group }, ChildOf(group))).id();
        let foreign = world.spawn(ChildOf(group)).id();
        let bytes = b"candidate asset kept during conflict".to_vec();
        let asset = MeshCandidateAsset::register(world.resource::<EmbeddedAssetRegistry>(),
            world.resource::<AssetServer>(), bytes.clone());
        let path = asset.gltf.path().expect("已登记候选路径").path().to_path_buf();
        let mut slot = CandidateSlot::<u64, ()> { retiring: Some(CandidateLifecycle::from_visible(
            1, asset, group, node, ())), ..default() };

        assert!(slot.retire_step(world, 16).is_err());
        assert!(!slot.retiring()); // 冲突只报告一次，不阻塞下次编辑。
        assert!(world.get_entity(owned).is_ok());
        assert!(world.get_entity(foreign).is_ok());
        assert_eq!(world.resource::<RetainedGroupAssets>().0.get(&group).unwrap().len(), 1);
        // 检查真实注册来源仍存在，随后归还它以验证安全回收路径。
        let registry = world.resource::<EmbeddedAssetRegistry>();
        let retained = registry.remove_asset(&path).expect("冲突期间不能撤掉来源");
        assert_eq!(retained.value(), bytes);
        registry.insert_asset(path.clone(), &path, retained.value().to_vec());
        assert!(slot.retire_step(world, 16).unwrap());

        // 外部实体先自行离开；原组销毁事件才释放托管的来源和句柄。
        world.entity_mut(foreign).insert(ChildOf(node));
        world.despawn(group);
        assert!(world.get_entity(group).is_err());
        assert!(world.get_entity(foreign).is_ok());
        assert!(world.resource::<RetainedGroupAssets>().0.is_empty());
        assert!(world.resource::<EmbeddedAssetRegistry>().remove_asset(&path).is_none());
    }

    #[test]
    fn reparented_group_retains_the_candidate_asset_and_releases_its_slot() {
        let mut app = App::new();
        app.add_plugins((MinimalPlugins, AssetPlugin::default()))
            .init_asset::<Gltf>()
            .init_resource::<AuthoringRetirement>();
        let world = app.world_mut();
        let node = world.spawn_empty().id();
        let new_owner = world.spawn_empty().id();
        let group = world.spawn((NodeSurfaceCandidate { node }, Transform::IDENTITY,
            Visibility::Inherited, ChildOf(new_owner))).id();
        let asset = MeshCandidateAsset::register(world.resource::<EmbeddedAssetRegistry>(),
            world.resource::<AssetServer>(), b"reparented".to_vec());
        let path = asset.gltf.path().unwrap().path().to_path_buf();
        let mut slot = CandidateSlot::<u64, ()> { retiring: Some(CandidateLifecycle::from_visible(
            1, asset, group, node, ())), ..default() };

        assert!(slot.retire_step(world, 16).is_err());
        assert!(!slot.retiring());
        assert_eq!(world.get::<Visibility>(group), Some(&Visibility::Inherited));
        assert_eq!(world.get::<ChildOf>(group).unwrap().parent(), new_owner);
        let registry = world.resource::<EmbeddedAssetRegistry>();
        let retained = registry.remove_asset(&path).expect("外部持有时不能撤销来源");
        registry.insert_asset(path.clone(), &path, retained.value().to_vec());
        world.despawn(group);
        assert!(world.get_entity(new_owner).is_ok());
        assert!(world.resource::<RetainedGroupAssets>().0.is_empty());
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
