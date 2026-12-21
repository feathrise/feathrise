//! 私有网格替换仅作用于当前预览根与两个动作容器。A/B 对照复用已发布姿态。

#[cfg(test)]
#[path = "preview_retirement_tests.rs"]
mod retirement_tests;

#[cfg(test)]
#[path = "preview_lifecycle_tests.rs"]
mod lifecycle_tests;

use feathrise_editor_glb_model::weights::Geometry;
use feathrise_editor_animation_model::{media::AssetPreviewScanStep, surface::SurfaceIdentity};
use crate::animation::{AnimationEditorState, WeightBinding};
use super::{
    resources::{Key, WeightEditor},
    restore::SurfaceChunks,
    systems::{Target, retire},
};
use feathrise_editor_mesh_projection_model::instance_scan::{HierarchyWatch, WeightHierarchyTicket, begin_weight_hierarchy_watch, end_weight_hierarchy_watch};
use feathrise_editor_scene_model::sidebars::{EditorRightSidebarTab, SceneEditorSidebarState};
use bevy::{
    ecs::change_detection::{DetectChanges, Tick},
    gltf::{Gltf, GltfMesh},
    mesh::skinning::SkinnedMesh,
    prelude::*,
    world_serialization::WorldInstanceReady,
};
use std::collections::{BTreeMap, HashMap};

const NODES_PER_FRAME: usize = 128;

#[cfg(feature = "validation")]
pub fn heat_covers_skin(world: &World) -> bool {
    let state = world.resource::<WeightEditor>();
    let preview = world.resource::<feathrise_editor_animation_model::media::AssetPreviewState>();
    let Some(session) = state.session.as_ref() else { return false };
    use crate::animation::AnimationPreviewRuntime;
    let root = world.get_resource::<AnimationPreviewRuntime>().zip(world.get_resource::<WeightBinding>())
        .and_then(|(runtime, binding)| runtime.weight_frame_root(binding, &session.key.path))
        .or_else(|| preview.scene_root());
    root.is_some_and(|root| heat_covers_skin_at(world, root))
}

#[cfg(feature = "validation")]
fn heat_covers_skin_at(world: &World, root: Entity) -> bool {
    let draw = world.resource::<WeightPreview>();
    let state = world.resource::<WeightEditor>();
    let (Some(session), Some(material)) = (state.session.as_ref(), draw.heat_material.as_ref()) else { return false };
    let skin = session.doc.surface(session.surface).skin.index;
    let Some(map) = session.heatmap.as_ref().filter(|map| {
        (map.skin, map.joint, map.surface) == (skin, session.joint, session.surface)
    }) else {
        return false;
    };
    draw.key.as_ref() == Some(&session.key) && session.doc.surfaces().enumerate()
        .filter(|(_, surface)| surface.skin.index == skin)
        .all(|(index, _)| {
            let Some(expected_mesh) = map.meshes.get(&index) else {
                return false;
            };
            draw.parts.iter().any(|part| {
                displayed_part(world, part, root, index, expected_mesh)
                    && world.get::<MeshMaterial3d<StandardMaterial>>(part.entity)
                        .is_some_and(|actual| &actual.0 == material)
            })
        })
}

#[cfg(feature = "validation")]
pub fn drawn(world: &World, root: Entity, original: bool) -> bool {
    let draw = world.resource::<WeightPreview>();
    let state = world.resource::<WeightEditor>();
    let Some(session) = state.session.as_ref() else {
        return false;
    };
    if draw.key.as_ref() != Some(&session.key) || session.original != original { return false; }
    draw.parts.iter().any(|part| {
        if part.surface != session.surface { return false; }
        let expected = if original {
            draw.baseline.get(&part.surface).unwrap_or(&part.original_mesh)
        } else {
            session.drafts[part.surface].shaded.as_ref().unwrap_or(&part.original_mesh)
        };
        displayed_part(world, part, root, session.surface, expected)
    })
}

/// 截图需等待当前权重修订及全部图元扫描应用，避免把上一版热图当作编辑结果。
#[cfg(feature = "validation")]
pub fn settled(world: &World, root: Entity) -> bool {
    let draw = world.resource::<WeightPreview>();
    let state = world.resource::<WeightEditor>();
    !state.busy() && !state.refresh && draw.stack.is_empty()
        && draw.applied.is_some_and(|(revision, _, _)| revision == state.revision)
        // 热图使用独立 Mesh；仍须逐图元核对真实句柄、材质、层级和可见性。
        && if draw.applied.is_some_and(|(_, heat, _)| heat) {
            heat_covers_skin_at(world, root)
        } else {
            drawn(world, root, false)
        }
}

/// 验收必须命中当前编辑图元；同根的其他原始图元不能掩盖草稿未显示。
#[cfg(feature = "validation")]
fn displayed_part(world: &World, part: &Part, root: Entity, surface: usize, expected: &Handle<Mesh>) -> bool {
    if part.root != root || part.surface != surface
        || world.get::<InheritedVisibility>(part.entity).is_none_or(|visible| !visible.get())
        || world.get::<Mesh3d>(part.entity).is_none_or(|mesh| &mesh.0 != expected)
    { return false; }
    let mut entity = part.entity;
    loop {
        if entity == root { return true; }
        let Some(parent) = world.get::<ChildOf>(entity) else { return false };
        entity = parent.parent();
    }
}

/// 只在实窗验收失败时读取候选与实际句柄，区分绘制换代和动画绑定失败。
#[cfg(feature = "validation")]
pub fn draw_diagnostic(world: &World) -> serde_json::Value {
    use bevy::camera::visibility::{RenderLayers, VisibleEntities};
    let camera = world.get_resource::<feathrise_editor_animation_model::media::AssetPreviewState>().and_then(|preview| {
        if preview.scene_tool_active() {
            world.get_resource::<feathrise_editor_scene_model::viewport::SceneEditorViewportState>().map(|viewport| viewport.camera)
        } else { preview.camera }
    });
    let layers = |entity| world.get::<RenderLayers>(entity).map(|value| format!("{value:?}"));
    let position = |entity| world.get::<GlobalTransform>(entity).map(|pose| pose.translation().to_array());
    let draw = world.resource::<WeightPreview>();
    let state = world.resource::<WeightEditor>();
    let session = state.session.as_ref();
    let describe = |part: &Part| {
        let draft = session.and_then(|session| session.drafts.get(part.surface));
        let heat = session.and_then(|session| session.heatmap.as_ref())
            .and_then(|map| map.meshes.get(&part.surface));
        let expected = draft.and_then(|draft| draft.shaded.as_ref()).unwrap_or(&part.original_mesh);
        serde_json::json!({
            "entity": format!("{:?}", part.entity), "root": format!("{:?}", part.root),
            "surface": part.surface, "expected": format!("{:?}", expected.id()),
            "original_mesh": format!("{:?}", part.original_mesh.id()),
            "current_mesh": format!("{:?}", part.current_mesh.id()),
            "shaded_mesh": draft.and_then(|draft| draft.shaded.as_ref()).map(|mesh| format!("{:?}", mesh.id())),
            "heat_mesh": heat.map(|mesh| format!("{:?}", mesh.id())),
            "actual": world.get::<Mesh3d>(part.entity).map(|mesh| format!("{:?}", mesh.0.id())),
            "actual_material": world.get::<MeshMaterial3d<StandardMaterial>>(part.entity)
                .map(|material| format!("{:?}", material.0.id())),
            "current_material": part.current_material.as_ref().map(|material| format!("{:?}", material.id())),
            "visible": world.get::<InheritedVisibility>(part.entity).map(|value| value.get()),
            "root_visible": world.get::<InheritedVisibility>(part.root).map(|value| value.get()),
            "camera_visible": camera.and_then(|camera| world.get::<VisibleEntities>(camera))
                .map(|visible| visible.get(std::any::TypeId::of::<Mesh3d>()).contains(&part.entity)),
            "layers": layers(part.entity), "position": position(part.entity), "root_position": position(part.root),
            "first_joint": world.get::<SkinnedMesh>(part.entity)
                .and_then(|skin| skin.joints.first()).and_then(|&joint| position(joint)),
        })
    };
    serde_json::json!({
        "camera": camera.map(|entity| format!("{entity:?}")), "camera_layers": camera.and_then(layers),
        "session_key": session.map(|session| format!("{:?}", session.key)),
        "preview_key": draw.key.as_ref().map(|key| format!("{key:?}")),
        "roots": draw.roots.map(|root| root.map(|entity| format!("{entity:?}"))),
        "owner_root": session.map(|session| format!("{:?}", session.owner.root)),
        "owner_visible": session.and_then(|session| world.get::<InheritedVisibility>(session.owner.root)).map(|value| value.get()),
        "notice":state.notice, "state_revision": state.revision, "applied": draw.applied, "remaining_scan": draw.stack.len(),
        "heat_enabled": session.map(|session| session.heat), "original": session.map(|session| session.original),
        "heat_material": draw.heat_material.as_ref().map(|material| format!("{:?}", material.id())),
        "ready_revision": draw.ready_revision, "scanned_ready": draw.scanned_ready,
        "scan_epoch": draw.scan_epoch,
        "lease": draw.lease_revision, "refresh": state.refresh,
        "retiring": draw.retiring_inflight, "source_count": draw.sources.len(),
        "sources": draw.sources.iter().take(8).map(|entry| format!("{entry:?}")).collect::<Vec<_>>(),
        "skin_entities": world.iter_entities().filter(|entity| entity.contains::<SkinnedMesh>()).take(8).map(|entity| {
            serde_json::json!({
                "entity": format!("{:?}", entity.id()),
                "parent": entity.get::<ChildOf>().map(|parent| format!("{:?}", parent.parent())),
                "mesh": entity.get::<Mesh3d>().map(|mesh| format!("{:?}", mesh.0.id())),
                "material": entity.get::<MeshMaterial3d<StandardMaterial>>().map(|material| format!("{:?}", material.0.id())),
                "lease": entity.get::<PreviewLease>().map(|lease| lease.id),
                "visible": entity.get::<InheritedVisibility>().map(|visible| visible.get())
            })
        }).collect::<Vec<_>>(),
        "parts_total": draw.parts.len(),
        "parts": draw.parts.iter().take(8).map(&describe).collect::<Vec<_>>(),
        "selected_parts": draw.parts.iter().filter(|part| session.is_some_and(|session| part.surface == session.surface))
            .take(12).map(&describe).collect::<Vec<_>>(),
    })
}

#[derive(Clone)]
struct Part {
    entity: Entity,
    root: Entity,
    parent: Option<Entity>,
    lease: u64,
    surface: usize,
    original_mesh: Handle<Mesh>,
    original_material: Option<Handle<StandardMaterial>>,
    source_mesh_tick: Tick,
    source_material_tick: Option<Tick>,
    current_mesh: Handle<Mesh>,
    current_material: Option<Handle<StandardMaterial>>,
}

/// PBR 在材质变化后也会标记 Mesh3d 已变。已认领的网格核对句柄与组件代次，
/// 材质仍核对精确改写代次，外部接管任一组件都不能拆开恢复。
#[derive(Component)]
struct PreviewLease {
    id: u64,
    mesh_added: Tick,
    material: Option<Tick>,
}

/// 失效后的原图元按预算追溯父链；跨帧发生新层级事件时从头复核。
struct RetiringPath {
    part: Part,
    node: Entity,
    revision: u64,
}

fn modified(part: &Part) -> bool {
    part.current_mesh != part.original_mesh || part.current_material != part.original_material
}

#[cfg(test)]
fn apply_part(world: &mut World, before: &Part, after: &Part) -> bool {
    apply_part_guarded(world, before, after, |_| true)
}

fn apply_part_guarded(world: &mut World, before: &Part, after: &Part,
    current: impl Fn(&World) -> bool) -> bool {
    let valid = world.get_entity(before.entity).ok().is_some_and(|entity| {
        let mesh = entity.get_ref::<Mesh3d>();
        let material = entity.get_ref::<MeshMaterial3d<StandardMaterial>>();
        let parent = entity.get::<ChildOf>().map(ChildOf::parent);
        let lease = entity.get::<PreviewLease>();
        parent == before.parent && mesh.as_ref().is_some_and(|mesh| mesh.0 == before.current_mesh)
            && material.as_ref().map(|material| &material.0) == before.current_material.as_ref()
            && match lease {
                Some(lease) => lease.id == before.lease
                    && mesh.as_ref().is_some_and(|mesh| mesh.added() == lease.mesh_added)
                    && material.as_ref().map(|material| material.last_changed()) == lease.material,
                None => !modified(before)
                    && mesh.as_ref().is_some_and(|mesh| mesh.last_changed() == before.source_mesh_tick)
                    && material.as_ref().map(|material| material.last_changed()) == before.source_material_tick,
            }
    });
    if !valid || !current(world) || world.get_entity(before.root).is_err() { return false; }
    let material_tick = world.get_entity(before.entity).ok().and_then(|entity|
        entity.get_ref::<MeshMaterial3d<StandardMaterial>>().map(|material| material.last_changed()));
    if before.current_mesh != after.current_mesh {
        world.entity_mut(before.entity).insert(Mesh3d(after.current_mesh.clone()));
        // 同步观察器可能在网格写入时接管材质或重挂祖先；此时不能继续写第二个组件。
        if !current(world) || world.get_entity(before.entity).ok().is_none_or(|entity|
            entity.get_ref::<MeshMaterial3d<StandardMaterial>>().map(|material| material.last_changed()) != material_tick)
        { return false; }
    }
    if before.current_material != after.current_material {
        if let Some(material) = &after.current_material {
            world.entity_mut(before.entity).insert(MeshMaterial3d(material.clone()));
        } else {
            world.entity_mut(before.entity).remove::<MeshMaterial3d<StandardMaterial>>();
        }
        if !current(world) { return false; }
    }
    let Some((mesh_added, material)) = world.get_entity(before.entity).ok().and_then(|entity| {
        let mesh = entity.get_ref::<Mesh3d>()?;
        let material = entity.get_ref::<MeshMaterial3d<StandardMaterial>>();
        (entity.get::<ChildOf>().map(ChildOf::parent) == before.parent && mesh.0 == after.current_mesh
            && material.as_ref().map(|material| &material.0) == after.current_material.as_ref())
            .then(|| (mesh.added(), material.map(|material| material.last_changed())))
    }) else { return false; };
    // 即使切回原图元，下一次切换仍需知道它是本租约写入的版本。
    world.entity_mut(before.entity).insert(PreviewLease { id: before.lease, mesh_added, material });
    true
}

fn restore_part(world: &mut World, part: Part) {
    restore_part_guarded(world, part, |_| true);
}

fn restore_part_guarded(world: &mut World, part: Part, current: impl Fn(&World) -> bool) {
    if !modified(&part) {
        if world.get::<PreviewLease>(part.entity).is_some_and(|lease| lease.id == part.lease)
            && let Ok(mut entity) = world.get_entity_mut(part.entity) { entity.remove::<PreviewLease>(); }
        return;
    }
    let mut original = part.clone();
    original.current_mesh = part.original_mesh.clone();
    original.current_material = part.original_material.clone();
    let _ = apply_part_guarded(world, &part, &original, current);
    if world.get::<PreviewLease>(part.entity).is_some_and(|lease| lease.id == part.lease)
        && let Ok(mut entity) = world.get_entity_mut(part.entity)
    {
        // 接管后只清除自己的标记，不改动对方的网格、材质和层级。
        entity.remove::<PreviewLease>();
    }
}

fn abandon_part(world: &mut World, part: Part) {
    if world.get::<PreviewLease>(part.entity).is_some_and(|lease| lease.id == part.lease)
        && let Ok(mut entity) = world.get_entity_mut(part.entity) {
        entity.remove::<PreviewLease>();
    }
}

#[derive(Resource, Default)]
pub struct WeightPreview {
    key: Option<Key>,
    source_gltf: Option<Handle<Gltf>>,
    baseline_key: Option<Key>,
    baseline_revision: u64,
    baseline: HashMap<usize, Handle<Mesh>>,
    roots: [Option<Entity>; 3],
    ready_revision: u64,
    scanned_ready: u64,
    sources: BTreeMap<(Option<usize>, usize, AssetId<Mesh>), Geometry>,
    source_cursor: usize,
    stack: SurfaceChunks<(AssetPreviewScanStep, Entity)>,
    parts: SurfaceChunks<Part>,
    /// 原扫描次序按根和作者图元索引；骨架显示不必每帧遍历整份图元表。
    surface_entities: BTreeMap<(Entity, usize, usize), Entity>,
    retiring: SurfaceChunks<Part>,
    retiring_path: Option<RetiringPath>,
    retiring_inflight: bool,
    hierarchy: Option<WeightHierarchyTicket>,
    retiring_hierarchy: Option<WeightHierarchyTicket>,
    lease_revision: u64,
    pose_parts: HashMap<Entity, Vec<(Entity, Geometry)>>,
    scan_epoch: u64,
    heat_material: Option<Handle<StandardMaterial>>,
    applied: Option<(u64, bool, bool)>,
}

impl WeightPreview {
    pub(super) fn hierarchy_current(&self, watch: Option<&HierarchyWatch>) -> bool {
        self.hierarchy_ticket(watch).is_some()
    }

    pub(super) fn hierarchy_ticket(&self, watch: Option<&HierarchyWatch>) -> Option<WeightHierarchyTicket> {
        self.hierarchy.filter(|ticket| watch.is_some_and(|watch| watch.weight_current(*ticket)))
    }

    #[cfg(test)]
    pub(super) fn with_test_hierarchy(ticket: WeightHierarchyTicket) -> Self {
        Self { hierarchy: Some(ticket), ..default() }
    }

    pub(super) fn baseline(&self, surface: usize) -> Option<Handle<Mesh>> {
        self.baseline.get(&surface).cloned()
    }

    /// 新句柄表在后台和逐帧登记中备齐；发布帧只交换完整表并在后台回收旧表。
    pub(super) fn replace_baselines(&mut self, complete: HashMap<usize, Handle<Mesh>>, key: &Key, revision: u64,
        retirement: Option<&mut feathrise_editor_core::retirement::AuthoringRetirement>) {
        let retired = std::mem::replace(&mut self.baseline, complete);
        self.baseline_key = Some(key.clone());
        self.baseline_revision = revision;
        if retired.capacity() != 0 { retire(retired, retirement); }
    }
    fn restore(&mut self, commands: &mut Commands, mut retirement: Option<&mut feathrise_editor_core::retirement::AuthoringRetirement>) {
        debug_assert!(self.retiring.is_empty());
        debug_assert!(self.retiring_path.is_none() && !self.retiring_inflight);
        debug_assert!(self.retiring_hierarchy.is_none());
        self.retiring = std::mem::take(&mut self.parts);
        self.retiring_hierarchy = self.hierarchy.take();
        let stack = std::mem::take(&mut self.stack);
        let pose_parts = std::mem::take(&mut self.pose_parts);
        let surface_entities = std::mem::take(&mut self.surface_entities);
        if !stack.is_empty() || !pose_parts.is_empty() || !surface_entities.is_empty() {
            retire((stack, pose_parts, surface_entities), retirement.as_deref_mut());
        }
        self.lease_revision = self.lease_revision.wrapping_add(1);
        self.scan_epoch = self.scan_epoch.wrapping_add(1);
        self.applied = None;
        self.restore_batch(commands);
    }

    /// 源版本切换只保留一套待恢复表；新版本须等这些命令执行后再认领实体。
    fn restore_batch(&mut self, commands: &mut Commands) {
        if self.retiring_hierarchy.is_some() {
            if !self.retiring_inflight {
                self.retiring_inflight = true;
                commands.queue(advance_retirement);
            }
            return;
        }
        let mut batch = Vec::with_capacity(self.retiring.len().min(NODES_PER_FRAME));
        for _ in 0..NODES_PER_FRAME {
            let Some(part) = self.retiring.pop() else { break; };
            batch.push(part);
        }
        if !batch.is_empty() {
            commands.queue(move |world: &mut World| {
                // 按批分隔其他写入，避免每个图元都推进 Bevy 的有限宽度 change tick。
                world.increment_change_tick();
                for part in batch { restore_part(world, part); }
                world.increment_change_tick();
            });
        }
    }

    /// 同一 Mesh 可以由不同节点以不同 skin 引用；候选表面沿用原节点但不能重复登记。
    fn source_geometry(&self, identity: &SurfaceIdentity, entity: Entity, mesh: AssetId<Mesh>, skinned: bool) -> Option<Geometry> {
        let source = identity.resolve(entity).filter(|source| source.original == entity)?;
        let geometry = *self.sources.get(&(skinned.then_some(source.node_index), source.index, mesh))?;
        (skinned == matches!(geometry, Geometry::Skin(_))).then_some(geometry)
    }

    /// 与逐帧来源扫描同批登记，完整保留同一图元可能存在的多个实体及其扫描次序。
    fn record_part(&mut self, part: Part) {
        self.surface_entities.insert((part.root, part.surface, self.parts.len()), part.entity);
        self.parts.push(part, NODES_PER_FRAME);
    }

    pub fn pose_parts(
        &self,
        key: &Key,
        root: Entity,
    ) -> Option<(u64, &[(Entity, Geometry)])> {
        if self.key.as_ref() != Some(key) || !self.stack.is_empty() || self.applied.is_none() {
            return None;
        }
        Some((self.scan_epoch, self.pose_parts.get(&root)?.as_slice()))
    }

    pub(super) fn surface_entities(
        &self,
        key: &Key,
        surface: usize,
        root: Entity,
    ) -> impl Iterator<Item = Entity> + '_ {
        let matches = self.key.as_ref() == Some(key);
        // 查找不再随无关图元线性增长；同一图元的重复实体仍按扫描次序返回。
        self.surface_entities.range((root, surface, 0)..=(root, surface, usize::MAX))
            .filter_map(move |(_, entity)| matches.then_some(*entity))
    }
}

/// 只在实际执行延迟命令时读取父链；验证跨帧时，以共享 watcher 的事件代次撤销旧路径。
fn advance_retirement(world: &mut World) {
    let Some((ticket, mut parts, mut path)) = world.get_resource_mut::<WeightPreview>().and_then(|mut draw| {
        let ticket = draw.retiring_hierarchy?;
        draw.retiring_inflight.then(|| (ticket, std::mem::take(&mut draw.retiring), draw.retiring_path.take()))
    }) else { return };
    world.increment_change_tick();
    for _ in 0..NODES_PER_FRAME {
        let revision = world.get_resource::<HierarchyWatch>().and_then(|watch| watch.weight_revision(ticket));
        if path.is_none() {
            let Some(part) = parts.pop() else { break };
            if !modified(&part) || revision.is_none() {
                abandon_part(world, part);
                continue;
            }
            path = Some(RetiringPath { node: part.entity, part, revision: revision.unwrap() });
        }
        let Some(revision) = revision else {
            abandon_part(world, path.take().unwrap().part);
            continue;
        };
        let pending = path.as_mut().unwrap();
        if pending.revision != revision {
            pending.node = pending.part.entity;
            pending.revision = revision;
        }
        let node = pending.node;
        let unchanged = world.get_resource::<HierarchyWatch>()
            .is_some_and(|watch| watch.weight_node_unchanged(ticket, node));
        let exists = world.get_entity(node).is_ok()
            && world.get::<bevy::ecs::entity_disabling::Disabled>(node).is_none();
        let parent = world.get::<ChildOf>(node).map(ChildOf::parent);
        if !unchanged || !exists || node == pending.part.entity && parent != pending.part.parent {
            abandon_part(world, path.take().unwrap().part);
            continue;
        }
        let root = pending.part.root;
        let complete = node == root || world.get_resource::<HierarchyWatch>()
            .is_some_and(|watch| watch.weight_current(ticket));
        if complete {
            let part = path.take().unwrap().part;
            restore_part_guarded(world, part, |world| world.get_resource::<HierarchyWatch>()
                .and_then(|watch| watch.weight_revision(ticket)) == Some(revision));
            continue;
        }
        if let Some(parent) = parent { pending.node = parent; }
        else { abandon_part(world, path.take().unwrap().part); }
    }
    world.increment_change_tick();
    let finished = parts.is_empty() && path.is_none();
    let still_owned = world.get_resource::<WeightPreview>().is_some_and(|draw|
        draw.retiring_inflight && draw.retiring_hierarchy == Some(ticket));
    if still_owned {
        let mut draw = world.resource_mut::<WeightPreview>();
        draw.retiring_inflight = false;
        if !finished {
            draw.retiring_path = path;
            draw.retiring = parts;
            return;
        }
        draw.retiring_hierarchy = None;
    }
    if !parts.is_empty() || path.is_some() {
        let mut retirement = world.get_resource_mut::<feathrise_editor_core::retirement::AuthoringRetirement>();
        retire((parts, path), retirement.as_deref_mut());
    }
    end_weight_hierarchy_watch(world, ticket);
}

fn batch_current(world: &World, lease: u64, revision: (u64, bool, bool)) -> bool {
    world.get_resource::<WeightPreview>().is_some_and(|draw| {
        draw.lease_revision == lease && draw.applied == Some(revision)
            && draw.hierarchy.is_none_or(|ticket| world.get_resource::<HierarchyWatch>()
                .is_some_and(|watch| watch.weight_current(ticket)))
    })
}

fn queue_apply_batch(commands: &mut Commands, batch: Vec<(Part, Part)>, revision: (u64, bool, bool)) {
    if batch.is_empty() { return; }
    commands.queue(move |world: &mut World| {
        // 同一有限批次在独占 World 下顺序写入；同步观察器仍可能改写批内其他部件。
        let mut failed = None;
        for (before, after) in batch {
            if failed.is_some() { continue; }
            // 每个部件单独使用变更代次，才能识别观察器对前后部件的同句柄接管。
            world.increment_change_tick();
            if !apply_part_guarded(world, &before, &after,
                |world| batch_current(world, before.lease, revision)) {
                failed = Some(before.lease);
            }
        }
        world.increment_change_tick();
        if let Some(lease) = failed && let Some(mut draw) = world.get_resource_mut::<WeightPreview>()
            && draw.lease_revision == lease && draw.applied == Some(revision)
        {
            // 来源在命令排队后被接管，撤销可见凭据并重新扫描，而不是覆盖新所有者。
            draw.applied = None;
            draw.ready_revision = draw.ready_revision.wrapping_add(1);
            draw.scan_epoch = draw.scan_epoch.wrapping_add(1);
        }
    });
}

pub(super) fn ready(
    event: On<WorldInstanceReady>,
    target: Target,
    state: Res<WeightEditor>,
    binding: Option<Res<WeightBinding>>,
    mut draw: ResMut<WeightPreview>,
) {
    let Some(session) = state
        .session
        .as_ref()
        .filter(|session| target.matches(&session.key))
    else {
        return;
    };
    if session.owner.root == event.entity
        || binding.as_ref().is_some_and(|binding| {
            binding
                .weight_roots(&session.key.path)
                .contains(&Some(event.entity))
        })
    {
        draw.ready_revision = draw.ready_revision.wrapping_add(1);
    }
}

pub(super) fn update(
    mut commands: Commands,
    target: Target,
    state: Res<WeightEditor>,
    sidebar: Res<SceneEditorSidebarState>,
    animation: Option<Res<AnimationEditorState>>,
    binding: Option<Res<WeightBinding>>,
    gltfs: Option<Res<Assets<Gltf>>>,
    gltf_meshes: Option<Res<Assets<GltfMesh>>>,
    mut materials: Option<ResMut<Assets<StandardMaterial>>>,
    children: Query<&Children>,
    nodes: Query<(Entity, Has<bevy::ecs::entity_disabling::Disabled>)>,
    identity: SurfaceIdentity,
    meshes: Query<(
        Ref<Mesh3d>,
        Option<Ref<MeshMaterial3d<StandardMaterial>>>,
        Has<SkinnedMesh>,
    )>,
    mut draw: ResMut<WeightPreview>,
    mut retirement: Option<ResMut<feathrise_editor_core::retirement::AuthoringRetirement>>,
    mut hierarchy: Option<ResMut<HierarchyWatch>>,
) {
    if !draw.retiring.is_empty() || draw.retiring_path.is_some() || draw.retiring_inflight {
        draw.restore_batch(&mut commands);
        return; // 等本批延迟恢复真正执行，才能让新来源认领同一实体。
    }
    let session = state
        .session
        .as_ref()
        .filter(|session| target.matches(&session.key) && target.projection_ready(session) && !session.stale
            && !super::systems::source_conflict(animation.as_deref(), session));
    let Some(session) = session else {
        if draw.key.take().is_some() {
            draw.restore(&mut commands, retirement.as_deref_mut());
            let sources = std::mem::take(&mut draw.sources);
            if !sources.is_empty() { retire(sources, retirement.as_deref_mut()); }
            draw.source_cursor = 0;
            draw.source_gltf = None;
            draw.roots = [None; 3];
        }
        if state.session.is_none() {
            let baseline = std::mem::take(&mut draw.baseline);
            if baseline.capacity() != 0 { retire(baseline, retirement.as_deref_mut()); }
            draw.baseline_key = None;
        }
        return;
    };
    if draw.baseline_key.as_ref() != Some(&session.key) || draw.baseline_revision != state.baseline_revision {
        let baseline = std::mem::take(&mut draw.baseline);
        if baseline.capacity() != 0 { retire(baseline, retirement.as_deref_mut()); }
        draw.baseline_key = Some(session.key.clone());
        draw.baseline_revision = state.baseline_revision;
    }
    let model = Some(session.owner.root);
    let [first, second] = binding
        .as_ref()
        .filter(|binding| target.pose_projection_ready(&session.source, binding))
        .map_or([None; 2], |binding| binding.weight_roots(&session.key.path));
    let roots = [model, first, second];
    if draw.hierarchy.is_some_and(|ticket| hierarchy.as_ref().is_none_or(|watch| !watch.weight_current(ticket))) {
        draw.ready_revision = draw.ready_revision.wrapping_add(1);
    }
    let changed_source = draw.key.as_ref() != Some(&session.key) || draw.source_gltf.as_ref() != Some(&session.gltf);
    if changed_source || draw.roots != roots || draw.scanned_ready != draw.ready_revision {
        draw.restore(&mut commands, retirement.as_deref_mut());
        if !draw.retiring.is_empty() || draw.retiring_path.is_some() || draw.retiring_inflight { return; }
        draw.key = Some(session.key.clone());
        draw.source_gltf = Some(session.gltf.clone());
        draw.roots = roots;
        draw.scanned_ready = draw.ready_revision;
        for root in roots.into_iter().flatten() {
            draw.stack.push((AssetPreviewScanStep::Visit(root), root), NODES_PER_FRAME);
        }
        if changed_source {
            let sources = std::mem::take(&mut draw.sources);
            if !sources.is_empty() { retire(sources, retirement.as_deref_mut()); }
            draw.source_cursor = 0;
        }
        return; // 等原组件归位，避免将上个版本的私有句柄误当成原始图元。
    }
    let Some(ticket) = draw.hierarchy else {
        if hierarchy.is_some() {
            let lease = draw.lease_revision;
            commands.queue(move |world: &mut World| {
                let wanted = world.get_resource::<WeightPreview>().is_some_and(|draw|
                    draw.lease_revision == lease && draw.key.is_some() && draw.hierarchy.is_none());
                if !wanted { return; }
                let Some(ticket) = begin_weight_hierarchy_watch(world) else { return; };
                if let Some(mut draw) = world.get_resource_mut::<WeightPreview>() { draw.hierarchy = Some(ticket); }
                else { end_weight_hierarchy_watch(world, ticket); }
            });
        }
        return;
    };
    let Some(watch) = hierarchy.as_deref_mut() else { return };
    let skinned = session.doc.surface_count();
    let source_count = skinned + session.doc.rigid_count();
    if draw.source_cursor < source_count {
        let Some(gltf) = gltfs.as_ref().and_then(|assets| assets.get(&session.gltf)) else {
            return;
        };
        let Some(assets) = gltf_meshes else { return };
        let end = (draw.source_cursor + NODES_PER_FRAME).min(source_count);
        while draw.source_cursor < end {
            let index = draw.source_cursor;
            let (node, mesh, primitive, geometry) = if index < skinned {
                let part = session.doc.surface(index);
                (Some(part.node), part.mesh, part.primitive, Geometry::Skin(index))
            } else {
                let index = index - skinned;
                let (mesh, primitive) = session.doc.rigid_primitive(index);
                (None, mesh, primitive, Geometry::Rigid(index))
            };
            let Some(mesh) = gltf.meshes.get(mesh).and_then(|handle| assets.get(handle)) else {
                return;
            };
            let primitive_index = primitive;
            let Some(primitive) = mesh.primitives.get(primitive_index) else {
                return;
            };
            if let Geometry::Skin(surface) = geometry {
                draw.baseline.entry(surface).or_insert_with(|| primitive.mesh.clone());
            }
            draw.sources.insert((node, primitive_index, primitive.mesh.id()), geometry);
            draw.source_cursor += 1;
        }
        if draw.source_cursor < source_count {
            return;
        }
    }
    // 同源内嵌动作暂停时，热力网格可沿用实际可见容器的 SkinnedMesh 与当前关节。
    // 动作帧画笔按已显示姿态拾取，普通顶点选择仍从静置姿势进入。
    let embedded_heat = animation.as_ref().is_some_and(|animation|
        animation.embedded_motion && !animation.playing);
    // 已松手的姿态笔画仍要核对同一实际 Mesh；仅该笔结束或取消后再按新侧栏撤去热图。
    let finishing_pose = state.stroke.as_ref().is_some_and(|stroke|
        stroke.released && !stroke.cancelled && stroke.problem.is_some());
    let heat = (sidebar.right == EditorRightSidebarTab::Weights || finishing_pose)
        && session.heat
        && !session.original
        && (embedded_heat || animation.as_ref().is_none_or(|animation| !animation.weight_motion_active()));
    if heat && draw.heat_material.is_none() {
        let Some(materials) = materials.as_deref_mut() else {
            return;
        };
        draw.heat_material = Some(materials.add(StandardMaterial {
            unlit: true,
            base_color: Color::WHITE,
            cull_mode: None,
            ..default()
        }));
    }
    let mut added = false;
    for _ in 0..NODES_PER_FRAME {
        let Some((step, root)) = draw.stack.pop() else {
            break;
        };
        let entity = match step {
            AssetPreviewScanStep::Visit(entity) => entity,
            AssetPreviewScanStep::Child(parent, index) => {
                if let Some(child) = children.get(parent).ok().and_then(|list| list.get(index)).copied() {
                    if identity.parent(child) != Some(parent) {
                        draw.ready_revision = draw.ready_revision.wrapping_add(1);
                        return;
                    }
                    draw.stack.push((AssetPreviewScanStep::Child(parent, index + 1), root), NODES_PER_FRAME);
                    draw.stack.push((AssetPreviewScanStep::Visit(child), root), NODES_PER_FRAME);
                }
                continue;
            }
        };
        let Ok((_, disabled)) = nodes.get(entity) else {
            draw.ready_revision = draw.ready_revision.wrapping_add(1);
            return;
        };
        if !watch.watch_weight_ancestor(ticket, entity) {
            draw.ready_revision = draw.ready_revision.wrapping_add(1);
            return;
        }
        // 与原节点扫描一致，不穿过已停用实体；重新启用会使已登记的层级票据失效。
        if disabled { continue; }
        // 与预览节点扫描共用逐子节点游标；深层和宽层都受同一每帧预算约束。
        draw.stack.push((AssetPreviewScanStep::Child(entity, 0), root), NODES_PER_FRAME);
        if let Ok((mesh, material, skinned)) = meshes.get(entity)
            && let Some(geometry) = draw.source_geometry(&identity, entity, mesh.0.id(), skinned)
        {
            if !watch.watch_weight_primitive(ticket, entity) {
                draw.ready_revision = draw.ready_revision.wrapping_add(1);
                return;
            }
            draw.pose_parts
                .entry(root)
                .or_default()
                .push((entity, geometry));
            let Geometry::Skin(surface) = geometry else {
                continue;
            };
            let source_mesh_tick = mesh.last_changed();
            let source_material_tick = material.as_ref().map(|material| material.last_changed());
            let material = material.map(|material| material.0.clone());
            let parent = identity.parent(entity);
            let lease = draw.lease_revision;
            draw.record_part(Part {
                entity,
                root,
                parent,
                lease,
                surface,
                original_mesh: mesh.0.clone(),
                original_material: material.clone(),
                source_mesh_tick,
                source_material_tick,
                current_mesh: mesh.0.clone(),
                current_material: material,
            });
            added = true;
        }
    }
    if !draw.stack.is_empty() {
        return;
    }
    let revision = (state.revision, heat, embedded_heat);
    if !added && draw.applied == Some(revision) {
        return;
    }
    let heat_material = draw.heat_material.clone();
    let skin = session.doc.surface(session.surface).skin.index;
    let heatmap = session.heatmap.as_ref().filter(|map| heat && map.skin == skin);
    let draw = &mut *draw;
    let baseline = &draw.baseline;
    let mut changed = added;
    let mut batch = Vec::with_capacity(NODES_PER_FRAME);
    for part in draw.parts.iter_mut() {
        // 共用蒙皮的图元随可见姿态一起着色，普通工程动作使用各自的草稿权重。
        let heat_mesh = heatmap.filter(|_| Some(part.root) == model || embedded_heat)
            .and_then(|map| map.meshes.get(&part.surface));
        let draft = (!session.original)
            .then(|| session.drafts[part.surface].shaded.as_ref())
            .flatten();
        let mesh = if session.original {
            baseline.get(&part.surface).unwrap_or(&part.original_mesh)
        } else {
            heat_mesh.or(draft).unwrap_or(&part.original_mesh)
        };
        let material = if heat_mesh.is_some() {
            heat_material.as_ref()
        } else {
            part.original_material.as_ref()
        };
        let before = part.clone();
        if &part.current_mesh != mesh {
            part.current_mesh = mesh.clone();
            changed = true;
        }
        if part.current_material.as_ref() != material {
            part.current_material = material.cloned();
            changed = true;
        }
        if before.current_mesh != part.current_mesh || before.current_material != part.current_material {
            let after = part.clone();
            batch.push((before, after));
            if batch.len() == NODES_PER_FRAME {
                queue_apply_batch(&mut commands, std::mem::replace(&mut batch, Vec::with_capacity(NODES_PER_FRAME)), revision);
            }
        }
    }
    queue_apply_batch(&mut commands, batch, revision);
    // 捕获中的动作帧必须认领实际显示网格；草稿/热图替换会撤销旧结果。
    if changed { draw.scan_epoch = draw.scan_epoch.wrapping_add(1); }
    draw.applied = Some(revision);
}

#[cfg(test)]
mod tests {
    use super::*;
    use bevy::{ecs::world::CommandQueue, mesh::PrimitiveTopology};

    #[cfg(feature = "validation")]
    #[test]
    fn displayed_surface_must_be_the_visible_edited_part_in_the_actual_root() {
        let mut world = World::new();
        let root = world.spawn_empty().id();
        let other = world.spawn_empty().id();
        let meshes = Assets::<Mesh>::default();
        let expected = meshes.reserve_handle();
        let wrong = meshes.reserve_handle();
        let entity = world.spawn((Mesh3d(expected.clone()), InheritedVisibility::VISIBLE, ChildOf(root))).id();
        let part = Part { entity, root, parent: Some(root), lease: 0, surface: 1, original_mesh: wrong.clone(), original_material: None,
            source_mesh_tick: world.entity(entity).get_ref::<Mesh3d>().unwrap().last_changed(), source_material_tick: None,
            current_mesh: expected.clone(), current_material: None };
        assert!(!displayed_part(&world, &part, root, 0, &expected), "不能用同根其他图元冒充目标");
        assert!(!displayed_part(&world, &part, other, 1, &expected), "不能使用另一个动作容器");
        assert!(displayed_part(&world, &part, root, 1, &expected));
        world.entity_mut(entity).insert(InheritedVisibility::HIDDEN);
        assert!(!displayed_part(&world, &part, root, 1, &expected), "隐藏图元不能证明实际显示");
        world.entity_mut(entity).insert((InheritedVisibility::VISIBLE, Mesh3d(wrong)));
        assert!(!displayed_part(&world, &part, root, 1, &expected), "原始句柄不能冒充草稿");
        world.entity_mut(entity).insert((Mesh3d(expected.clone()), ChildOf(other)));
        assert!(!displayed_part(&world, &part, root, 1, &expected), "外部接管后的实体不能沿用旧根凭据");
    }

    #[cfg(feature = "validation")]
    #[test]
    fn settled_heat_requires_the_actual_current_mesh_material_revision_and_root() {
        use super::super::resources::HeatMap;

        let (mut world, mut session, _, _, _, _) = super::super::posed::tests::large_capture();
        let root = session.owner.root;
        world.entity_mut(root).insert(InheritedVisibility::VISIBLE);
        let meshes = Assets::<Mesh>::default();
        let original = meshes.reserve_handle();
        let heat = meshes.reserve_handle();
        let materials = Assets::<StandardMaterial>::default();
        let heat_material = materials.reserve_handle();
        let wrong_material = materials.reserve_handle();
        let entity = world.spawn((ChildOf(root), InheritedVisibility::VISIBLE,
            Mesh3d(heat.clone()), MeshMaterial3d(heat_material.clone()))).id();
        let skin = session.doc.surface(0).skin.index;
        session.heatmap = Some(HeatMap { skin, joint: session.joint, surface: 0,
            meshes: std::collections::BTreeMap::from([(0, heat.clone())]) });
        let key = session.key.clone();
        world.insert_resource(WeightEditor { session: Some(session), revision: 3, ..default() });
        world.insert_resource(WeightPreview { key: Some(key), applied: Some((3, true, true)),
            heat_material: Some(heat_material.clone()), parts: vec![Part { entity, root, parent: Some(root), lease: 0, surface: 0,
                original_mesh: original.clone(), original_material: None, current_mesh: heat.clone(),
                source_mesh_tick: Tick::new(0), source_material_tick: None,
                current_material: Some(heat_material.clone()) }].into(), ..default() });
        assert!(settled(&world, root), "当前热图不是原始 Mesh，但应按真实热图通过");
        world.entity_mut(entity).insert(Mesh3d(original));
        assert!(!settled(&world, root), "旧 Mesh 不能冒充热图");
        world.entity_mut(entity).insert((Mesh3d(heat), MeshMaterial3d(wrong_material)));
        assert!(!settled(&world, root), "错误材质不能冒充热图");
        world.entity_mut(entity).insert((MeshMaterial3d(heat_material), InheritedVisibility::HIDDEN));
        assert!(!settled(&world, root), "隐藏图元不能作为画面证据");
        world.entity_mut(entity).insert(InheritedVisibility::VISIBLE);
        world.resource_mut::<WeightEditor>().revision += 1;
        assert!(!settled(&world, root), "上一修订的热图不能冒充当前结果");
    }

    #[test]
    fn shared_mesh_uses_node_identity_and_rigid_geometry_without_adopting_candidates() {
        use bevy::ecs::system::SystemState;
        use feathrise_editor_animation_model::{
            surface::{CandidateSource, NodeSurfaceCandidate},
            types::{EmbeddedNodeIndex, EmbeddedPrimitive},
        };
        let mut world = World::new();
        let nodes: Vec<_> = [0, 3, 4, 7].into_iter()
            .map(|index| world.spawn(EmbeddedNodeIndex(index)).id()).collect();
        let original: Vec<_> = nodes.iter().map(|&node| world.spawn((
            EmbeddedPrimitive { index: 0, material: None, inverted: false }, ChildOf(node),
        )).id()).collect();
        let candidate_group = world.spawn((NodeSurfaceCandidate { node: nodes[0] }, ChildOf(nodes[0]))).id();
        let candidate = world.spawn((CandidateSource { group: candidate_group, original: original[0] },
            ChildOf(candidate_group))).id();
        let meshes = Assets::<Mesh>::default();
        let shared = meshes.reserve_handle().id();
        let unrelated = meshes.reserve_handle().id();
        let mut draw = WeightPreview::default();
        draw.sources.insert((Some(0), 0, shared), Geometry::Skin(0));
        draw.sources.insert((Some(3), 0, shared), Geometry::Skin(1));
        draw.sources.insert((None, 0, shared), Geometry::Rigid(0));
        let mut query = SystemState::<SurfaceIdentity>::new(&mut world);
        let identity = query.get(&world).unwrap();
        assert_eq!(draw.source_geometry(&identity, original[0], shared, true), Some(Geometry::Skin(0)));
        assert_eq!(draw.source_geometry(&identity, original[1], shared, true), Some(Geometry::Skin(1)));
        assert_eq!(draw.source_geometry(&identity, original[2], shared, false), Some(Geometry::Rigid(0)));
        assert_eq!(draw.source_geometry(&identity, original[3], shared, true), None);
        assert_eq!(draw.source_geometry(&identity, original[0], unrelated, true), None);
        assert_eq!(draw.source_geometry(&identity, candidate, shared, true), None);
    }

    #[test]
    fn restoring_weights_only_replaces_still_owned_meshes_and_materials() {
        let mut world = World::new();
        let mut meshes = Assets::<Mesh>::default();
        let mesh = || Mesh::new(PrimitiveTopology::TriangleList, default());
        let original = meshes.add(mesh());
        let edited = meshes.add(mesh());
        let newer = meshes.add(mesh());
        let mut materials = Assets::<StandardMaterial>::default();
        let original_material = materials.add(StandardMaterial::default());
        let heat = materials.add(StandardMaterial::default());
        let newer_material = materials.add(StandardMaterial::default());
        let owned = world.spawn((Mesh3d(original.clone()), MeshMaterial3d(original_material.clone()))).id();
        let replaced = world.spawn((Mesh3d(original.clone()), MeshMaterial3d(original_material.clone()))).id();
        let removed = world.spawn((Mesh3d(original.clone()), MeshMaterial3d(original_material.clone()))).id();
        let mut draw = WeightPreview::default();
        for entity in [owned, replaced, removed] {
            let before = Part { entity, root: entity, parent: None, lease: 0, surface: 0, original_mesh: original.clone(),
                original_material: Some(original_material.clone()), current_mesh: original.clone(),
                source_mesh_tick: world.entity(entity).get_ref::<Mesh3d>().unwrap().last_changed(),
                source_material_tick: world.entity(entity).get_ref::<MeshMaterial3d<StandardMaterial>>().map(|value| value.last_changed()),
                current_material: Some(original_material.clone()) };
            let mut after = before.clone();
            after.current_mesh = edited.clone();
            after.current_material = Some(heat.clone());
            world.increment_change_tick();
            assert!(apply_part(&mut world, &before, &after));
            world.increment_change_tick();
            draw.parts.push(after, NODES_PER_FRAME);
        }
        let mut queue = CommandQueue::default();
        draw.restore(&mut Commands::new(&mut queue, &world), None);
        // 验证实际延迟命令：入队后其他系统可以替换或删除实体。
        world.entity_mut(replaced).insert((Mesh3d(newer.clone()), MeshMaterial3d(newer_material.clone())));
        world.despawn(removed);
        queue.apply(&mut world);
        assert_eq!(world.get::<Mesh3d>(owned).unwrap().0, original);
        assert_eq!(world.get::<MeshMaterial3d<StandardMaterial>>(owned).unwrap().0, original_material);
        assert_eq!(world.get::<Mesh3d>(replaced).unwrap().0, newer);
        assert_eq!(world.get::<MeshMaterial3d<StandardMaterial>>(replaced).unwrap().0, newer_material);
        assert!(world.get_entity(removed).is_err());
    }

    #[test]
    fn restoring_weights_never_splits_a_mesh_and_material_taken_over_by_another_owner() {
        let mut world = World::new();
        let meshes = Assets::<Mesh>::default();
        let original = meshes.reserve_handle();
        let edited = meshes.reserve_handle();
        let materials = Assets::<StandardMaterial>::default();
        let original_material = materials.reserve_handle();
        let heat = materials.reserve_handle();
        let foreign = materials.reserve_handle();
        let root = world.spawn_empty().id();
        let entity = world.spawn((ChildOf(root), Mesh3d(original.clone()), MeshMaterial3d(original_material.clone()))).id();
        let before = Part { entity, root, parent: Some(root), lease: 3, surface: 0, original_mesh: original.clone(),
            original_material: Some(original_material.clone()), current_mesh: original,
            source_mesh_tick: world.entity(entity).get_ref::<Mesh3d>().unwrap().last_changed(),
            source_material_tick: world.entity(entity).get_ref::<MeshMaterial3d<StandardMaterial>>().map(|value| value.last_changed()),
            current_material: Some(original_material) };
        let mut after = before.clone();
        after.current_mesh = edited.clone();
        after.current_material = Some(heat);
        world.increment_change_tick();
        assert!(apply_part(&mut world, &before, &after));
        world.increment_change_tick();
        // 材质被新所有者接管时，不能只回滚网格造成混合版本。
        world.entity_mut(entity).insert(MeshMaterial3d(foreign.clone()));
        restore_part(&mut world, after);
        assert_eq!(world.get::<Mesh3d>(entity).unwrap().0, edited);
        assert_eq!(world.get::<MeshMaterial3d<StandardMaterial>>(entity).unwrap().0, foreign);
        assert!(world.get::<PreviewLease>(entity).is_none());
    }
}
