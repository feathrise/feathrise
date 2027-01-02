//! 同帧换树时只延续已经显示的静态草稿。旧文件、旧节点和输入回执均不能复用。
use super::*;
use bevy::{ecs::entity_disabling::Disabled, world_serialization::{InstanceId, WorldAsset, WorldAssetRoot, WorldInstance, WorldInstanceSpawner}};
use feathrise_scene_content::gltf_source::{EmbeddedNodeIndex, EmbeddedPrimitive};

#[derive(Clone)]
pub(super) struct Visual {
    instance: InstanceId,
    asset: AssetId<WorldAsset>,
    parts: Arc<[Part]>,
}

struct Part {
    bounds: Aabb,
    baseline: Handle<Mesh>,
    displayed: Handle<Mesh>,
    versions: MeshVersions,
    surface: (Option<usize>, bool, Transform),
}

fn surface(world: &World, primitive: Entity, index: usize) -> Option<(Option<usize>, bool, Transform)> {
    let p = world.get::<EmbeddedPrimitive>(primitive)?;
    if p.index != index || world.get::<Disabled>(primitive).is_some()
        || world.get::<bevy::mesh::skinning::SkinnedMesh>(primitive).is_some()
        || world.get::<bevy::mesh::morph::MeshMorphWeights>(primitive).is_some() { return None; }
    Some((p.material, p.inverted, *world.get::<Transform>(primitive)?))
}

pub(super) fn mesh_bytes(world: &World, handle: &Handle<Mesh>) -> Option<usize> {
    let mesh = world.resource::<Assets<Mesh>>().get(handle)?;
    let indices = mesh.try_indices_option().ok()?.map_or(0, |i| i.len().saturating_mul(4));
    mesh.get_vertex_buffer_size().checked_add(indices)
}

impl Visual {
    pub(super) fn capture(world: &mut World, job: &Job, displayed: &SceneDisplayedMesh) -> Option<Self> {
        let entry = &displayed.entry;
        let source = &displayed.source_mesh;
        let primitives = &job.wrapped.front()?.proof.instance.node.primitives;
        if primitives.is_empty() || primitives.len() > NODES_PER_FRAME || primitives.len() != displayed.primitives
            || source.mounted.is_some() || source.baseline_hash != displayed.baseline_hash { return None; }
        let instance = **world.get::<WorldInstance>(entry.root)?;
        let asset = world.get::<WorldAssetRoot>(entry.root)?.0.id();
        let frozen = job.frozen.as_ref()?;
        let tracker = world.resource::<MeshAssetVersions>();
        let mut remaining = BYTES_PER_FRAME;
        let mut pending = Vec::with_capacity(primitives.len());
        for index in 0..primitives.len() {
            let p = primitives.get(&index)?;
            let bounds = *world.get::<Aabb>(p.entity)?;
            let identity = surface(world, p.entity, index)?;
            // 首次用独立冻结原件。撤销或重入时比较对象可能是草稿，绝不能把它当作磁盘基线。
            let baseline = if let Some(checked) = frozen.reverified.get(&index) {
                if tracker.pair(source.meshes.get(&index)?.id(), checked.mesh.id())? != checked.expected { return None; }
                checked.mesh.clone()
            } else if frozen.disk_comparison {
                let (count, original) = job.asset.as_ref()?.primitive(world, entry.node, index).ok()??;
                if count != primitives.len() { return None; }
                original
            } else {
                let old = world.get::<SceneDisplayedMesh>(entry.entity)?;
                let visual = old.visual.as_ref()?;
                let part = visual.parts.get(index)?;
                if old.baseline_hash != displayed.baseline_hash || visual.instance != instance || visual.asset != asset
                    || !part.current(tracker) { return None; }
                part.baseline.clone()
            };
            remaining = remaining.checked_sub(mesh_bytes(world, &baseline)?)?;
            pending.push((baseline, p.mesh.clone(), bounds, identity));
        }
        // 整组满足同帧预算后才登记。原始来源的监听仍在，独占访问中不会跨越事件屏障。
        let tick = world.get_resource_ref::<Assets<Mesh>>()?.last_changed();
        let mut tracker = world.resource_mut::<MeshAssetVersions>();
        if !tracker.caught_up(tick) { return None; }
        let parts = pending.into_iter().map(|(baseline, displayed, bounds, surface)| {
            tracker.watch_caught_up(baseline.id(), tick);
            tracker.watch_caught_up(displayed.id(), tick);
            let versions = tracker.content_pair(baseline.id(), displayed.id()).expect("本次独占已核验两份资产");
            Part { bounds, baseline, displayed, versions, surface }
        }).collect();
        Some(Self { instance, asset, parts })
    }

    pub(super) fn release(&self, versions: &mut MeshAssetVersions) {
        for part in self.parts.iter() { part.release(versions); }
    }
}

impl Part {
    fn release(&self, versions: &mut MeshAssetVersions) {
        versions.unwatch(self.baseline.id());
        versions.unwatch(self.displayed.id());
    }

    fn current(&self, tracker: &MeshAssetVersions) -> bool {
        tracker.content_pair(self.baseline.id(), self.displayed.id()) == Some(self.versions)
    }

    fn matches(&self, world: &World, entity: Entity, index: usize, source: &Handle<Mesh>, budget: &mut usize) -> bool {
        if surface(world, entity, index) != Some(self.surface)
            || world.get::<Mesh3d>(entity).is_none_or(|mesh| &mesh.0 != source) { return false; }
        // 同 AssetId 也可能已被就地改写，仍需用独立原件比较全部实际数据。
        let versions = world.resource::<MeshAssetVersions>();
        let assets = world.resource::<Assets<Mesh>>();
        if !self.current(versions) || !assets.contains(&self.displayed) { return false; }
        let Some(pair) = versions.pair(source.id(), self.baseline.id()) else { return false; };
        let (Some(a), Some(b)) = (assets.get(source), assets.get(&self.baseline)) else { return false; };
        let Ok(mut check) = (world.resource::<MeshProjection>().compare)(a, b, pair) else { return false; };
        check.advance_budgeted(a, b, pair, budget) == Ok(true)
    }
}

#[derive(Default, Resource)]
pub(super) struct Transfers {
    old: BTreeMap<(Entity, usize), SceneDisplayedMesh>,
    added: Vec<Entity>,
    parts: usize,
}

pub(super) fn install(app: &mut App) {
    app.init_resource::<Transfers>().add_observer(new_node)
        .add_systems(PostUpdate, reattach.after(mesh_asset_versions::collect).after(TransformSystems::Propagate)
            .before(VisibilitySystems::VisibilityPropagate).before(advance));
}

pub(super) fn removed(mut transfers: ResMut<Transfers>, index: &mut DisplayedIndex, marker: &SceneDisplayedMesh) {
    let Some(snapshot) = &marker.visual else { return; };
    if matches!(marker.source, DisplayedSource::Draft(_)) && transfers.parts + marker.primitives <= NODES_PER_FRAME
        && let std::collections::btree_map::Entry::Vacant(slot) = transfers.old.entry((marker.entry.root, marker.entry.node))
    {
        slot.insert(marker.clone());
        transfers.parts += marker.primitives;
    } else {
        index.retiring_visuals.push_back(snapshot.clone());
    }
}

fn new_node(event: On<Add<EmbeddedNodeIndex>>, mut transfers: ResMut<Transfers>) {
    // Bevy 在 SpawnScene 中先卸旧树。组件写入时 ChildOf 可能还不完整，在传播后再查。
    if !transfers.old.is_empty() && transfers.added.len() < NODES_PER_FRAME {
        transfers.added.push(event.entity);
    }
}

fn reattach(world: &mut World) {
    if world.resource::<Transfers>().old.is_empty() { return; }
    let mut batch = std::mem::take(&mut *world.resource_mut::<Transfers>());
    let (mut nodes, mut bytes) = (NODES_PER_FRAME, BYTES_PER_FRAME);
    for node in batch.added {
        let Some(key) = address(world, node, &mut nodes) else { continue; };
        let Some(previous) = batch.old.get(&key) else { continue; };
        let Some(entities) = ordered_primitives(world, node, previous.primitives) else { continue; };
        if !same_surface(world, previous, node, &entities, &mut bytes) { continue; }
        let mut marker = batch.old.remove(&key).unwrap();
        // 所有原图元都通过后才整组换画面。原文件、外链、实例、姿态仍由原任务再次核验。
        marker.primitive = entities[0];
        marker.entry.entity = node;
        marker.source_mesh.rechecking = true;
        for (entity, part) in entities.into_iter().zip(marker.visual.as_ref().unwrap().parts.iter()) {
            world.entity_mut(entity).insert((Mesh3d(part.displayed.clone()), part.bounds));
        }
        world.entity_mut(node).insert(marker);
    }
    for (_, marker) in batch.old {
        marker.visual.as_ref().unwrap().release(&mut world.resource_mut::<MeshAssetVersions>());
        if Arc::strong_count(&marker.source_mesh.meshes) == 1 {
            world.resource_mut::<DisplayedIndex>().retiring_sources.push_back(marker.source_mesh);
        }
        world.resource_mut::<AuthoringRetirement>().push((marker.entry, marker.source));
    }
}

fn address(world: &World, node: Entity, nodes: &mut usize) -> Option<(Entity, usize)> {
    let index = world.get::<EmbeddedNodeIndex>(node)?.0;
    let mut cursor = node;
    while *nodes > 0 {
        *nodes -= 1;
        cursor = world.get::<ChildOf>(cursor)?.parent();
        if world.get::<Disabled>(cursor).is_some() { return None; }
        if world.get::<WorldInstance>(cursor).is_some() { return Some((cursor, index)); }
    }
    None
}

// Children 的挂接顺序不是 glTF 图元号。整组先按源索引对齐，不能只采用首个匹配项。
fn ordered_primitives(world: &World, node: Entity, count: usize) -> Option<Vec<Entity>> {
    let children = world.get::<Children>(node)?;
    if children.len() != count { return None; }
    let mut result = vec![Entity::PLACEHOLDER; count];
    for child in children.iter() {
        let slot = result.get_mut(world.get::<EmbeddedPrimitive>(child)?.index)?;
        if *slot != Entity::PLACEHOLDER || world.get::<ChildOf>(child)?.parent() != node { return None; }
        *slot = child;
    }
    Some(result)
}

fn same_surface(world: &World, previous: &SceneDisplayedMesh, node: Entity, entities: &[Entity], budget: &mut usize) -> bool {
    let entry = &previous.entry;
    let Some(visual) = &previous.visual else { return false; };
    let Some(session) = current_entry_session(world, entry) else { return false; };
    let Some(root) = world.get::<feathrise_scene::ScenePlacementInstance>(entry.root) else { return false; };
    let Some(index) = world.get_resource::<PlacementInstanceIndex>() else { return false; };
    let crate::ui::scene_context_menu::SceneObjectKey::Placement { id, .. } = &entry.object.key else { return false; };
    if session.successful_save_sequence != previous.saved || world.get_entity(entry.entity).is_ok()
        || !root.is_active() || !root.asset_target().is_scene0()
        || world.get::<Disabled>(node).is_some() || index.root_revision(entry.root).is_none()
        || outer_activity_revision(index, world, entry.root).is_none()
        || world.get::<WorldInstance>(entry.root).is_none_or(|v| **v != visual.instance)
        || !world.resource::<WorldInstanceSpawner>().instance_is_ready(visual.instance)
        || world.get::<WorldAssetRoot>(entry.root).is_none_or(|v| v.0.id() != visual.asset)
        || root.id() != id || root.scene_id() != &entry.object.scene_id || root.asset_path() != entry.source.path
        || world.get::<GlobalTransform>(node).is_none_or(|pose| pose.to_matrix() != entry.world)
        || !super::super::source_ownership::matches_surface(world, root.scene_id(), root.asset_path(), &entry.edits, entry.root)
        || world.get::<SceneDisplayedMesh>(node).is_some()
    { return false; }
    let tick = world.get_resource_ref::<Assets<Mesh>>().unwrap().last_changed();
    world.resource::<MeshAssetVersions>().caught_up(tick) && entities.len() == visual.parts.len()
        && visual.parts.iter().enumerate().all(|(index, part)| previous.source_mesh.meshes.get(&index)
            .is_some_and(|source| part.matches(world, entities[index], index, source, budget)))
}

#[cfg(test)]
#[test]
fn handoff_maps_by_source_index_and_refuses_duplicate_or_missing_primitives() {
    let mut world = World::new();
    let node = world.spawn_empty().id();
    let [b, a] = [1, 0].map(|index| world.spawn((ChildOf(node),
        EmbeddedPrimitive { index, material: None, inverted: false })).id());
    assert_eq!(ordered_primitives(&world, node, 2).unwrap(), [a, b]);
    assert!(ordered_primitives(&world, node, 3).is_none());
    world.get_mut::<EmbeddedPrimitive>(b).unwrap().index = 0;
    assert!(ordered_primitives(&world, node, 2).is_none());
}

#[cfg(test)]
#[test]
fn visual_handoff_needs_the_same_primitive_full_geometry_and_live_versions() {
    use bevy::asset::{AssetApp, AssetEventSystems};
    use crate::viewport::placement_move::interaction_tests as fixture;
    let (mut app, _, _) = fixture::app();
    app.insert_resource(feathrise_editor_mesh_projection::test_glb::operations())
        .init_asset::<Mesh>().init_resource::<MeshAssetVersions>()
        .add_systems(PostUpdate, mesh_asset_versions::before_flush.before(AssetEventSystems))
        .add_systems(PostUpdate, mesh_asset_versions::collect.after(AssetEventSystems));
    let [source, baseline, displayed] = [(); 3].map(|_| app.world_mut().resource_mut::<Assets<Mesh>>().add(Cuboid::default()));
    let entity = app.world_mut().spawn((Mesh3d(source.clone()), Transform::IDENTITY,
        EmbeddedPrimitive { index: 1, material: Some(2), inverted: false })).id();
    for mesh in [&source, &baseline, &displayed] { app.world_mut().resource_mut::<MeshAssetVersions>().watch(mesh.id()); }
    app.update();
    let versions = app.world().resource::<MeshAssetVersions>().content_pair(baseline.id(), displayed.id()).unwrap();
    let part = Part { bounds: default(), baseline, displayed, versions, surface: surface(app.world(), entity, 1).unwrap() };
    let matches = |app: &App, mut budget| part.matches(app.world(), entity, 1, &source, &mut budget);
    assert!(matches(&app, BYTES_PER_FRAME));
    assert!(!matches(&app, 1), "预算不够不能只交接半个图元");
    app.world_mut().get_mut::<EmbeddedPrimitive>(entity).unwrap().material = Some(3);
    assert!(!matches(&app, BYTES_PER_FRAME));
    app.world_mut().get_mut::<EmbeddedPrimitive>(entity).unwrap().material = Some(2);
    app.world_mut().get_mut::<EmbeddedPrimitive>(entity).unwrap().inverted = true;
    assert!(!matches(&app, BYTES_PER_FRAME));
    app.world_mut().get_mut::<EmbeddedPrimitive>(entity).unwrap().inverted = false;
    // 只改原件末端顶点，保持句柄、图元身份及草稿不变。
    let mut meshes = app.world_mut().resource_mut::<Assets<Mesh>>();
    let mut original = meshes.get_mut(&source).unwrap();
    let Some(bevy::mesh::VertexAttributeValues::Float32x3(data)) =
        original.attribute_mut(Mesh::ATTRIBUTE_POSITION) else { panic!() };
    data.last_mut().unwrap()[0] += 1.0;
    drop(original); // 先释放图元写入，再让资产事件进入下一帧。
    app.update();
    assert!(part.current(app.world().resource::<MeshAssetVersions>()));
    assert!(!matches(&app, BYTES_PER_FRAME));
    app.world_mut().resource_mut::<Assets<Mesh>>().get_mut(&part.displayed).unwrap();
    app.update();
    let mut versions = app.world_mut().resource_mut::<MeshAssetVersions>();
    assert!(!part.current(&versions));
    part.release(&mut versions);
    for mesh in [&part.baseline, &part.displayed] { assert!(versions.pair(mesh.id(), mesh.id()).is_none()); }
    assert!(versions.pair(source.id(), source.id()).is_some());
    versions.unwatch(source.id());
}

#[cfg(feature = "validation")]
impl SceneProjection {
    /// 临时画面不算重载完成。等待所有真实新节点结束原有的后台复核。
    pub(crate) fn validation_reload_ready(&self, world: &World, nodes: &[Entity], path: &str) -> bool {
        if [&self.job, &self.retiring, &self.background_job, &self.background_retiring].into_iter()
            .flatten().any(|job| job.entry.source.path == path) { return false; }
        nodes.iter().all(|&node| {
            let Some(marker) = world.get::<SceneDisplayedMesh>(node) else { return false; };
            let entry = &marker.entry;
            entry.entity == node && entry.source.path == path && current_entry_session(world, entry).is_some()
                && entry.edits.version(path).is_some_and(|d| d.content_hash == marker.source.hash())
                && displayed_marker(world, entry).is_some()
                && matches!(source_proof_current(world, Some(&marker.source_mesh)), Ok(true))
        })
    }
}
