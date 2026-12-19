//! 节点几何历史分帧准备图元组，保留原节点、材质、动画和骨架实体。

use super::*;
use super::candidate_asset::{self, MeshCandidateAsset, PreparedMeshAsset};
use super::instance_transition::InstanceTransition;
#[cfg(test)]
use super::instance_transition::rebind_morph;
use feathrise_editor_animation_model::{
    media::{AssetPreviewContent, AssetPreviewModelBounds, AssetPreviewModelTarget,
        AssetPreviewPhase, DisplayedModelDocument},
    resources::MeshGeometryTransition,
    types::EmbeddedNodeIndex,
};
use bevy::{asset::AssetEvent, ecs::{change_detection::Ref, entity_disabling::Disabled, message::Messages},
    gltf::{Gltf, GltfAssetLabel}, mesh::morph::MorphWeights,
    world_serialization::{InstanceId, WorldAsset, WorldAssetRoot, WorldInstance, WorldInstanceSpawner}};
use crate::ui::scene_source_glb::{HAS_WORLD_INSTANCE_MAPPING, HierarchyWatch, ModelHierarchyTicket,
    authored_scene_node, begin_model_hierarchy_watch, end_model_hierarchy_watch, mapped_instance_entity};

/// 普通历史只比较目标节点。热重载后的来源重验还要对照完整 Scene0 的实例父链。
pub(super) enum PreparedBefore {
    Node(MeshCandidateAsset),
    Scene(Vec<u8>),
}

pub(super) type Prepared = (PreparedBefore, PreparedMeshAsset, Option<PreparedMeshAsset>);

pub(super) struct History {
    transition: MeshGeometryTransition,
    node_entity: Entity,
    task: Option<(Task<Result<Prepared, String>>, Arc<AtomicBool>)>,
    before_asset: Option<MeshCandidateAsset>,
    full: Option<MeshCandidateAsset>,
    static_asset: Option<MeshCandidateAsset>,
    bounds: Vec<Aabb>,
    instance: InstanceTransition,
    static_view: bool,
    was_active: bool,
    published: bool,
    failed: bool,
    old_visible: Option<Visible>,
    old_baseline: Option<Visible>,
    recovery: Option<RecoveryWatch>,
}

impl History {
    /// 任一组未上传完整前，禁止绑定实例或把部分结果拿去做版本比较。
    fn upload_step(&mut self, world: &mut World) -> Result<bool, String> {
        for asset in [&mut self.before_asset, &mut self.full, &mut self.static_asset].into_iter().flatten() {
            if !asset.upload_step(world)? { return Ok(false); }
        }
        Ok(true)
    }
}

/// 失败后继续监听这三个来源句柄，等待其内容换代后再做同一份完整校验。
pub(super) struct RecoverySource {
    scene: Handle<WorldAsset>,
    version: mesh_asset_versions::MeshVersions,
    scene_content: u64,
    gltf: Handle<Gltf>,
    scene_gltf: Handle<Gltf>,
    gltf_version: mesh_asset_versions::MeshVersions,
    instance: InstanceId,
}

impl RecoverySource {
    fn can_retry(&self, world: &World, scene: &Handle<WorldAsset>, gltf: &Handle<Gltf>,
        scene_gltf: &Handle<Gltf>, instance: InstanceId) -> bool {
        if self.scene != *scene || self.gltf != *gltf || self.scene_gltf != *scene_gltf
            || self.instance != instance { return true; }
        // 积压、无关资源和依赖加载通知都可能改变收口状态，只有目标内容换代才唤醒失败票据。
        settled_assets::<WorldAsset>(world).and_then(|(_, versions)| versions.content_pair(scene.id(), scene.id()))
            .is_some_and(|current| current.original != self.scene_content)
            || settled_assets::<Gltf>(world).and_then(|(_, versions)| versions.content_pair(gltf.id(), scene_gltf.id()))
                .is_some_and(|current| current.original != self.gltf_version.original
                    || current.candidate != self.gltf_version.candidate)
    }

    fn unwatch(self, world: &mut World) {
        world.resource_mut::<mesh_asset_versions::WorldAssetVersions>().unwatch(self.scene.id());
        let mut gltf_versions = world.resource_mut::<mesh_asset_versions::GltfAssetVersions>();
        gltf_versions.unwatch(self.gltf.id());
        gltf_versions.unwatch(self.scene_gltf.id());
    }
}

fn settled_assets<A: Asset>(world: &World) -> Option<(Ref<'_, Assets<A>>, &mesh_asset_versions::AssetVersions<A>)> {
    let assets = world.get_resource_ref::<Assets<A>>()?;
    let versions = world.get_resource::<mesh_asset_versions::AssetVersions<A>>()?;
    let events = world.get_resource::<Messages<AssetEvent<A>>>()?;
    versions.caught_up_notified(assets.last_changed(), events).then_some((assets, versions))
}

/// 同字节重载后的来源重新认领：实例及 WorldAsset 代次与完整父链分别受保护。
struct RecoveryWatch {
    source: RecoverySource,
    hierarchy: ModelHierarchyTicket,
    next_ancestor: Option<Entity>,
    source_node: Entity,
    mapped_node: Entity,
    source_child: usize,
    source_primitive: Option<(Entity, Entity)>,
    source_complete: bool,
    before_scene: Option<RecoveryBeforeScene>,
}

/// 冻结作者 before 的 Scene0，逐级比较受影响节点及其来源父链。
struct RecoveryBeforeScene {
    scene: Handle<WorldAsset>,
    version: Option<mesh_asset_versions::MeshVersions>,
    cursor: Option<(Entity, Entity)>,
    reference_node: Option<Entity>,
    reference_child: usize,
    reference_primitive: Option<Entity>,
    primitive_complete: bool,
    primitive_compared: bool,
    morph_offset: usize,
    complete: bool,
}

impl RecoveryWatch {
    fn source_status(&self, world: &World, root: Entity) -> Readiness {
        let source = &self.source;
        if !world.get_resource::<HierarchyWatch>().is_some_and(|watch| watch.model_history_current(self.hierarchy))
            || !world.get::<WorldAssetRoot>(root).is_some_and(|asset| asset.0 == source.scene)
            || !world.get::<WorldInstance>(root).is_some_and(|instance| **instance == source.instance)
            || !world.get_resource::<WorldInstanceSpawner>().is_some_and(|spawner| spawner.instance_is_ready(source.instance)) {
            return Readiness::Changed;
        }
        // 两类资源分别判定，不能让一类尚未收口掩盖另一类已经证实的换代。
        let gltf_status = (|| {
            let Some((gltfs, versions)) = settled_assets::<Gltf>(world) else { return Readiness::Waiting; };
            if !gltfs.contains(source.gltf.id())
                || !gltfs.get(&source.scene_gltf).is_some_and(|gltf| gltf.scenes.first() == Some(&source.scene))
                || versions.content_pair(source.gltf.id(), source.scene_gltf.id()) != Some(source.gltf_version) {
                return Readiness::Changed;
            }
            Readiness::Ready
        })();
        let scene_status = (|| {
            let Some((assets, versions)) = settled_assets::<WorldAsset>(world) else { return Readiness::Waiting; };
            if !assets.contains(source.scene.id()) || versions.pair(source.scene.id(), source.scene.id()) != Some(source.version) {
                return Readiness::Changed;
            }
            if let Some(before) = &self.before_scene && let Some(version) = before.version
                && (!assets.contains(before.scene.id()) || versions.pair(before.scene.id(), before.scene.id()) != Some(version)) {
                return Readiness::Changed;
            }
            Readiness::Ready
        })();
        if gltf_status == Readiness::Changed || scene_status == Readiness::Changed { return Readiness::Changed; }
        if gltf_status == Readiness::Waiting || scene_status == Readiness::Waiting { return Readiness::Waiting; }
        let spawner = world.resource::<WorldInstanceSpawner>();
        if mapped_instance_entity(spawner, source.scene.id(), source.instance, self.source_node) != Some(self.mapped_node)
            || self.source_primitive.is_some_and(|(entity, actual)|
                mapped_instance_entity(spawner, source.scene.id(), source.instance, entity) != Some(actual)) {
            return Readiness::Changed;
        }
        Readiness::Ready
    }

    fn status(&self, world: &World, root: Entity) -> Readiness {
        let state = self.source_status(world, root);
        if state != Readiness::Ready { return state; }
        if !self.source_complete { return Readiness::Waiting; }
        if self.next_ancestor.is_some() { Readiness::Waiting } else { Readiness::Ready }
    }

    fn advance_ancestors(&mut self, world: &mut World, root: Entity, budget: usize) -> Result<(), String> {
        for _ in 0..budget {
            let Some(entity) = self.next_ancestor else { break; };
            if world.get_entity(entity).is_err() || world.get::<Disabled>(entity).is_some() {
                return Err("原节点的父链已失效".into());
            }
            let parent = if entity == root { None } else {
                Some(world.get::<ChildOf>(entity).ok_or("原节点已脱离模型根")?.parent())
            };
            if !world.resource_mut::<HierarchyWatch>().watch_model_ancestor(self.hierarchy, entity) {
                return Err("原节点父链已换代或存在循环".into());
            }
            self.next_ancestor = parent;
        }
        Ok(())
    }

    /// 只沿源节点的真实 Children 按预算取图元，再用实例映射查实际实体。
    fn advance_source(&mut self, world: &World, budget: usize) -> Result<(), String> {
        if self.source_complete { return Ok(()); }
        let assets = world.resource::<Assets<WorldAsset>>();
        let source = &assets.get(&self.source.scene).expect("来源收口已核对 Scene0").world;
        let children = source.get::<Children>(self.source_node);
        let spawner = world.get_resource::<WorldInstanceSpawner>().ok_or("模型实例目录已失效")?;
        for _ in 0..budget {
            let Some(child) = children.and_then(|children| children.get(self.source_child)).copied() else {
                if self.source_primitive.is_none() { return Err("源节点没有可重验的单个图元".into()); }
                self.source_complete = true;
                return Ok(());
            };
            self.source_child += 1;
            let Some(primitive) = source.get::<EmbeddedPrimitive>(child) else { continue; };
            if primitive.index != 0 || source.get::<Mesh3d>(child).is_none() || self.source_primitive.is_some() {
                return Err("当前来源尚未取得多图元的完整重验证明".into());
            }
            let actual = mapped_instance_entity(spawner, self.source.scene.id(), self.source.instance, child)
                .ok_or("原图元不属于当前 GLB 实例")?;
            self.source_primitive = Some((child, actual));
        }
        Ok(())
    }

    /// 事件收口只能证明之后未变；还须把实际来源与独立加载的作者 before 对照。
    fn advance_before(&mut self, world: &mut World, asset: &MeshCandidateAsset,
        node: usize, root: Entity, budget: usize) -> Result<bool, String> {
        if self.before_scene.is_none() {
            let scene = asset.scene(world.resource::<AssetServer>()).map_err(str::to_owned)?;
            world.resource_mut::<mesh_asset_versions::WorldAssetVersions>().watch(scene.id());
            self.before_scene = Some(RecoveryBeforeScene {
                scene, version: None, cursor: None, reference_node: None, reference_child: 0,
                reference_primitive: None, primitive_complete: false, primitive_compared: false,
                morph_offset: 0, complete: false,
            });
            return Ok(false);
        }
        let before = self.before_scene.as_mut().expect("已登记作者来源");
        let assets = world.get_resource_ref::<Assets<WorldAsset>>().ok_or("场景资产目录已失效")?;
        let versions = world.get_resource::<mesh_asset_versions::WorldAssetVersions>().ok_or("场景版本目录已失效")?;
        let messages = world.get_resource::<Messages<AssetEvent<WorldAsset>>>().ok_or("场景资产事件已失效")?;
        if !world.resource::<AssetServer>().is_loaded_with_dependencies(before.scene.id())
            || !versions.caught_up_notified(assets.last_changed(), messages) { return Ok(false); }
        let Some(version) = versions.pair(before.scene.id(), before.scene.id()) else { return Ok(false); };
        if before.version.is_some_and(|old| old != version) { return Err("作者来源场景在比较期间变化".into()); }
        let Some(reference) = assets.get(&before.scene) else { return Ok(false); };
        let source = &assets.get(&self.source.scene).ok_or("源 Scene0 已失效")?.world;
        if before.version.is_none() {
            let reference_node = authored_scene_node(reference, node)
                .ok_or("作者来源缺少唯一的原节点")?;
            before.version = Some(version);
            before.cursor = Some((self.source_node, reference_node));
            before.reference_node = Some(reference_node);
        }
        if before.complete { return Ok(true); }
        let reference = &reference.world;
        let spawner = world.resource::<WorldInstanceSpawner>();
        let reference_node = before.reference_node.expect("已登记作者节点");
        if !before.primitive_complete {
            let children = reference.get::<Children>(reference_node);
            for _ in 0..budget {
                let Some(child) = children.and_then(|children| children.get(before.reference_child)).copied() else {
                    if before.reference_primitive.is_none() { return Err("作者来源缺少单个原图元".into()); }
                    before.primitive_complete = true;
                    break;
                };
                before.reference_child += 1;
                let Some(primitive) = reference.get::<EmbeddedPrimitive>(child) else { continue; };
                if primitive.index != 0 || reference.get::<Mesh3d>(child).is_none() || before.reference_primitive.is_some() {
                    return Err("作者来源尚未取得多图元的完整重验证明".into());
                }
                before.reference_primitive = Some(child);
            }
            return Ok(false);
        }
        if !before.primitive_compared {
            let (actual, live) = self.source_primitive.expect("已登记实际来源图元");
            let expected = before.reference_primitive.expect("已登记作者来源图元");
            let actual_marker = source.get::<EmbeddedPrimitive>(actual).ok_or("实际来源图元已失效")?;
            let expected_marker = reference.get::<EmbeddedPrimitive>(expected).ok_or("作者来源图元已失效")?;
            if actual_marker.index != expected_marker.index || actual_marker.material != expected_marker.material
                || actual_marker.inverted != expected_marker.inverted
                || source.get::<Transform>(actual) != reference.get::<Transform>(expected)
                || source.get::<Visibility>(actual) != reference.get::<Visibility>(expected) {
                return Err("实际来源图元与作者基线不同，已保留草稿".into());
            }
            let live_marker = world.get::<EmbeddedPrimitive>(live).ok_or("实例原图元身份已失效")?;
            if live_marker.index != actual_marker.index || live_marker.material != actual_marker.material
                || live_marker.inverted != actual_marker.inverted
                || source.get::<Mesh3d>(actual).map(|mesh| mesh.0.id())
                    != world.get::<Mesh3d>(live).map(|mesh| mesh.0.id()) {
                return Err("实际图元与实例来源不一致，已保留草稿".into());
            }
            if source.get::<SkinnedMesh>(actual).is_some() || reference.get::<SkinnedMesh>(expected).is_some()
                || world.get::<SkinnedMesh>(live).is_some() {
                return Err("蒙皮实例尚需骨架来源证明，已保留草稿".into());
            }
            let mesh = world.get::<Mesh3d>(live).and_then(|mesh| world.get_resource::<Assets<Mesh>>()?.get(&mesh.0))
                .ok_or("原图元网格尚未就绪")?;
            if mesh.attribute(Mesh::ATTRIBUTE_JOINT_INDEX).is_some() || mesh.attribute(Mesh::ATTRIBUTE_JOINT_WEIGHT).is_some() {
                return Err("蒙皮实例尚需骨架来源证明，已保留草稿".into());
            }
            match (source.get::<MeshMorphWeights>(actual), reference.get::<MeshMorphWeights>(expected),
                world.get::<MeshMorphWeights>(live)) {
                (None, None, None) => {}
                (Some(MeshMorphWeights::Reference(actual)), Some(MeshMorphWeights::Reference(expected)),
                    Some(MeshMorphWeights::Reference(live)))
                    if *actual == self.source_node && *expected == reference_node && *live == self.mapped_node => {}
                _ => return Err("实际图元形态绑定与作者基线不同，已保留草稿".into()),
            }
            before.morph_offset = 0;
            before.primitive_compared = true;
            return Ok(false);
        }
        let mut remaining = budget;
        while remaining > 0 {
            let Some((actual, expected)) = before.cursor else {
                before.complete = true;
                return Ok(true);
            };
            remaining -= 1;
            let actual_index = source.get::<EmbeddedNodeIndex>(actual).map(|value| value.0);
            let expected_index = reference.get::<EmbeddedNodeIndex>(expected).map(|value| value.0);
            if actual_index != expected_index || source.get::<Transform>(actual) != reference.get::<Transform>(expected)
                || source.get::<Visibility>(actual) != reference.get::<Visibility>(expected) {
                return Err("实际来源节点与作者基线不同，已保留草稿".into());
            }
            let actual_weights = source.get::<MorphWeights>(actual).map(MorphWeights::weights);
            let expected_weights = reference.get::<MorphWeights>(expected).map(MorphWeights::weights);
            if actual_weights.is_some() != expected_weights.is_some() {
                return Err("实际来源形态与作者基线不同，已保留草稿".into());
            }
            if let (Some(actual_weights), Some(expected_weights)) = (actual_weights, expected_weights) {
                if actual_weights.len() != expected_weights.len() { return Err("实际来源形态与作者基线不同，已保留草稿".into()); }
                let end = before.morph_offset.saturating_add(remaining).min(actual_weights.len());
                if actual_weights[before.morph_offset..end] != expected_weights[before.morph_offset..end] {
                    return Err("实际来源形态与作者基线不同，已保留草稿".into());
                }
                remaining -= end - before.morph_offset;
                before.morph_offset = end;
                if end != actual_weights.len() { return Ok(false); }
            }
            before.morph_offset = 0;
            let actual_parent = source.get::<ChildOf>(actual).map(ChildOf::parent);
            let expected_parent = reference.get::<ChildOf>(expected).map(ChildOf::parent);
            let mapped = mapped_instance_entity(spawner, self.source.scene.id(), self.source.instance, actual)
                .ok_or("原节点不属于当前 GLB 实例")?;
            let mapped_parent = match actual_parent {
                Some(parent) => mapped_instance_entity(spawner, self.source.scene.id(), self.source.instance, parent)
                    .ok_or("原节点父级不属于当前 GLB 实例")?,
                None => root,
            };
            if world.get::<ChildOf>(mapped).map(ChildOf::parent) != Some(mapped_parent) {
                return Err("原节点父链与当前 GLB 实例不一致".into());
            }
            before.cursor = match (actual_parent, expected_parent) {
                (Some(actual), Some(expected)) => Some((actual, expected)),
                (None, None) => None,
                _ => return Err("实际来源父链与作者基线不同，已保留草稿".into()),
            };
        }
        Ok(false)
    }
}

fn same_transition(a: &MeshGeometryTransition, b: &MeshGeometryTransition) -> bool {
    a.source == b.source && a.node == b.node && a.entity == b.entity && a.tab == b.tab
        && a.root == b.root && a.generation == b.generation
        && Arc::ptr_eq(&a.before, &b.before) && Arc::ptr_eq(&a.after, &b.after)
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Readiness { Ready, Waiting, Changed }

/// 文件比较完成后只认领真实 Scene0 和本会话的节点；原画面仍无效，直到 Mesh 比较完成。
fn begin_revalidation(world: &mut World, surface: &mut SurfaceProjection) -> Option<(MeshGeometryTransition, RecoveryWatch)> {
    if !surface.quiescent() { return None; }
    let (transition, scene, instance, tick, gltf, scene_gltf, gltf_tick, source_node) = {
        let editor = world.get_resource::<AnimationEditorState>()?;
        if editor.mesh_geometry_transition.is_some() { return None; }
        let source = editor.active.as_ref()?;
        let session = editor.sessions.get(source)?;
        let pending = session.mesh_visual_revalidation.as_ref()?;
        if session.source_changed || session.mesh_visual_conflict || session.cursor != pending.cursor
            || !Arc::ptr_eq(&session.document, &pending.after) { return None; }
        let host = world.get_resource::<feathrise_editor_animation_model::host::AnimationHost>()?;
        let workspace = world.get_resource::<feathrise_editor_animation_model::media::AssetPreviewWorkspace>()?;
        let (tab, path) = workspace.model_tool_target(host.tab)?;
        if host.project_identity.as_ref() != Some(&pending.project) || !host.open || host.closing || host.switching_scene
            || tab != pending.target.tab || host.asset_root().join(path) != *source { return None; }
        let preview = world.get_resource::<AssetPreviewState>()?;
        if preview.selected_tab != Some(tab) || preview.selected_path.as_deref() != Some(path)
            || preview.is_embedded() || preview.external_preview.is_some() { return None; }
        if !HAS_WORLD_INSTANCE_MAPPING {
            world.resource_mut::<AssetPreviewState>().status = "当前版本尚不能核验模型实例来源，已保留未保存草稿".into();
            return None;
        }
        if !preview.model_document_visible() { return None; }
        let (model, root) = preview.modeling_base()?;
        if model.target != AssetPreviewModelTarget::Scene0 || !model.scene_ready || model.scene_mesh_count != 1
            || preview.bounds_scan.is_some() { return None; }
        let node = model.scene_nodes.get(&pending.node)?.entity;
        if world.get::<EmbeddedNodeIndex>(node).is_none_or(|index| index.0 != pending.node) { return None; }
        let scene = match &preview.content {
            AssetPreviewContent::Model { handle, phase: AssetPreviewPhase::Ready, .. } => handle.clone(),
            _ => return None,
        };
        let server = world.get_resource::<AssetServer>()?;
        let gltf: Handle<Gltf> = server.load(path.to_owned());
        let scene_gltf = model.catalog.gltf.clone();
        // 同句柄 Scene0 可在原根上换树，预览代次与节点都会更新。认领以原根和已冻结 Scene0 为准，
        // 再用当前实例映射、父链和作者 before 比较确认新节点，旧代次只约束已开始的事务。
        let same_scene_root = root == pending.target.root && pending.scene.as_ref() == Some(&scene);
        let reloaded_source = if pending.source_was_clean {
            let source_scene: Handle<WorldAsset> = server.load(GltfAssetLabel::Scene(0).from_asset(path.to_owned()));
            model.catalog.gltf == gltf && scene == source_scene
        } else { false };
        if !same_scene_root && !reloaded_source || !server.is_loaded_with_dependencies(scene.id())
            || !server.is_loaded_with_dependencies(gltf.id()) || !server.is_loaded_with_dependencies(scene_gltf.id()) { return None; }
        if world.get::<WorldAssetRoot>(root).is_none_or(|asset| asset.0 != scene) { return None; }
        let instance = **world.get::<WorldInstance>(root)?;
        if !world.get_resource::<WorldInstanceSpawner>()?.instance_is_ready(instance) { return None; }
        let (assets, _) = settled_assets::<WorldAsset>(world)?;
        let (gltfs, _) = settled_assets::<Gltf>(world)?;
        if surface.failed_document.as_ref().filter(|failed| failed.root == Some(root) && Arc::ptr_eq(&failed.document, &pending.after))
            .and_then(|failed| failed.recovery.as_ref())
            .is_some_and(|failed| !failed.can_retry(world, &scene, &gltf, &scene_gltf, instance)) { return None; }
        let source_node = authored_scene_node(assets.get(&scene)?, pending.node)?;
        if !gltfs.contains(gltf.id()) || !gltfs.get(&scene_gltf).is_some_and(|source| source.scenes.first() == Some(&scene)) {
            return None;
        }
        (MeshGeometryTransition { source: source.clone(), before: pending.before.clone(), after: pending.after.clone(),
            node: pending.node, entity: Some(node), tab: Some(tab), root: Some(root), generation: Some(model.generation) },
            scene, instance, assets.last_changed(), gltf, scene_gltf, gltfs.last_changed(), source_node)
    };
    if mapped_instance_entity(world.resource::<WorldInstanceSpawner>(), scene.id(), instance, source_node) != transition.entity {
        if let Some(mut preview) = world.get_resource_mut::<AssetPreviewState>() {
            preview.status = "原节点不属于当前 GLB 实例，已保留未保存草稿".into();
        }
        return None;
    }
    let version = world.resource_mut::<mesh_asset_versions::WorldAssetVersions>().watch_caught_up(scene.id(), tick)?;
    let scene_content = world.resource::<mesh_asset_versions::WorldAssetVersions>().content_pair(scene.id(), scene.id())
        .expect("刚登记的 Scene0 必须有内容代次").original;
    if world.resource_mut::<mesh_asset_versions::GltfAssetVersions>().watch_caught_up(gltf.id(), gltf_tick).is_none() {
        world.resource_mut::<mesh_asset_versions::WorldAssetVersions>().unwatch(scene.id());
        return None;
    }
    if world.resource_mut::<mesh_asset_versions::GltfAssetVersions>().watch_caught_up(scene_gltf.id(), gltf_tick).is_none() {
        world.resource_mut::<mesh_asset_versions::GltfAssetVersions>().unwatch(gltf.id());
        world.resource_mut::<mesh_asset_versions::WorldAssetVersions>().unwatch(scene.id());
        return None;
    }
    let gltf_version = world.resource::<mesh_asset_versions::GltfAssetVersions>()
        .content_pair(gltf.id(), scene_gltf.id()).expect("刚登记的 GLTF 必须有内容代次");
    let source = RecoverySource { scene, version, scene_content, gltf, scene_gltf, gltf_version, instance };
    let Some(hierarchy) = begin_model_hierarchy_watch(world) else {
        source.unwatch(world);
        return None;
    };
    let watch = RecoveryWatch { source, hierarchy, next_ancestor: transition.entity,
        source_node, mapped_node: transition.entity.expect("已核对实例节点"), source_child: 0,
        source_primitive: None, source_complete: false, before_scene: None };
    clear_failure(world, surface);
    world.resource_mut::<AnimationEditorState>().mesh_geometry_transition = Some(transition.clone());
    Some((transition, watch))
}

/// 作者票据和明确的实例换代是失效；画布、节点目录和可见证明尚未齐全只是等待。
fn source_changed(world: &World, transition: &MeshGeometryTransition) -> bool {
    let Some(editor) = world.get_resource::<AnimationEditorState>() else { return false; };
    if editor.active.as_ref() != Some(&transition.source)
        || editor.mesh_geometry_transition.as_ref().is_none_or(|value| !same_transition(value, transition))
        || editor.sessions.get(&transition.source).is_some_and(|session|
            session.source_changed || !Arc::ptr_eq(&session.document, &transition.after))
    { return true; }
    if world.get_resource::<feathrise_editor_animation_model::media::AssetPreviewWorkspace>()
        .and_then(|workspace| workspace.model_document()).is_some_and(|(tab, _)|
            transition.tab.is_some_and(|expected| tab != expected)) { return true; }
    let Some(preview) = world.get_resource::<AssetPreviewState>() else { return false; };
    preview.selected_tab.is_some_and(|tab| transition.tab.is_some_and(|expected| tab != expected))
        || preview.scene_root().is_some_and(|root| transition.root.is_some_and(|expected| root != expected))
        || preview.model.as_ref().is_some_and(|model| transition.generation.is_some_and(|expected| model.generation != expected))
}

fn readiness(world: &World, history: &History) -> Readiness {
    let transition = &history.transition;
    if source_changed(world, transition) || transition.entity != Some(history.node_entity)
        || world.get_entity(history.node_entity).is_err() {
        return Readiness::Changed;
    }
    let Some(editor) = world.get_resource::<AnimationEditorState>() else { return Readiness::Waiting; };
    let Some(session) = editor.sessions.get(&transition.source) else { return Readiness::Waiting; };
    if session.source_changed || !Arc::ptr_eq(&session.document, &transition.after) { return Readiness::Changed; }
    let Some(preview) = world.get_resource::<AssetPreviewState>() else { return Readiness::Waiting; };
    if preview.selected_tab.is_none() { return Readiness::Waiting; }
    let Some(workspace) = world.get_resource::<feathrise_editor_animation_model::media::AssetPreviewWorkspace>()
        else { return Readiness::Waiting; };
    let Some(host) = world.get_resource::<feathrise_editor_animation_model::host::AnimationHost>()
        else { return Readiness::Waiting; };
    let Some((tab, path)) = workspace.model_tool_target(host.tab) else { return Readiness::Waiting; };
    if Some(tab) != transition.tab { return Readiness::Changed; }
    if !host.open || host.closing || host.switching_scene { return Readiness::Waiting; }
    if let Some(recovery) = &history.recovery {
        let Some(pending) = session.mesh_visual_revalidation.as_ref() else { return Readiness::Changed; };
        if session.mesh_visual_conflict || session.cursor != pending.cursor || pending.node != transition.node
            || pending.target.tab != tab || host.project_identity.as_ref() != Some(&pending.project)
            || host.asset_root().join(path) != transition.source
            || !Arc::ptr_eq(&pending.before, &transition.before) || !Arc::ptr_eq(&pending.after, &transition.after) {
            return Readiness::Changed;
        }
        let Some(root) = transition.root else { return Readiness::Changed; };
        match recovery.status(world, root) {
            Readiness::Ready => {}
            state => return state,
        }
        let Some(model) = preview.model.as_ref() else { return Readiness::Waiting; };
        if model.target != AssetPreviewModelTarget::Scene0 || !model.scene_ready || model.scene_mesh_count != 1
            || preview.bounds_scan.is_some() || !preview.model_document_visible()
            || !matches!(&preview.content, AssetPreviewContent::Model { handle, phase: AssetPreviewPhase::Ready, .. }
                if handle == &recovery.source.scene) { return Readiness::Waiting; }
        return if model.scene_nodes.get(&transition.node).is_some_and(|node| node.entity == history.node_entity)
            && world.get::<EmbeddedNodeIndex>(history.node_entity).is_some_and(|node| node.0 == transition.node)
        { Readiness::Ready } else { Readiness::Changed };
    }
    if preview.model.as_ref().and_then(|model| model.scene_nodes.get(&transition.node))
        .is_some_and(|node| node.entity != history.node_entity)
        || preview.displayed_document.as_ref().is_some_and(|displayed|
            displayed.valid && !Arc::ptr_eq(&displayed.document, &transition.before)) {
        return Readiness::Changed;
    }
    let Some(displayed) = preview.modeling_base_document(&transition.before) else { return Readiness::Waiting; };
    if displayed.root == transition.root.unwrap_or(Entity::PLACEHOLDER)
        && Some(displayed.generation) == transition.generation
        && preview.model.as_ref().and_then(|model| model.scene_nodes.get(&transition.node))
            .is_some_and(|node| node.entity == history.node_entity)
    { Readiness::Ready } else { Readiness::Changed }
}

fn release_ticket(world: &mut World, history: &History, error: Option<String>) {
    if let Some(mut editor) = world.get_resource_mut::<AnimationEditorState>()
        && editor.mesh_geometry_transition.as_ref().is_some_and(|value| same_transition(value, &history.transition))
    {
        editor.mesh_geometry_transition = None;
        if let Some(error) = error { editor.structure_feedback = Some(format!("网格画面未更新：{error}")); }
    }
}

fn clear_failure(world: &mut World, surface: &mut SurfaceProjection) {
    if let Some(source) = surface.failed_document.take().and_then(|failed| failed.recovery) { source.unwatch(world); }
}

fn record_failure(world: &mut World, surface: &mut SurfaceProjection, transition: &MeshGeometryTransition) {
    clear_failure(world, surface);
    surface.failed_document = Some(FailedVersion { document: transition.after.clone(),
        root: transition.root, generation: transition.generation, recovery: None });
}

fn fail(world: &mut World, surface: &mut SurfaceProjection, history: &mut History, error: String) {
    release_ticket(world, history, Some(error.clone()));
    record_failure(world, surface, &history.transition);
    if history.instance.conflicted() {
        // 真实原网格冲突不随作者 Undo 换 Arc 消失，完整草稿根也不能因此覆盖外部内容。
        if let Some(mut editor) = world.get_resource_mut::<AnimationEditorState>()
            && let Some(session) = editor.sessions.get_mut(&history.transition.source)
            && Arc::ptr_eq(&session.document, &history.transition.after) {
            session.mesh_visual_conflict = true;
        }
    }
    if history.instance.conflicted() && !history.instance.revealed() {
        // 尚未显示新候选时也可能已有旧候选；资产变化后必须归还实际原图元。
        restore_failed_view(world, surface, true);
    }
    if let Some(mut preview) = world.get_resource_mut::<AssetPreviewState>() {
        preview.status = format!("网格画面未更新：{error}");
    }
    history.failed = true;
}

fn fail_changed_source(world: &mut World, surface: &mut SurfaceProjection, history: &mut History) {
    fail(world, surface, history, "目标、来源或草稿版本已变化".into());
    if history.recovery.is_some() {
        // 真实新事件或新实例可再次取得来源票据；旧失败不能永久锁住同一根。
        clear_failure(world, surface);
    }
}

/// 来源尚在收口时撤回临时画面，保留已确认历史，待收口后重新证明。
fn defer_revalidation(world: &mut World, history: &mut History) {
    release_ticket(world, history, None);
    if let Some(mut preview) = world.get_resource_mut::<AssetPreviewState>()
        && let Some(displayed) = preview.displayed_document.as_mut()
        && Some(displayed.root) == history.transition.root
        && (Arc::ptr_eq(&displayed.document, &history.transition.before)
            || Arc::ptr_eq(&displayed.document, &history.transition.after)) {
        displayed.valid = false;
    }
    history.failed = true;
}

fn restore_failed_view(world: &mut World, surface: &mut SurfaceProjection, conflicted: bool) {
    if conflicted {
        // 显示实际原图元并撤销旧文档凭据；外部改写不能被当成已核对的草稿。
        show_original(world, surface);
        if let Some(mut preview) = world.get_resource_mut::<AssetPreviewState>() {
            if let Some(displayed) = preview.displayed_document.as_mut() { displayed.valid = false; }
            preview.status = "原图元已被其他操作改变，保留其当前内容并等待重新核验".into();
        }
    } else {
        show_rest(world, surface);
    }
}

/// 历史切换前两组的身份和显隐必须完整，否则不能隐藏其他所有者的画面。
fn old_candidates_owned(world: &World, surface: &SurfaceProjection, node: Entity) -> bool {
    [surface.slot.visible(), surface.baseline.as_ref()].into_iter().flatten()
        .all(|visible| visible.owns_surface(world) && visible.group().is_some_and(|group|
            world.get::<NodeSurfaceCandidate>(group).is_some_and(|marker| marker.node == node)
                && world.get::<Visibility>(group).is_some_and(|visibility|
                    paired_visibility_matches(world, group, *visibility))))
}

/// 每帧只推进一个有界阶段；任何资源错误都保留旧画面并释放历史票据。
pub(super) fn prepare(world: &mut World, surface: &mut SurfaceProjection) -> bool {
    if surface.failed_document.as_ref().and_then(|failed| failed.root)
        .is_some_and(|root| world.get_entity(root).is_err()) { clear_failure(world, surface); }
    if surface.history.is_none() {
        if let Some((transition, recovery)) = begin_revalidation(world, surface) {
            let node_entity = transition.entity.expect("重验已核对原节点");
            let instance = InstanceTransition::new(transition.node, node_entity);
            surface.history = Some(History { transition, node_entity, task: None, before_asset: None, full: None,
                static_asset: None, bounds: Vec::new(), instance, static_view: false, was_active: false,
                published: false, failed: false, old_visible: None, old_baseline: None, recovery: Some(recovery) });
        }
    }
    if surface.history.is_none() {
        let Some(transition) = world.get_resource::<AnimationEditorState>()
            .and_then(|editor| editor.mesh_geometry_transition.clone()) else { return false; };
        // 失败后撤销可能正好回到仍然可见的原文档，无需重新加载。
        if !source_changed(world, &transition) && world.get_resource::<AssetPreviewState>().is_some_and(|preview|
            preview.modeling_base_document(&transition.after).is_some_and(|displayed|
                preview.selected_tab == transition.tab && Some(displayed.root) == transition.root && Some(displayed.generation) == transition.generation
                    && preview.model.as_ref().and_then(|model| model.scene_nodes.get(&transition.node))
                        .is_some_and(|node| Some(node.entity) == transition.entity))) {
            let active = world.get_resource::<feathrise_editor_animation_model::media::AssetPreviewWorkspace>()
                .zip(world.get_resource::<feathrise_editor_animation_model::host::AnimationHost>())
                .is_some_and(|(workspace, host)| host.open && !host.closing && !host.switching_scene
                    && workspace.model_tool_target(host.tab).is_some_and(|(tab, _)| Some(tab) == transition.tab));
            if !active { return true; }
            let mut editor = world.resource_mut::<AnimationEditorState>();
            editor.mesh_geometry_transition = None;
            clear_failure(world, surface);
            return false;
        }
        if !source_changed(world, &transition) && (transition.entity.is_none() || transition.tab.is_none() || transition.root.is_none()
            || transition.generation.is_none()) {
            return true; // 没有启动票据时保留确认草稿，不能猜测后来出现的实例。
        }
        if !source_changed(world, &transition) && world.get_resource::<AssetPreviewState>().is_none_or(|preview|
            preview.model.as_ref().and_then(|model| model.scene_nodes.get(&transition.node)).is_none()
                && (preview.model.as_ref().is_none_or(|model| !model.scene_ready)
                    || preview.bounds_scan.is_some() || !preview.model_document_visible())) {
            return true; // 同一作者票据仍在，等待 Scene0 和分帧节点目录就绪。
        }
        let Some(node_entity) = world.get_resource::<AssetPreviewState>()
            .and_then(|preview| preview.model.as_ref())
            .and_then(|model| model.scene_nodes.get(&transition.node)).map(|node| node.entity) else {
            record_failure(world, surface, &transition);
            world.resource_mut::<AnimationEditorState>().mesh_geometry_transition = None;
            if let Some(mut preview) = world.get_resource_mut::<AssetPreviewState>() {
                preview.status = "网格画面未更新：原节点已失效".into();
            }
            return false;
        };
        if transition.entity != Some(node_entity) {
            record_failure(world, surface, &transition);
            world.resource_mut::<AnimationEditorState>().mesh_geometry_transition = None;
            if let Some(mut preview) = world.get_resource_mut::<AssetPreviewState>() {
                preview.status = "网格画面未更新：原节点实体已换代".into();
            }
            return false;
        }
        let was_active = surface.identity.as_ref().is_some_and(|identity|
            Arc::ptr_eq(&identity.document, &transition.before) && identity.node == transition.node
                && identity.entity == node_entity);
        let instance = InstanceTransition::new(transition.node, node_entity);
        surface.history = Some(History { transition, node_entity, task: None, before_asset: None, full: None,
            static_asset: None, bounds: Vec::new(), instance,
            static_view: false, was_active,
            published: false, failed: false, old_visible: None, old_baseline: None, recovery: None });
    }
    let mut history = surface.history.take().expect("几何历史已初始化");
    if !history.published && !history.failed && let Some(recovery) = history.recovery.as_mut()
        && (recovery.next_ancestor.is_some() || !recovery.source_complete) {
        let root = history.transition.root.expect("重验已核对模型根");
        // 资产暂时不可取时暂停父链和图元扫描，等真实资源事件收口再决定继续或换代。
        if recovery.source_status(world, root) == Readiness::Ready
            && let Err(error) = recovery.advance_ancestors(world, root, BUDGET)
                .and_then(|()| recovery.advance_source(world, BUDGET)) {
            fail(world, surface, &mut history, error);
        }
    }
    if !history.published && !history.failed {
        match readiness(world, &history) {
            Readiness::Ready => {}
            Readiness::Waiting => {
                // 已显示的候选仍须监听真实资产变化；未收口只等待，已证实变更按冲突回滚。
                if history.instance.revealed()
                    && let Err(error) = history.instance.assets_ready(world) {
                    fail(world, surface, &mut history, error);
                } else {
                    surface.history = Some(history);
                    return true;
                }
            }
            Readiness::Changed => fail_changed_source(world, surface, &mut history),
        }
    }
    if history.failed && history.instance.revealed() && !history.instance.rolled_back() {
        match history.instance.rollback(world, BUDGET) {
            Ok(()) => {},
            Err(error) => {
                if world.get_entity(history.node_entity).is_err() { history.instance.abandon_missing_node(); }
                else if let Some(base) = surface.base.as_ref()
                    && base.owns_group(world) && world.get::<Transform>(base.group) == Some(&Transform::IDENTITY)
                    && world.get::<Visibility>(base.group).is_some() {
                    // 只有原组仍归本事务且姿态未改时才能恢复隐藏，再继续有界回滚。
                    set_paired_visibility(world, base.group, Visibility::Hidden);
                } else if let Some(mut preview) = world.get_resource_mut::<AssetPreviewState>() {
                    preview.status = format!("原图元组已失效，保留完整候选画面：{error}");
                }
            }
        }
        surface.history = Some(history);
        return true;
    }
    if history.published || history.failed && !history.instance.revealed() {
        let done = cleanup(world, surface, &mut history);
        if !done { surface.history = Some(history); }
        else { surface.retired = Some(Retired { history: Some(history), ..default() }); }
        return true;
    }
    if surface.retired.is_some() || surface.slot.retiring() {
        surface.history = Some(history);
        return true;
    }
    // 手势和历史共用候选槽，先进入有界回收，再开始历史交接。
    if surface.slot.loading().is_some() {
        retire_loading(world, surface);
        surface.history = Some(history);
        return true;
    }
    if surface.base.as_ref().is_some_and(|base| base.node != history.node_entity) {
        show_original(world, surface);
        if surface.slot.visible().is_some() { retire_visible(world, surface); }
        else if surface.baseline.is_some() { retire_baseline(world, surface); }
        else if let Some(base) = surface.base.as_mut() && base.unwrap_step(world) {
            surface.retired = Some(Retired { base: surface.base.take(), identity: surface.identity.take(), ..default() });
        }
        surface.history = Some(history);
        return true;
    }
    if surface.base.is_none() {
        surface.base = NodeSurfaces::begin(world, history.node_entity);
        if surface.base.is_none() { fail(world, surface, &mut history, "原节点已失效".into()); }
        surface.history = Some(history);
        return true;
    }
    let wrapped = if let Some(recovery) = history.recovery.as_ref() {
        let expected = recovery.source_primitive.expect("已完成源图元扫描").1;
        surface.base.as_mut().unwrap().wrap_step_with(world, |world, child, wrap| {
            if child != expected { return Err("原图元不属于当前 GLB 实例".into()); }
            wrap(world)
        })
    } else { surface.base.as_mut().unwrap().wrap_step(world) };
    match wrapped {
        Ok(false) => { surface.history = Some(history); return true; }
        Err(error) => { fail(world, surface, &mut history, error); surface.history = Some(history); return true; }
        Ok(true) => {}
    }
    let base = surface.base.as_ref().unwrap();
    if history.recovery.is_some() && base.originals.len() != 1 {
        fail(world, surface, &mut history, "当前来源尚未取得多图元的完整重验证明".into());
        surface.history = Some(history);
        return true;
    }
    if history.task.is_none() && history.full.is_none() {
        let before = history.transition.before.clone();
        let document = history.transition.after.clone();
        let node = history.transition.node;
        let unskinned = base.requires_unskinned && history.was_active;
        history.static_view = unskinned;
        let recover_scene = history.recovery.is_some();
        let cancel = Arc::new(AtomicBool::new(false));
        let task_cancel = cancel.clone();
        let task = AsyncComputeTaskPool::get().spawn(async move {
            // 事件只能证明之后未改写。独立生成修改前的网格，避免拿当前画面当作自己的校验基线。
            let before = if recover_scene {
                PreparedBefore::Scene(draft_projection::check_self_contained(before.encode_self_contained_preview()?)?)
            } else {
                let snapshot = before.structure_snapshot()?;
                PreparedBefore::Node(candidate_asset::prepare(&snapshot, node, false, &task_cancel)?.asset)
            };
            let snapshot = document.structure_snapshot()?;
            let full = candidate_asset::prepare(&snapshot, node, false, &task_cancel)?;
            let base = unskinned.then(|| candidate_asset::prepare(&snapshot, node, true, &task_cancel)).transpose()?;
            Ok((before, full, base))
        });
        history.task = Some((task, cancel));
    }
    if let Some(result) = history.task.as_mut().and_then(|(task, _)| check_ready(task)) {
        history.task = None;
        match result {
            Ok((before, full, base)) if full.bounds.len() == surface.base.as_ref().unwrap().originals.len()
                && !full.bounds.is_empty() && base.as_ref().is_none_or(|base| base.bounds.len() == full.bounds.len()) => {
                history.bounds = full.bounds;
                history.before_asset = Some(match before {
                    PreparedBefore::Node(asset) => asset,
                    PreparedBefore::Scene(bytes) => MeshCandidateAsset::register(world.resource::<EmbeddedAssetRegistry>(),
                        world.resource::<AssetServer>(), bytes),
                });
                history.full = Some(full.asset);
                history.static_asset = base.map(|base| base.asset);
            }
            Ok(prepared) => {
                surface.retired = Some(Retired { prepared: Some(prepared), ..default() });
                fail(world, surface, &mut history, "候选图元数量与原节点不一致".into());
            }
            Err(error) => fail(world, surface, &mut history, error),
        }
    }
    if history.failed || history.full.is_none() { surface.history = Some(history); return true; }
    match history.upload_step(world) {
        Ok(true) => {}
        Ok(false) => { surface.history = Some(history); return true; }
        Err(error) => { fail(world, surface, &mut history, error); surface.history = Some(history); return true; }
    }
    if let Some(recovery) = history.recovery.as_mut() {
        let result = recovery.advance_before(world, history.before_asset.as_ref().expect("已加载作者来源"),
            history.transition.node, history.transition.root.expect("已核对模型根"), BUDGET);
        match result {
            Ok(true) => {}
            Ok(false) => { surface.history = Some(history); return true; }
            Err(error) => { fail(world, surface, &mut history, error); surface.history = Some(history); return true; }
        }
    }
    let result = if history.instance.revealed() && !history.instance.patched() {
        history.instance.apply(world, BUDGET)
    } else {
        history.instance.prepare(world, surface.base.as_ref().expect("已准备原表面"),
            history.before_asset.as_ref().expect("已加载原文档基线"),
            history.full.as_ref().expect("已加载完整候选"), history.static_asset.as_ref(),
            &history.bounds, history.static_view, BUDGET, instance_transition::COMPARISON_BYTES_PER_FRAME)
    };
    if let Err(error) = result { fail(world, surface, &mut history, error); }
    surface.history = Some(history);
    true
}

/// 先完整显示候选组，再分帧更新隐藏原组；就绪后原子公开版本。
pub(super) fn adopt(world: &mut World, surface: &mut SurfaceProjection) {
    let Some(mut history) = surface.history.take() else { return; };
    // Update 与 PostUpdate 之间可能刚冲刷来源事件；即使画布仍在等待，也不能继续显示已知失效的候选。
    if history.instance.revealed() && !history.failed && !history.published {
        match history.instance.assets_ready(world) {
            Err(error) => fail(world, surface, &mut history, error),
            Ok(false) if history.recovery.is_some() => defer_revalidation(world, &mut history),
            _ => {}
        }
    }
    if history.recovery.is_some() && history.instance.revealed() && !history.failed && !history.published {
        match readiness(world, &history) {
            Readiness::Changed => fail_changed_source(world, surface, &mut history),
            Readiness::Waiting => defer_revalidation(world, &mut history),
            Readiness::Ready => {}
        }
    }
    if history.recovery.is_some() && history.failed && history.instance.revealed() && !history.instance.rolled_back()
        && history.instance.rollback(world, BUDGET).is_ok() && history.instance.rolled_back() {
        // 单图元可在同一 PostUpdate 恢复；不让新事件落在已失效候选仍可见的一帧。
        history.instance.hide_candidate(world);
        restore_failed_view(world, surface, history.instance.conflicted());
    }
    if history.failed && history.instance.revealed() && history.instance.rolled_back() {
        history.instance.hide_candidate(world);
        restore_failed_view(world, surface, history.instance.conflicted());
    }
    if !history.instance.ready() || history.failed || history.published || readiness(world, &history) != Readiness::Ready
        || surface.retired.is_some() || surface.slot.retiring() {
        surface.history = Some(history);
        return;
    }
    if history.recovery.as_ref().is_some_and(|recovery|
        recovery.before_scene.as_ref().is_none_or(|before| !before.complete)) {
        surface.history = Some(history);
        return;
    }
    match history.instance.assets_ready(world) {
        Ok(true) => {}
        Ok(false) => { surface.history = Some(history); return; }
        Err(error) => {
            fail(world, surface, &mut history, error);
            surface.history = Some(history);
            return;
        }
    }
    let active = history.was_active;
    let needs_static = active && surface.base.as_ref().is_some_and(|base| base.requires_unskinned);
    if needs_static != history.static_view {
        fail(world, surface, &mut history, "网格编辑姿态在准备期间改变".into());
        surface.history = Some(history);
        return;
    }
    let base_group = surface.base.as_ref().unwrap().group;
    let Some(candidate_group) = history.instance.group() else {
        fail(world, surface, &mut history, "候选表面已失效".into());
        surface.history = Some(history);
        return;
    };
    if world.get::<Visibility>(base_group).is_none() || world.get::<Visibility>(candidate_group).is_none() {
        fail(world, surface, &mut history, "原表面或候选表面已失效".into());
        surface.history = Some(history);
        return;
    }
    if !history.instance.revealed() {
        if active && surface.identity.as_ref().is_some_and(|identity| world.get::<GlobalTransform>(identity.entity)
            .is_none_or(|transform| transform.to_matrix() != identity.world)) {
            fail(world, surface, &mut history, "网格编辑姿态在准备期间改变".into());
            surface.history = Some(history);
            return;
        }
        // 已显示的两个临时组也要同时认领；否则不能在新候选出现时隐藏其他所有者的画面。
        if !old_candidates_owned(world, surface, history.node_entity) {
            fail(world, surface, &mut history, "旧候选表面已被接管".into());
        } else if let Err(error) = history.instance.reveal(world, base_group) {
            fail(world, surface, &mut history, error);
        } else {
            // 候选取得发布权后才收起旧画面；校验失败不能留下两个组都隐藏的空视口。
            if let Some(group) = surface.slot.visible().and_then(Visible::group) {
                set_paired_visibility(world, group, Visibility::Hidden);
            }
            if let Some(group) = surface.baseline.as_ref().and_then(Visible::group) {
                set_paired_visibility(world, group, Visibility::Hidden);
            }
        }
        surface.history = Some(history);
        return;
    }
    if !history.instance.patched() { surface.history = Some(history); return; }
    if let Err(error) = history.instance.finish(world, base_group, needs_static) {
        fail(world, surface, &mut history, error);
        surface.history = Some(history);
        return;
    }
    history.old_visible = surface.slot.take_visible();
    history.old_baseline = surface.baseline.take();
    if needs_static && let Some((group, forced_group)) = history.instance.take_group() {
        let asset = history.static_asset.take().expect("基础表面有候选资产");
        let display_visibility = surface.base.as_ref().unwrap().display_visibility();
        let mut baseline = Visible::from_visible_pair(None, asset, group, forced_group, history.node_entity, display_visibility, None);
        // 移交完整网格与静态显示网格的监听，退休旧历史不能使当前画面失去保护。
        baseline.attach_proof(history.instance.take_static_proof(), std::mem::take(&mut history.bounds));
        surface.baseline = Some(baseline);
    }
    let asset = history.full.take().unwrap();
    let global = world.get::<GlobalTransform>(history.node_entity).copied();
    surface.slot.clear_gesture(world);
    let mut preview = world.resource_mut::<AssetPreviewState>();
    let model = preview.model.as_mut().unwrap();
    let (local_min, local_max) = history.instance.bounds();
    let local_bounds = Aabb::from_min_max(local_min, local_max);
    if let Some(node) = model.scene_nodes.get_mut(&history.transition.node) {
        node.local_bounds = Some(AssetPreviewModelBounds { minimum: local_min, maximum: local_max });
    }
    if let Some(global) = global {
        let (mut min, mut max) = model.scene_bounds.map_or(
            (Vec3::splat(f32::INFINITY), Vec3::splat(f32::NEG_INFINITY)),
            |bounds| (bounds.minimum, bounds.maximum));
        super::super::model::include_transformed_aabb(&mut min, &mut max, &global, &local_bounds);
        model.scene_bounds = Some(AssetPreviewModelBounds { minimum: min, maximum: max });
    }
    // 局部替换只更换原图元的 Mesh。完整目录与 Scene0 仍属于同一来源，不能伪造新根的证明。
    let gltf = model.catalog.gltf.clone();
    model.hot_reload_armed = false;
    let scene_bounds = model.scene_bounds;
    preview.model_bounds = scene_bounds;
    let scene = match &preview.content {
        AssetPreviewContent::Model { handle, .. } => handle.clone(),
        _ => unreachable!("历史交接前已核对模型画布"),
    };
    let old_displayed = preview.displayed_document.replace(DisplayedModelDocument {
        document: history.transition.after.clone(), root: history.transition.root.unwrap(),
        generation: history.transition.generation.unwrap(), gltf, scene, valid: true, complete_root: false,
    });
    if let Some(identity) = surface.identity.as_mut() {
        identity.document = history.transition.after.clone();
        if active { preview.modeling_surface = Some(DisplayedModelingBase { document: identity.document.clone(),
            node: identity.node, entity: identity.entity, world: identity.world }); }
    }
    preview.status = "GLB 网格画面已更新".into();
    drop(preview);
    if history.recovery.is_some()
        && let Some(mut editor) = world.get_resource_mut::<AnimationEditorState>()
        && let Some(session) = editor.sessions.get_mut(&history.transition.source)
        && session.mesh_visual_revalidation.as_ref().is_some_and(|pending|
            pending.cursor == session.cursor && Arc::ptr_eq(&pending.after, &history.transition.after)) {
        // 只认领本节点的已比较几何；完整 Scene0 仍须另行证明，不能借局部成功换掉整根。
        session.mesh_visual_revalidation = None;
        session.mesh_local_recovery = true;
    }
    surface.retired = Some(Retired { displayed: old_displayed, ..default() });
    history.published = true;
    clear_failure(world, surface);
    if let Some(previous) = surface.history_asset.replace(asset) { history.full = Some(previous); }
    release_ticket(world, &history, None);
    surface.history = Some(history);
}

fn cleanup(world: &mut World, surface: &mut SurfaceProjection, history: &mut History) -> bool {
    // 不能覆盖正在分帧回收的候选，否则会丢失仍在使用的资产和实体。
    if surface.retired.is_some() || surface.slot.retiring() { return false; }
    if let Some((task, cancel)) = history.task.as_mut() {
        cancel.store(true, Ordering::Release);
        let Some(result) = check_ready(task) else { return false; };
        history.task = None;
        surface.retired = Some(Retired { prepared: result.ok(), ..default() });
        return false;
    }
    if let Some(recovery) = history.recovery.take() {
        if let Some(before) = recovery.before_scene {
            world.resource_mut::<mesh_asset_versions::WorldAssetVersions>().unwatch(before.scene.id());
        }
        if let Some(failed) = surface.failed_document.as_mut().filter(|failed| failed.matches(
            &history.transition.after, history.transition.root, history.transition.generation)) {
            // 移交监听引用，回收候选后仍能看到真实同句柄的后续写入。
            failed.recovery = Some(recovery.source);
        } else {
            recovery.source.unwatch(world);
        }
        end_model_hierarchy_watch(world, recovery.hierarchy);
    }
    if !history.instance.retire_assets(world, BUDGET) { return false; }
    if let Some(group) = history.instance.group() {
        // 历史组与手势候选共用退休流程；资源可能仍被正式画面持有，因此复制共享票据。
        let asset = if history.static_view { history.static_asset.as_ref() }
            else if history.published { surface.history_asset.as_ref() } else { history.full.as_ref() };
        let Some(asset) = asset.cloned() else {
            if let Some(mut preview) = world.get_resource_mut::<AssetPreviewState>() {
                preview.status = "历史候选资产已失效，保留现有表面".into();
            }
            return false;
        };
        history.instance.hide_candidate(world);
        let (_, forced_group) = history.instance.take_group().expect("已核对历史候选表面");
        let result = surface.slot.retire_owned(Visible::from_visible_pair(None, asset, group, forced_group,
            history.node_entity, Visibility::Inherited, None));
        debug_assert!(result.is_ok(), "已确认退休槽空闲");
        return false;
    }
    if let Some(visible) = history.old_visible.take().or_else(|| history.old_baseline.take()) {
        if let Err(visible) = retire_owned_visible(world, surface, visible) {
            history.old_visible = Some(visible); // 若退休槽被占用，继续保留候选直到下次可回收。
        }
        return false;
    }
    if let Some(asset) = history.before_asset.take().or_else(|| history.static_asset.take()).or_else(|| history.full.take()) {
        surface.retired = Some(Retired { asset: Some(asset.retire(world.resource::<EmbeddedAssetRegistry>())), ..default() });
        return false;
    }
    true
}

#[cfg(test)]
#[path = "history_before_tests.rs"]
mod before_tests;

#[cfg(all(test, feathrise_world_instance_mapping))]
#[path = "history_revalidation_tests.rs"]
mod revalidation_tests;

#[cfg(test)]
mod tests {
    use super::*;

    #[cfg(not(feathrise_world_instance_mapping))]
    #[test]
    fn unavailable_instance_mapping_keeps_confirmed_draft_and_explains_wait() {
        use feathrise_editor_animation_model::{host::AnimationProjectIdentity,
            media::{AssetPreviewWorkspace, ExpandedAssetPreview},
            resources::{MeshGeometryRevalidation, MeshGeometryTarget, Session}};
        let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../feathrise_editor_animation/tests/fixtures/animation_preview/skinned_rig.glb");
        let mut session = Session::new(AnimationDocument::load(&path).unwrap());
        let document = session.document.clone();
        let entity = Entity::PLACEHOLDER;
        let project = AnimationProjectIdentity { asset_root: path.parent().unwrap().to_path_buf(), context: None };
        session.mesh_visual_revalidation = Some(MeshGeometryRevalidation {
            before: document.clone(), after: document.clone(),
            project: project.clone(),
            target: MeshGeometryTarget { tab: 1, entity, root: entity, generation: 1 },
            scene: None, source_was_clean: true, node: 0, cursor: 0, prior_cursor: 0, result_cursor: 0,
        });
        let mut editor = AnimationEditorState { active: Some(path.clone()), ..default() };
        editor.sessions.insert(path.clone(), session);
        let mut world = World::new();
        world.insert_resource(editor);
        world.insert_resource(AssetPreviewState { selected_tab: Some(1), selected_path: Some("skinned_rig.glb".into()), ..default() });
        world.insert_resource(feathrise_editor_animation_model::host::AnimationHost {
            open: true, tab: feathrise_editor_core::PresetWorkspaceTab::AssetPreview,
            asset_root: project.asset_root.clone(), project_identity: Some(project), ..default() });
        world.insert_resource(AssetPreviewWorkspace { central_active: true,
            expanded: Some(ExpandedAssetPreview { id: 1, path: "skinned_rig.glb".into(),
                return_tab: feathrise_editor_core::PresetWorkspaceTab::Scene, view: default(), image: default(),
                framed: false, target: default(), audio_position: 0.0 }), ..default() });

        assert!(begin_revalidation(&mut world, &mut SurfaceProjection::default()).is_none());
        let editor = world.resource::<AnimationEditorState>();
        let session = &editor.sessions[&path];
        assert!(Arc::ptr_eq(&session.document, &document));
        assert!(session.mesh_visual_revalidation.is_some() && !session.mesh_visual_conflict);
        assert!(world.resource::<AssetPreviewState>().status.contains("尚不能核验模型实例来源"));
        world.resource_mut::<AssetPreviewState>().selected_tab = Some(2);
        world.resource_mut::<AssetPreviewState>().status = "其他标签".into();
        assert!(begin_revalidation(&mut world, &mut SurfaceProjection::default()).is_none());
        assert_eq!(world.resource::<AssetPreviewState>().status, "其他标签");
    }

    #[test]
    fn confirmed_history_waits_for_the_same_scene_without_hiding_the_old_model() {
        use feathrise_editor_animation_model::{media::{AssetPreviewModelSession, AssetPreviewPhase,
            AssetPreviewSceneNode, AssetPreviewWorkspace, ExpandedAssetPreview}, resources::Session};
        let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../feathrise_editor_animation/tests/fixtures/animation_preview/skinned_rig.glb");
        let before = Arc::new(AnimationDocument::load(&path).unwrap());
        let after = Arc::new((*before).clone());
        let mut world = World::new();
        let root = world.spawn((Transform::IDENTITY, Visibility::Inherited)).id();
        let primitive = world.spawn((Mesh3d::default(), Visibility::Inherited, ChildOf(root))).id();
        let transition = MeshGeometryTransition { source: path.clone(), before: before.clone(),
            after: after.clone(), node: 0, entity: Some(root), tab: Some(1), root: Some(root), generation: Some(1) };
        let mut session = Session::new((*after).clone());
        session.document = after.clone();
        let mut editor = AnimationEditorState { active: Some(path.clone()),
            mesh_geometry_transition: Some(transition), ..default() };
        editor.sessions.insert(path.clone(), session);
        world.insert_resource(editor);
        world.insert_resource(AssetPreviewWorkspace { expanded: Some(ExpandedAssetPreview { id: 1, path: "fixture.glb".into(),
            return_tab: feathrise_editor_core::PresetWorkspaceTab::Scene, view: default(), image: default(),
            framed: false, target: default(), audio_position: 0.0 }), central_active: true, ..default() });
        world.insert_resource(feathrise_editor_animation_model::host::AnimationHost {
            open: true, tab: feathrise_editor_core::PresetWorkspaceTab::AssetPreview, ..default() });
        world.insert_resource(AssetPreviewState { selected_tab: Some(1),
            content: AssetPreviewContent::Model { handle: default(), root, phase: AssetPreviewPhase::Ready },
            displayed_document: Some(DisplayedModelDocument { document: before.clone(), root, generation: 1,
                gltf: default(), scene: default(), valid: true, complete_root: true }), ..default() });
        let mut surface = SurfaceProjection::default();

        // Scene0 的分帧节点索引未建立时，原实体继续可见，已确认的历史票据不丢失。
        assert!(prepare(&mut world, &mut surface));
        assert!(surface.history.is_none());
        assert!(world.resource::<AnimationEditorState>().mesh_geometry_transition.is_some());
        assert_eq!(world.get::<Visibility>(primitive), Some(&Visibility::Inherited));

        let mut model = AssetPreviewModelSession::new(1, default());
        model.scene_ready = true;
        model.scene_nodes.insert(0, AssetPreviewSceneNode { entity: root, local_bounds: None });
        world.resource_mut::<AssetPreviewState>().model = Some(model);
        assert!(prepare(&mut world, &mut surface));
        assert!(surface.history.as_ref().is_some_and(|history| !history.failed));
        assert!(world.resource::<AnimationEditorState>().mesh_geometry_transition.is_some());
        adopt(&mut world, &mut surface);
        assert!(surface.history.as_ref().is_some_and(|history| !history.published));
        assert_eq!(world.get::<Visibility>(primitive), Some(&Visibility::Inherited));

        world.resource_mut::<AssetPreviewState>().render_visible = true;
        assert!(readiness(&world, surface.history.as_ref().unwrap()) == Readiness::Ready);

        // 原位编辑时另一个模型文件仍可停放。历史仅认领正在场景中展示的工具文档。
        world.resource_mut::<feathrise_editor_animation_model::host::AnimationHost>().tab =
            feathrise_editor_core::PresetWorkspaceTab::Scene;
        let mut workspace = world.resource_mut::<AssetPreviewWorkspace>();
        workspace.central_active = false;
        workspace.expanded.as_mut().unwrap().id = 2;
        workspace.scene_animation = Some(feathrise_editor_animation_model::media::SceneAnimationTarget {
            id: 1, path: "fixture.glb".into(), scene: feathrise_scene_content::SceneId("scene".into()),
            asset_root: path.parent().unwrap().into(), instance: "rig".into(), index: 0, root,
            world: Mat4::IDENTITY, layer: 0, model_tool: true,
        });
        let mut preview = world.resource_mut::<AssetPreviewState>();
        preview.render_visible = false;
        preview.scene_animation_tab = Some(1);
        preview.scene_tool_layer = Some(0);
        let history = surface.history.as_ref().unwrap();
        assert!(readiness(&world, history) == Readiness::Ready);
        // 只打开动画的引用无权接管网格修改。
        world.resource_mut::<AssetPreviewWorkspace>().scene_animation.as_mut().unwrap().model_tool = false;
        assert!(readiness(&world, history) == Readiness::Waiting);
        world.resource_mut::<AssetPreviewWorkspace>().scene_animation.as_mut().unwrap().model_tool = true;
        // 在真正接纳之前换掉作者文档，旧候选不能发布。
        world.resource_mut::<AnimationEditorState>().sessions.get_mut(&path).unwrap().document = Arc::new((*after).clone());
        assert!(prepare(&mut world, &mut surface));
        assert!(world.resource::<AnimationEditorState>().mesh_geometry_transition.is_none());
        assert!(surface.failed_document.is_some());
        assert_eq!(world.get::<Visibility>(primitive), Some(&Visibility::Inherited));
    }

    #[test]
    fn history_rejects_old_pair_whose_visibility_was_taken_over() {
        let mut world = World::new();
        let node = world.spawn_empty().id();
        let group = world.spawn((NodeSurfaceCandidate { node }, Transform::IDENTITY,
            Visibility::Inherited, ChildOf(node))).id();
        let forced = world.spawn((NodeSurfaceCandidate { node }, Transform::IDENTITY,
            Visibility::Visible, ChildOf(node))).id();
        world.entity_mut(group).insert(VisibilityPair { forced });
        let mut surface = SurfaceProjection::default();
        surface.baseline = Some(Visible::from_visible_pair(None, MeshCandidateAsset::test_asset(),
            group, Some(forced), node, Visibility::Inherited, None));
        assert!(old_candidates_owned(&world, &surface, node));

        world.entity_mut(forced).remove::<Visibility>();
        assert!(!old_candidates_owned(&world, &surface, node));
        assert_eq!(world.get::<Visibility>(group), Some(&Visibility::Inherited));
    }

    #[test]
    fn multi_primitive_swap_preserves_skin_and_live_morph_weights() {
        let mut world = World::new();
        let meshes = Assets::<Mesh>::default();
        let old = meshes.reserve_handle();
        let new = meshes.reserve_handle();
        let joint = world.spawn_empty().id();
        let node = world.spawn(MorphWeights::new(vec![0.25, 0.75], Some(old.clone())).unwrap()).id();
        let group = world.spawn((Visibility::Hidden, ChildOf(node))).id();
        let source = world.spawn((Mesh3d(old.clone()), SkinnedMesh { joints: vec![joint], ..default() },
            MeshMorphWeights::Reference(node), ChildOf(group))).id();
        let second = world.spawn((Mesh3d(old.clone()), ChildOf(group))).id();
        let bounds = Aabb::from_min_max(Vec3::ZERO, Vec3::ONE);
        let mut swap = GeometrySwap::new(group, 2);
        swap.record(&world, source, new.clone(), bounds).unwrap();
        swap.record(&world, second, new.clone(), bounds).unwrap();
        assert!(!swap.apply(&mut world, 1).unwrap());
        assert_eq!(world.get::<Mesh3d>(second).unwrap().0, old);
        assert!(swap.apply(&mut world, 1).unwrap());
        rebind_morph(&mut world, node, &old, &new).unwrap();
        assert_eq!(world.get::<Mesh3d>(source).unwrap().0, new);
        assert_eq!(world.get::<Mesh3d>(second).unwrap().0, new);
        assert_eq!(world.get::<SkinnedMesh>(source).unwrap().joints, vec![joint]);
        let weights = world.get::<MorphWeights>(node).unwrap();
        assert_eq!(weights.weights(), &[0.25, 0.75]);
        assert_eq!(weights.first_mesh(), Some(&new));
        assert!(world.get::<bevy::camera::visibility::NoFrustumCulling>(source).is_some());
    }

    #[test]
    fn stale_morph_binding_does_not_change_the_original() {
        let mut world = World::new();
        let meshes = Assets::<Mesh>::default();
        let old = meshes.reserve_handle();
        let other = meshes.reserve_handle();
        let new = meshes.reserve_handle();
        let node = world.spawn(MorphWeights::new(vec![0.5], Some(other)).unwrap()).id();
        assert!(rebind_morph(&mut world, node, &old, &new).is_err());
        assert_eq!(world.get::<MorphWeights>(node).unwrap().weights(), &[0.5]);
    }

    #[test]
    fn failed_swap_returns_to_actual_originals_and_invalidates_the_receipt() {
        let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../feathrise_editor_animation/tests/fixtures/animation_preview/skinned_rig.glb");
        let document = Arc::new(AnimationDocument::load(&path).unwrap());
        let mut world = World::new();
        let node = world.spawn_empty().id();
        let original_group = world.spawn((NodeSurfaceGroup { node }, Transform::IDENTITY, Visibility::Hidden, ChildOf(node))).id();
        let baseline = world.spawn((NodeSurfaceCandidate { node }, Transform::IDENTITY, Visibility::Inherited, ChildOf(node))).id();
        let candidate = world.spawn((NodeSurfaceCandidate { node }, Transform::IDENTITY, Visibility::Hidden, ChildOf(node))).id();
        let meshes = Assets::<Mesh>::default();
        let external = meshes.reserve_handle();
        let primitive = world.spawn((Mesh3d(external.clone()), ChildOf(original_group))).id();
        let mut preview = AssetPreviewState::default();
        preview.displayed_document = Some(DisplayedModelDocument { document, root: node, generation: 1,
            gltf: Handle::default(), scene: default(), valid: true, complete_root: true });
        world.insert_resource(preview);
        let mut surface = SurfaceProjection {
            base: Some(NodeSurfaces { node, direct: None, group: original_group, group_index: 0, group_search: 0,
                cursor: 0, restore: default(), restore_invalid: false, single_visibility: None,
                forced_group: None, forced_visibility: default(),
                originals: [(0, primitive)].into_iter().collect(), requires_unskinned: false }),
            baseline: Some(Visible::from_visible(None, MeshCandidateAsset::test_asset(), baseline, node, None)),
            ..default()
        };
        surface.slot.start_with(|| Visible::from_visible(None, MeshCandidateAsset::test_asset(), candidate, node, None));
        surface.slot.publish(&mut world, baseline).unwrap();
        restore_failed_view(&mut world, &mut surface, true);
        assert_eq!(world.get::<Mesh3d>(primitive).unwrap().0, external);
        assert_eq!(world.get::<Visibility>(original_group), Some(&Visibility::Inherited));
        assert_eq!(world.get::<Visibility>(baseline), Some(&Visibility::Hidden));
        assert_eq!(world.get::<Visibility>(candidate), Some(&Visibility::Hidden));
        assert!(!world.resource::<AssetPreviewState>().displayed_document.as_ref().unwrap().valid);
    }

    #[test]
    fn history_cleanup_waits_for_the_existing_candidate_retirement() {
        let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../feathrise_editor_animation/tests/fixtures/animation_preview/skinned_rig.glb");
        let document = Arc::new(AnimationDocument::load(&path).unwrap());
        let mut world = World::new();
        let node = world.spawn_empty().id();
        let retiring_group = world.spawn_empty().id();
        let old_group = world.spawn_empty().id();
        let retiring = Visible::from_visible(None, MeshCandidateAsset::test_asset(), retiring_group, node, None);
        let old = Visible::from_visible(None, MeshCandidateAsset::test_asset(), old_group, node, None);
        let mut surface = SurfaceProjection::default();
        assert!(surface.slot.retire_owned(retiring).is_ok());
        let transition = MeshGeometryTransition { source: path, before: document.clone(), after: document,
            node: 0, entity: Some(node), tab: Some(1), root: Some(node), generation: Some(1) };
        let mut history = History { transition, node_entity: node, task: None, before_asset: None, full: None, static_asset: None,
            bounds: Vec::new(), instance: InstanceTransition::new(0, node), static_view: false,
            was_active: false, published: true, failed: false, old_visible: Some(old), old_baseline: None, recovery: None };

        assert!(!cleanup(&mut world, &mut surface, &mut history));
        assert_eq!(surface.slot.retiring.as_ref().and_then(Visible::group), Some(retiring_group));
        assert_eq!(history.old_visible.as_ref().and_then(Visible::group), Some(old_group));
    }
}
