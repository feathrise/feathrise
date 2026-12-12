//! 一个节点实例的公共几何换代；来源、历史和显示票据由调用方负责。

use super::{GeometrySwap, NodeSurfaceCandidate, NodeSurfaceGroup, NodeSurfaces, PrimitiveCopy, VisibilityPair,
    candidate_parent_for_source, paired_group_owned, paired_visibility_matches, set_paired_visibility,
    candidate_asset::MeshCandidateAsset, mesh_asset_versions::{MeshAssetVersions, MeshGroupVersion, MeshWatchGroup},
    mesh_equivalence::{MeshEquivalence, MeshVersions}};
use bevy::{asset::AssetId, camera::primitives::Aabb, ecs::change_detection::{DetectChanges, Tick},
    mesh::morph::{MAX_MORPH_WEIGHTS, MorphWeights}, prelude::*, render::renderer::RenderDevice};
use std::collections::LinkedList;

pub(super) const COMPARISON_BYTES_PER_FRAME: usize = 256 * 1024;

#[cfg(test)]
#[derive(Resource)]
pub(super) struct TestVertexAttributeLimit(pub usize);

struct SourceComparison {
    source: Entity,
    source_mesh: Handle<Mesh>,
    source_tick: Tick,
    baseline: Handle<Mesh>,
    full: Handle<Mesh>,
    display: Handle<Mesh>,
    versions: MeshVersions,
    proof: MeshEquivalence,
}

/// 【功能设计】候选逐图元准备，原组隐藏时分帧换代；失败只回滚仍由本次操作拥有的实体。
pub(crate) struct InstanceTransition {
    node: usize,
    entity: Entity,
    cursor: usize,
    group: Option<Entity>,
    forced_group: Option<Entity>,
    original_pair: Option<Entity>,
    primitive: Option<PrimitiveCopy>,
    comparison: Option<SourceComparison>,
    first: Option<(Handle<Mesh>, Handle<Mesh>)>,
    swap: Option<GeometrySwap>,
    static_proof: super::SurfaceProof,
    asset_group: Option<MeshWatchGroup>,
    asset_version: Option<MeshGroupVersion>,
    sources: Option<(MeshWatchGroup, MeshGroupVersion)>,
    asset_conflicted: bool,
    watched: LinkedList<(MeshWatchGroup, AssetId<Mesh>)>,
    minimum: Vec3,
    maximum: Vec3,
    display_visibility: Visibility,
    ready: bool,
    revealed: bool,
    patched: bool,
    rolled_back: bool,
}

impl InstanceTransition {
    pub(crate) fn new(node: usize, entity: Entity) -> Self {
        Self { node, entity, cursor: 0, group: None, forced_group: None, original_pair: None,
            primitive: None, comparison: None, first: None, swap: None, static_proof: default(), asset_group: None, asset_version: None,
            sources: None, asset_conflicted: false,
            watched: LinkedList::new(),
            minimum: Vec3::splat(f32::INFINITY), maximum: Vec3::splat(f32::NEG_INFINITY),
            display_visibility: Visibility::Inherited,
            ready: false, revealed: false, patched: false, rolled_back: false }
    }

    pub(crate) fn ready(&self) -> bool { self.ready }
    pub(crate) fn revealed(&self) -> bool { self.revealed }
    pub(crate) fn patched(&self) -> bool { self.patched }
    pub(crate) fn rolled_back(&self) -> bool { self.rolled_back }
    pub(crate) fn group(&self) -> Option<Entity> { self.group }
    pub(crate) fn take_group(&mut self) -> Option<(Entity, Option<Entity>)> {
        self.group.take().map(|group| (group, self.forced_group.take()))
    }
    pub(super) fn take_static_proof(&mut self) -> super::SurfaceProof { std::mem::take(&mut self.static_proof) }
    pub(crate) fn bounds(&self) -> (Vec3, Vec3) { (self.minimum, self.maximum) }
    pub(crate) fn conflicted(&self) -> bool {
        self.asset_conflicted || self.swap.as_ref().is_some_and(GeometrySwap::conflicted)
    }
    pub(crate) fn abandon_missing_node(&mut self) { self.revealed = false; }

    /// 所有已登记图元共享一份资产代次；未收口是等待，真正的来源改动才撤销交接。
    pub(crate) fn assets_ready(&mut self, world: &World) -> Result<bool, String> {
        let Some(group) = self.asset_group else { return Ok(true); };
        let Some(expected) = self.asset_version else { return Ok(false); };
        let meshes = world.get_resource_ref::<Assets<Mesh>>().ok_or("网格资产已失效")?;
        let versions = world.get_resource::<MeshAssetVersions>().ok_or("网格资产版本已失效")?;
        if !versions.caught_up(meshes.last_changed()) { return Ok(false); }
        if versions.group_version(group) != Some(expected)
            || self.sources.is_some_and(|(group, version)| versions.group_version(group) != Some(version)) {
            // 候选自身换代只撤销本次交接；不能据此断言实际原网格被外部修改。
            self.asset_conflicted |= self.sources.is_none_or(|(group, version)| versions.group_version(group) != Some(version));
            return Err("原网格或候选网格在交接期间发生变化".into());
        }
        Ok(true)
    }

    fn watch_primitive(&mut self, world: &mut World, source: AssetId<Mesh>,
        full: AssetId<Mesh>, display: AssetId<Mesh>, baseline: Option<AssetId<Mesh>>) -> Result<bool, String> {
        if !self.assets_ready(world)? { return Ok(false); }
        let meshes = world.get_resource_ref::<Assets<Mesh>>().ok_or("网格资产已失效")?;
        if meshes.get(source).is_none() { return Err("原图元网格已失效".into()); }
        if meshes.get(full).is_none() || meshes.get(display).is_none() { return Ok(false); }
        if baseline.is_some_and(|id| meshes.get(id).is_none()) { return Ok(false); }
        let tick = meshes.last_changed();
        if !world.get_resource::<MeshAssetVersions>().ok_or("网格资产版本已失效")?.caught_up(tick) {
            return Ok(false);
        }
        let group = match self.asset_group {
            Some(group) => group,
            None => {
                let group = world.resource_mut::<MeshAssetVersions>().new_group();
                self.asset_group = Some(group);
                group
            }
        };
        // 【功能设计】登记和取版本处于同一次独占访问；此前的事件已冲刷，之后的写入会使版本失效。
        let mut ids = [source, full, display, source];
        let count = if let Some(baseline) = baseline.filter(|id| *id != source && *id != full && *id != display) {
            ids[3] = baseline;
            4
        } else { 3 };
        let version = world.resource_mut::<MeshAssetVersions>()
            .watch_group_caught_up(group, &ids[1..count], tick).ok_or("网格资产事件尚未收口")?;
        // 来源单独计代次，任一候选改写只撤销本次事务，不误报其他原图元冲突。
        let mut tracker = world.resource_mut::<MeshAssetVersions>();
        let sources = self.sources.map_or_else(|| tracker.new_group(), |(group, _)| group);
        tracker.watch_group(sources, source);
        self.sources.get_or_insert((sources, tracker.group_version(sources).unwrap()));
        self.watched.push_back((sources, source));
        self.watched.extend(ids[1..count].iter().map(|id| (group, *id)));
        self.asset_version.get_or_insert(version);
        Ok(true)
    }

    /// 分帧归还实际登记的引用，最后一项释放后才退休来源组。
    pub(crate) fn retire_assets(&mut self, world: &mut World, budget: usize) -> bool {
        if !self.static_proof.items.is_empty() {
            self.static_proof.retire(world, budget);
            return false;
        }
        let Some(group) = self.asset_group else { return true; };
        let mut versions = world.resource_mut::<MeshAssetVersions>();
        for _ in 0..budget {
            let Some((group, id)) = self.watched.pop_front() else { break; };
            versions.unwatch_group(group, id);
        }
        if !self.watched.is_empty() { return false; }
        versions.retire_group(group);
        self.asset_group = None;
        self.asset_version = None;
        if let Some((sources, _)) = self.sources.take() { versions.retire_group(sources); }
        true
    }

    fn owns_original(&self, world: &World, group: Entity) -> bool {
        world.get::<NodeSurfaceGroup>(group).is_some_and(|marker| marker.node == self.entity)
            && world.get::<ChildOf>(group).map(ChildOf::parent) == Some(self.entity)
            && world.get::<Transform>(group) == Some(&Transform::IDENTITY)
            && world.get::<VisibilityPair>(group).map(|pair| pair.forced) == self.original_pair
            && paired_group_owned(world, group)
    }

    fn owns_candidate(&self, world: &World, group: Entity) -> bool {
        world.get::<NodeSurfaceCandidate>(group).is_some_and(|marker| marker.node == self.entity)
            && world.get::<ChildOf>(group).map(ChildOf::parent) == Some(self.entity)
            && world.get::<Transform>(group) == Some(&Transform::IDENTITY)
            && world.get::<VisibilityPair>(group).map(|pair| pair.forced) == self.forced_group
            && paired_group_owned(world, group)
    }

    /// 相同候选可供多个场景实例复用；每帧按预算只复制少量绑定和图元。
    pub(crate) fn prepare(&mut self, world: &mut World, base: &NodeSurfaces,
        before: &MeshCandidateAsset, full: &MeshCandidateAsset, static_asset: Option<&MeshCandidateAsset>, bounds: &[Aabb],
        static_view: bool, budget: usize, comparison_budget: usize) -> Result<(), String> {
        if !base.owns_group(world) || world.get::<Transform>(base.group) != Some(&Transform::IDENTITY) {
            return Err("原表面组已被接管".into());
        }
        if !self.assets_ready(world)? { return Ok(()); }
        if self.ready { return Ok(()); }
        self.display_visibility = base.display_visibility();
        let Some((count, _)) = full.primitive(world, self.node, 0)? else { return Ok(()); };
        if !base.accepts_primitive_count(count) || count != bounds.len() {
            return Err("候选图元数量与原节点不一致".into());
        }
        let group = *self.group.get_or_insert_with(|| world.spawn((Name::new("网格历史候选表面"),
            NodeSurfaceCandidate { node: self.entity }, Transform::IDENTITY, Visibility::Hidden,
            ChildOf(self.entity))).id());
        if !self.owns_candidate(world, group) { return Err("候选表面组已被接管".into()); }
        if self.swap.is_none() {
            self.original_pair = base.forced_group.as_ref().map(|group| group.entity);
            self.swap = Some(base.swap());
        }
        if !self.owns_original(world, base.group) { return Err("原表面组已被接管".into()); }
        let mut remaining = budget;
        let mut comparison_bytes = comparison_budget.max(4);
        while remaining > 0 && self.cursor < base.originals.len() {
            let index = base.primitive_index(self.cursor).ok_or("原图元索引不连续")?;
            let source = *base.originals.get(&index).ok_or("原节点图元身份不连续")?;
            if self.primitive.is_none() {
                if self.comparison.is_none() {
                    let Some((before_count, baseline)) = before.primitive(world, self.node, index)? else { return Ok(()); };
                    if before_count != count { return Err("原文档与候选的图元数量不一致".into()); }
                    let Some((_, full_mesh)) = full.primitive(world, self.node, index)? else { return Ok(()); };
                    let display_mesh = if let Some(asset) = static_asset {
                        let Some((static_count, mesh)) = asset.primitive(world, self.node, index)? else { return Ok(()); };
                        if static_count != count { return Err("基础姿态候选图元数量不一致".into()); }
                        mesh
                    } else { full_mesh.clone() };
                    let Some(max_attributes) = max_vertex_attributes(world) else { return Ok(()); };
                    let mesh = world.entity(source).get_ref::<Mesh3d>().ok_or("原图元缺少网格")?;
                    let (old, source_tick) = (mesh.0.clone(), mesh.last_changed());
                    if !self.watch_primitive(world, old.id(), full_mesh.id(), display_mesh.id(), Some(baseline.id()))? { return Ok(()); }
                    let versions = world.resource::<MeshAssetVersions>().pair(old.id(), baseline.id())
                        .ok_or("原图元比较版本已失效")?;
                    let proof = {
                        let meshes = world.resource::<Assets<Mesh>>();
                        MeshEquivalence::begin_content(meshes.get(&old).ok_or("原图元网格已失效")?,
                            meshes.get(&baseline).ok_or("原文档网格尚未加载")?, versions, max_attributes)
                    };
                    let proof = match proof {
                        Ok(proof) => proof,
                        Err(error) => { self.asset_conflicted = true; return Err(format!("原图元与历史来源不同：{error}")); }
                    };
                    self.comparison = Some(SourceComparison { source, source_mesh: old, source_tick,
                        baseline, full: full_mesh, display: display_mesh, versions, proof });
                    world.increment_change_tick();
                    remaining -= 1;
                }
                let comparison = self.comparison.as_mut().expect("已登记本图元的来源比较");
                let unchanged = comparison.source == source && base.primitive_group(world, source).is_some()
                    && world.get_entity(source).ok().is_some_and(|entity| entity.get_ref::<Mesh3d>()
                        .is_some_and(|mesh| mesh.0 == comparison.source_mesh && mesh.last_changed() == comparison.source_tick));
                if !unchanged { self.asset_conflicted = true; return Err("原图元在来源比较期间被其他操作接管".into()); }
                let versions = world.resource::<MeshAssetVersions>()
                    .pair(comparison.source_mesh.id(), comparison.baseline.id()).ok_or("原图元比较版本已失效")?;
                if versions != comparison.versions { self.asset_conflicted = true; return Err("原图元在来源比较期间发生变化".into()); }
                let compared = {
                    let meshes = world.resource::<Assets<Mesh>>();
                    comparison.proof.advance_budgeted(meshes.get(&comparison.source_mesh).ok_or("原图元网格已失效")?,
                        meshes.get(&comparison.baseline).ok_or("原文档网格已失效")?, versions, &mut comparison_bytes)
                };
                match compared {
                    Ok(false) => return Ok(()),
                    Err(error) => { self.asset_conflicted = true; return Err(format!("原图元与历史来源不同：{error}")); }
                    Ok(true) => {}
                }
                if static_view && !self.static_proof.record(world, base, index, comparison.full.clone(),
                    comparison.display.clone(), bounds[index])? { return Ok(()); }
                let comparison = self.comparison.take().expect("已完成图元来源比较");
                if self.cursor == 0 { self.first = Some((comparison.source_mesh, comparison.full.clone())); }
                let bounds = bounds[index];
                self.swap.as_mut().unwrap().record(world, source, comparison.full, bounds)?;
                let transform = world.get::<Transform>(source).copied().unwrap_or(Transform::IDENTITY);
                super::super::model::include_transformed_aabb(&mut self.minimum, &mut self.maximum,
                    &GlobalTransform::from(transform), &bounds);
                self.primitive = Some(PrimitiveCopy::new(world, source, comparison.display, bounds, !static_view)?);
            }
            if !self.primitive.as_mut().unwrap().advance(world, &mut remaining)? { return Ok(()); }
            let parent = candidate_parent_for_source(world, self.entity, group, &mut self.forced_group, base, source)?;
            let child = self.primitive.take().unwrap().spawn(world, parent)?;
            // 创建回调可能改写原组或候选图元，不能把被接管的结果纳入换代。
            if !self.owns_original(world, base.group) || !self.owns_candidate(world, group)
                || base.primitive_group(world, source).is_none()
                || world.get::<ChildOf>(child).map(ChildOf::parent) != Some(parent)
                || world.get::<super::primitive_copy::CandidatePrimitive>(child).is_none_or(|marker| marker.group != parent)
                || world.get::<super::CandidateSource>(child).is_none_or(|marker| marker.group != parent || marker.original != source)
            { return Err("候选图元在创建期间被其他操作接管".into()); }
            if static_view { self.static_proof.items.get_mut(&index).unwrap().child = Some(child); }
            if base.originals.len() > 1 { super::group_watch::track(world, group, child); }
            self.cursor += 1;
        }
        self.ready = self.cursor == base.originals.len();
        Ok(())
    }

    /// 同一节点只翻转两个父组，调用方需在同帧核对实例/来源并隐藏旧临时组。
    pub(crate) fn reveal(&mut self, world: &mut World, original: Entity) -> Result<(), String> {
        if !self.assets_ready(world)? { return Err("网格资产正在等待事件收口".into()); }
        let group = self.group.ok_or("候选表面已失效")?;
        if !self.ready || !self.owns_original(world, original) || !self.owns_candidate(world, group)
            || world.get::<Visibility>(original).is_none_or(|visibility|
                !paired_visibility_matches(world, original, *visibility))
            || !paired_visibility_matches(world, group, Visibility::Hidden) {
            return Err("原表面或候选表面尚未就绪".into());
        }
        super::group_watch::flush(world);
        let swap = self.swap.as_mut().ok_or("缺少原图元换代事务")?;
        swap.verify(world, false)?;
        if !super::group_watch::current(world, group, swap.count()) {
            return Err("候选图元在交接前已变化".into());
        }
        set_paired_visibility(world, original, Visibility::Hidden);
        set_paired_visibility(world, group, self.display_visibility);
        self.revealed = true;
        Ok(())
    }

    pub(crate) fn apply(&mut self, world: &mut World, budget: usize) -> Result<(), String> {
        if !self.assets_ready(world)? { return Ok(()); }
        let group = self.group.ok_or("候选表面已失效")?;
        if !self.owns_candidate(world, group) || !paired_visibility_matches(world, group, self.display_visibility) {
            return Err("候选表面在换代期间已被接管".into());
        }
        self.patched = self.swap.as_mut().ok_or("换代事务已失效")?.apply(world, budget)?;
        Ok(())
    }

    pub(crate) fn rollback(&mut self, world: &mut World, budget: usize) -> Result<(), String> {
        self.rolled_back = self.swap.as_mut().ok_or("换代事务已失效")?.rollback(world, budget)?;
        Ok(())
    }

    pub(crate) fn hide_candidate(&mut self, world: &mut World) {
        if let Some(group) = self.group && self.owns_candidate(world, group) {
            set_paired_visibility(world, group, Visibility::Hidden);
        }
        self.revealed = false;
    }

    /// 原组已完全换代后保留动态形态权重，再按编辑姿态决定最终可见组。
    pub(crate) fn finish(&mut self, world: &mut World, original: Entity, static_view: bool) -> Result<(), String> {
        if !self.assets_ready(world)? { return Err("网格资产正在等待事件收口".into()); }
        let group = self.group.ok_or("候选表面已失效")?;
        if !self.patched || !self.owns_original(world, original) || !self.owns_candidate(world, group)
            || !paired_visibility_matches(world, original, Visibility::Hidden)
            || !paired_visibility_matches(world, group, self.display_visibility) {
            return Err("换代尚未完成或表面已失效".into());
        }
        super::group_watch::flush(world);
        let swap = self.swap.as_mut().ok_or("缺少原图元换代事务")?;
        swap.verify(world, true)?;
        if !super::group_watch::current(world, group, swap.count()) {
            return Err("候选图元在换代期间已变化".into());
        }
        if static_view {
            if self.static_proof.items.len() != swap.count() { return Err("静态候选缺少图元证明".into()); }
            if swap.count() == 1 {
                let item = self.static_proof.items.values().next().unwrap();
                let child = item.child.ok_or("静态候选图元已失效")?;
                let parent = world.get::<ChildOf>(child).map(ChildOf::parent);
                if parent.is_none_or(|parent| parent != group && Some(parent) != self.forced_group)
                    || world.get::<super::CandidateSource>(child).is_none_or(|marker|
                        marker.original != item.source || Some(marker.group) != parent)
                    || world.get::<Mesh3d>(child).is_none_or(|mesh| mesh.0 != item.mesh)
                { return Err("静态候选图元归属已变化".into()); }
            }
        }
        let (old, new) = self.first.as_ref().ok_or("候选没有可用图元")?;
        rebind_morph(world, self.entity, old, new)?;
        set_paired_visibility(world, original, if static_view { Visibility::Hidden } else { self.display_visibility });
        set_paired_visibility(world, group, if static_view { self.display_visibility } else { Visibility::Hidden });
        Ok(())
    }
}

fn max_vertex_attributes(world: &World) -> Option<usize> {
    let device = world.get_resource::<RenderDevice>().map(|device| device.limits().max_vertex_attributes as usize);
    // 无 GPU 的 ECS 事务回归显式注入相同种类的设备上限；正式运行只读取实际设备。
    #[cfg(test)]
    { device.or_else(|| world.get_resource::<TestVertexAttributeLimit>().map(|limit| limit.0)) }
    #[cfg(not(test))]
    { device }
}

/// 保留当前动态权重，只更新形态键查名所需的首图元身份。
pub(super) fn rebind_morph(world: &mut World, node: Entity, old: &Handle<Mesh>, new: &Handle<Mesh>) -> Result<(), String> {
    let Some(mut weights) = world.get_mut::<MorphWeights>(node) else { return Ok(()); };
    if weights.first_mesh().is_some_and(|mesh| mesh != old) { return Err("形态键网格绑定已改变".into()); }
    // 正常 GLB 由 Bevy 构造并限制权重数量；反射可绕过构造，必须在复制前检查同一上限。
    if weights.weights().len() > MAX_MORPH_WEIGHTS {
        return Err(format!("形态权重数量超过 Bevy 上限 {MAX_MORPH_WEIGHTS}"));
    }
    let replacement = MorphWeights::new(weights.weights().to_vec(), Some(new.clone())).map_err(|error| error.to_string())?;
    // 原位替换仍记录组件变更，但不会触发插入或丢弃观察器破坏正在交接的表面组。
    *weights = replacement;
    Ok(())
}

#[cfg(test)]
#[path = "instance_transition_idle_tests.rs"]
mod idle_tests;
#[cfg(test)]
#[path = "instance_transition_prepare_tests.rs"]
mod prepare_tests;
#[cfg(test)]
#[path = "instance_transition_race_tests.rs"]
mod race_tests;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn transition_asset_group_waits_for_real_events_and_retires_aliased_watches() {
        use bevy::asset::{AssetEventSystems, AssetPlugin};
        use super::super::mesh_asset_versions;

        let mut app = App::new();
        app.add_plugins((MinimalPlugins, AssetPlugin::default())).init_asset::<Mesh>()
            .init_resource::<MeshAssetVersions>()
            .add_systems(PostUpdate, mesh_asset_versions::before_flush.before(AssetEventSystems))
            .add_systems(PostUpdate, mesh_asset_versions::collect.after(AssetEventSystems));
        let (source, candidate, unrelated) = {
            let mut assets = app.world_mut().resource_mut::<Assets<Mesh>>();
            (assets.add(Cuboid::default()), assets.add(Cuboid::default()), assets.add(Cuboid::default()))
        };
        app.update(); // 真实资产事件收口后，才能取得来源组的第一份票据。
        let mut transition = InstanceTransition::new(0, Entity::PLACEHOLDER);
        assert!(transition.watch_primitive(app.world_mut(), source.id(), candidate.id(), candidate.id(), None).unwrap());
        assert!(transition.assets_ready(app.world()).unwrap());

        app.world_mut().increment_change_tick();
        app.world_mut().resource_mut::<Assets<Mesh>>().get_mut(&unrelated).unwrap()
            .insert_attribute(Mesh::ATTRIBUTE_POSITION, vec![[2.0, 0.0, 0.0]; 24]);
        assert!(!transition.assets_ready(app.world()).unwrap(), "未冲刷的真实写入只能等待");
        app.update();
        assert!(transition.assets_ready(app.world()).unwrap(), "无关资源变化不能撤销当前来源组");

        app.world_mut().increment_change_tick();
        app.world_mut().resource_mut::<Assets<Mesh>>().get_mut(&source).unwrap()
            .insert_attribute(Mesh::ATTRIBUTE_POSITION, vec![[3.0, 0.0, 0.0]; 24]);
        assert!(!transition.assets_ready(app.world()).unwrap());
        app.update();
        assert!(transition.assets_ready(app.world()).is_err(), "同句柄原位修改必须撤销旧交接");
        assert!(transition.conflicted(), "资产冲突必须走原有实际来源恢复路径");

        // 候选两次登记同一 ID；每帧只释放预算内的一份，最后才能退休分组。
        assert!(!transition.retire_assets(app.world_mut(), 1));
        assert!(!transition.retire_assets(app.world_mut(), 1));
        assert!(transition.retire_assets(app.world_mut(), 1));
        assert!(transition.retire_assets(app.world_mut(), 1));
        assert!(app.world().resource::<MeshAssetVersions>().pair(source.id(), candidate.id()).is_none());
        let meshes = app.world().resource::<Assets<Mesh>>();
        let Some(bevy::mesh::VertexAttributeValues::Float32x3(positions)) = meshes.get(&source).unwrap()
            .attribute(Mesh::ATTRIBUTE_POSITION) else { panic!("真实来源坐标已失效") };
        assert_eq!(positions[0], [3.0, 0.0, 0.0], "取消及退休不能覆盖外部来源的新内容");

        // 原始、完整候选和显示候选也可能全部指向同一个 ID；真实移除仍须撤销整组。
        let mut aliases = InstanceTransition::new(0, Entity::PLACEHOLDER);
        assert!(aliases.watch_primitive(app.world_mut(), source.id(), source.id(), source.id(), None).unwrap());
        app.world_mut().increment_change_tick();
        assert!(app.world_mut().resource_mut::<Assets<Mesh>>().remove(source.id()).is_some());
        assert!(!aliases.assets_ready(app.world()).unwrap());
        app.update();
        assert!(aliases.assets_ready(app.world()).is_err());
        assert!(aliases.conflicted());
        assert!(!aliases.retire_assets(app.world_mut(), 2));
        assert!(aliases.retire_assets(app.world_mut(), 1));
        assert!(app.world().resource::<Assets<Mesh>>().get(&candidate).is_some());
    }

    #[test]
    fn reflected_excess_morph_weights_are_rejected_before_copying() {
        use bevy::reflect::prelude::Struct;

        let mut world = World::new();
        let meshes = Assets::<Mesh>::default();
        let old = meshes.reserve_handle();
        let new = meshes.reserve_handle();
        let node = world.spawn(MorphWeights::new(vec![0.5], Some(old.clone())).unwrap()).id();
        let mut weights = world.get_mut::<MorphWeights>(node).unwrap();
        weights.field_mut("weights").unwrap().try_downcast_mut::<Vec<f32>>().unwrap()
            .resize(MAX_MORPH_WEIGHTS + 1, 0.5);
        drop(weights);

        assert!(rebind_morph(&mut world, node, &old, &new).is_err());
        let weights = world.get::<MorphWeights>(node).unwrap();
        assert_eq!(weights.weights().len(), MAX_MORPH_WEIGHTS + 1);
        assert!(weights.weights().iter().all(|weight| *weight == 0.5));
        assert_eq!(weights.first_mesh(), Some(&old));
    }

    #[test]
    fn morph_rebind_preserves_live_weights_without_lifecycle_reentry() {
        #[derive(Resource, Default)]
        struct LifecycleCalls(usize);

        let mut world = World::new();
        let meshes = Assets::<Mesh>::default();
        let old = meshes.reserve_handle();
        let new = meshes.reserve_handle();
        let node = world.spawn(MorphWeights::new(vec![0.0, 0.0], Some(old.clone())).unwrap()).id();
        world.init_resource::<LifecycleCalls>();
        world.add_observer(|_: On<Insert<MorphWeights>>, mut calls: ResMut<LifecycleCalls>| calls.0 += 1).flush();
        world.add_observer(|_: On<Discard<MorphWeights>>, mut calls: ResMut<LifecycleCalls>| calls.0 += 1).flush();
        world.get_mut::<MorphWeights>(node).unwrap().weights_mut().copy_from_slice(&[0.25, 0.75]);
        let previous = world.entity(node).get_ref::<MorphWeights>().unwrap().last_changed();
        world.increment_change_tick();

        rebind_morph(&mut world, node, &old, &new).unwrap();
        let weights = world.entity(node).get_ref::<MorphWeights>().unwrap();
        assert_eq!(weights.weights(), &[0.25, 0.75]);
        assert_eq!(weights.first_mesh(), Some(&new));
        assert_ne!(weights.last_changed(), previous);
        assert_eq!(world.resource::<LifecycleCalls>().0, 0);

        // 确认观察器确实已经安装：普通 insert 替换会触发丢弃及插入事件。
        world.entity_mut(node).insert(MorphWeights::new(vec![0.5], Some(new)).unwrap());
        assert_eq!(world.resource::<LifecycleCalls>().0, 2);
    }

    #[test]
    fn single_candidate_keeps_old_surface_visible_if_source_changed_before_reveal() {
        let mut world = World::new();
        let meshes = Assets::<Mesh>::default();
        let node = world.spawn_empty().id();
        let original = world.spawn((NodeSurfaceGroup { node }, Transform::IDENTITY, Visibility::Inherited, ChildOf(node))).id();
        let candidate = world.spawn((NodeSurfaceCandidate { node }, Transform::IDENTITY, Visibility::Hidden, ChildOf(node))).id();
        let source = world.spawn((Mesh3d(meshes.reserve_handle()), Transform::IDENTITY,
            Visibility::Inherited, ChildOf(original))).id();
        let bounds = Aabb::from_min_max(Vec3::ZERO, Vec3::ONE);
        let mut swap = GeometrySwap::new(original, 1);
        swap.record(&world, source, meshes.reserve_handle(), bounds).unwrap();
        let mut transition = InstanceTransition::new(0, node);
        transition.group = Some(candidate);
        transition.swap = Some(swap);
        transition.ready = true;

        world.get_mut::<Transform>(source).unwrap().translation.x = 2.0;
        assert!(transition.reveal(&mut world, original).is_err());
        assert_eq!(world.get::<Visibility>(original), Some(&Visibility::Inherited));
        assert_eq!(world.get::<Visibility>(candidate), Some(&Visibility::Hidden));
        assert!(!transition.revealed());
    }

    #[test]
    fn multi_candidate_must_not_publish_after_an_early_source_changes() {
        assert_multi_candidate_preserves_early_source(false);
    }

    #[test]
    fn multi_candidate_preserves_an_early_material_change_and_source_access() {
        assert_multi_candidate_preserves_early_source(true);
    }

    fn assert_multi_candidate_preserves_early_source(change_material: bool) {
        use bevy::ecs::system::RunSystemOnce;
        use feathrise_editor_animation_model::types::EmbeddedPrimitive;

        let mut world = World::new();
        let meshes = Assets::<Mesh>::default();
        let materials = Assets::<StandardMaterial>::default();
        let node = world.spawn((Transform::IDENTITY, Visibility::Inherited)).id();
        let sources: Vec<_> = (0..2).map(|index| world.spawn((Mesh3d(meshes.reserve_handle()),
            MeshMaterial3d::<StandardMaterial>::default(), Transform::IDENTITY, Visibility::Inherited,
            EmbeddedPrimitive { index, material: None, inverted: false }, ChildOf(node))).id()).collect();
        let mut base = NodeSurfaces::begin(&mut world, node).unwrap();
        while !base.wrap_step(&mut world).unwrap() {}
        let group = world.spawn((NodeSurfaceCandidate { node }, Transform::IDENTITY, Visibility::Hidden, ChildOf(node))).id();
        let bounds = Aabb::from_min_max(Vec3::ZERO, Vec3::ONE);
        let mut swap = GeometrySwap::for_node(base.group, node, sources.len());
        let mut candidates = Vec::new();
        for (index, &source) in sources.iter().enumerate() {
            let mesh = meshes.reserve_handle();
            swap.record(&world, source, mesh.clone(), bounds).unwrap();
            candidates.push(PrimitiveCopy::new(&world, source, mesh, bounds, false).unwrap().spawn(&mut world, group).unwrap());
            super::super::group_watch::track(&mut world, group, candidates[index]);
            if index == 0 {
                // 第一项准备后、第二项尚未处理时，真实 ECS 系统仍可原位修改原实体。
                world.increment_change_tick();
                if change_material {
                    world.get_mut::<MeshMaterial3d<StandardMaterial>>(source).unwrap().0 = materials.reserve_handle();
                } else {
                    world.get_mut::<Transform>(source).unwrap().translation.x = 2.0;
                }
            }
        }
        let mut transition = InstanceTransition::new(0, node);
        transition.group = Some(group);
        transition.swap = Some(swap);
        transition.ready = true;

        let result = transition.reveal(&mut world, base.group);
        assert!(transition.conflicted(), "实际来源改写必须撤销整组凭据");
        let original_visible = world.get::<Visibility>(base.group) == Some(&Visibility::Inherited);
        let candidate_visible = world.get::<Visibility>(group) == Some(&Visibility::Inherited);
        if result.is_err() {
            assert!(original_visible && !candidate_visible, "拒绝时必须保留原画面");
        } else {
            assert_ne!(original_visible, candidate_visible, "发布后必须恰有一份完整画面");
            if candidate_visible {
                assert_eq!(world.get::<Transform>(candidates[0]), world.get::<Transform>(sources[0]), "候选不能遮住原图元的新姿态");
                assert_eq!(world.get::<MeshMaterial3d<StandardMaterial>>(candidates[0]).map(|material| &material.0),
                    world.get::<MeshMaterial3d<StandardMaterial>>(sources[0]).map(|material| &material.0), "候选不能遮住原图元的新材质");
            }
        }

        // 其他项目系统仍能按原实体查询并原位修改组件；不能靠移除原绑定托管画面。
        let source = sources[0];
        let replacement = materials.reserve_handle();
        let expected = replacement.clone();
        world.run_system_once(move |mut query: Query<(&Mesh3d, &mut MeshMaterial3d<StandardMaterial>, &Transform)>| {
            let (_, mut material, _) = query.get_mut(source).expect("原实体必须保留网格、材质和姿态");
            material.0 = replacement.clone();
        }).unwrap();
        assert_eq!(world.get::<MeshMaterial3d<StandardMaterial>>(source).unwrap().0, expected);
        if candidate_visible {
            assert_eq!(world.get::<MeshMaterial3d<StandardMaterial>>(candidates[0]).map(|material| &material.0),
                world.get::<MeshMaterial3d<StandardMaterial>>(source).map(|material| &material.0), "已发布画面必须继续跟随原实体材质");
        }
    }

    #[test]
    fn history_does_not_reveal_or_hide_a_reparented_surface() {
        for reparent_candidate in [false, true] {
            let mut world = World::new();
            let meshes = Assets::<Mesh>::default();
            let node = world.spawn_empty().id();
            let other = world.spawn_empty().id();
            let original = world.spawn((NodeSurfaceGroup { node }, Transform::IDENTITY, Visibility::Inherited, ChildOf(node))).id();
            let candidate = world.spawn((NodeSurfaceCandidate { node }, Transform::IDENTITY, Visibility::Hidden, ChildOf(node))).id();
            let source = world.spawn((Mesh3d(meshes.reserve_handle()), ChildOf(original))).id();
            let mut swap = GeometrySwap::for_node(original, node, 1);
            swap.record(&world, source, meshes.reserve_handle(), Aabb::from_min_max(Vec3::ZERO, Vec3::ONE)).unwrap();
            let mut transition = InstanceTransition::new(0, node);
            transition.group = Some(candidate);
            transition.swap = Some(swap);
            transition.ready = true;
            let changed = if reparent_candidate { candidate } else { original };
            world.entity_mut(changed).insert(ChildOf(other));

            assert!(transition.reveal(&mut world, original).is_err());
            assert_eq!(world.get::<Visibility>(original), Some(&Visibility::Inherited));
            assert_eq!(world.get::<Visibility>(candidate), Some(&Visibility::Hidden));
            if reparent_candidate {
                world.entity_mut(candidate).insert(Visibility::Inherited);
                transition.hide_candidate(&mut world);
                assert_eq!(world.get::<Visibility>(candidate), Some(&Visibility::Inherited));
            }
        }
    }
}
