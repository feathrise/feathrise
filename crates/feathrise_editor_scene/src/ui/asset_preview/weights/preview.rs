//! 私有网格替换仅作用于当前预览根与两个动作容器。A/B 对照复用已发布姿态。

use feathrise_editor_glb_model::weights::Geometry;
use super::super::animation::{AnimationEditorState, WeightBinding};
use super::{
    resources::{Key, WeightEditor},
    systems::Target,
};
use crate::ui::sidebars::{EditorRightSidebarTab, SceneEditorSidebarState};
use bevy::{
    gltf::{Gltf, GltfMesh},
    mesh::skinning::SkinnedMesh,
    prelude::*,
    world_serialization::WorldInstanceReady,
};
use std::collections::HashMap;

const NODES_PER_FRAME: usize = 128;

#[cfg(feature = "validation")]
pub(super) fn heat_covers_skin(world: &World) -> bool {
    let draw = world.resource::<WeightPreview>();
    let state = world.resource::<WeightEditor>();
    let preview = world.resource::<super::super::AssetPreviewState>();
    let (Some(session), Some(material)) =
        (state.session.as_ref(), draw.heat_material.as_ref())
    else {
        return false;
    };
    use super::super::animation::AnimationPreviewRuntime;
    let root = world.get_resource::<AnimationPreviewRuntime>().zip(world.get_resource::<WeightBinding>())
        .and_then(|(runtime, binding)| runtime.weight_frame_root(binding, &session.key.path))
        .or_else(|| preview.scene_root());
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
                part.surface == index && Some(part.root) == root
                    && world.get::<InheritedVisibility>(part.entity).is_some_and(|v| v.get())
                    && world.get::<Mesh3d>(part.entity).is_some_and(|mesh| &mesh.0 == expected_mesh)
                    && world.get::<MeshMaterial3d<StandardMaterial>>(part.entity)
                        .is_some_and(|actual| &actual.0 == material)
            })
        })
}

#[cfg(feature = "validation")]
pub(super) fn drawn(world: &World, root: Entity, original: bool) -> bool {
    let draw = world.resource::<WeightPreview>();
    let state = world.resource::<WeightEditor>();
    let Some(session) = state.session.as_ref() else {
        return false;
    };
    draw.parts.iter().any(|part| {
        let Some(actual) = world.get::<Mesh3d>(part.entity) else {
            return false;
        };
        let expected = if original {
            draw.baseline.get(&part.surface).unwrap_or(&part.original_mesh)
        } else {
            session.drafts[part.surface].shaded.as_ref().unwrap_or(&part.original_mesh)
        };
        if &actual.0 != expected {
            return false;
        }
        let mut entity = part.entity;
        for _ in 0..128 {
            if entity == root {
                return true;
            }
            let Some(parent) = world.get::<ChildOf>(entity) else {
                return false;
            };
            entity = parent.parent();
        }
        false
    })
}

struct Part {
    entity: Entity,
    root: Entity,
    surface: usize,
    original_mesh: Handle<Mesh>,
    original_material: Option<Handle<StandardMaterial>>,
    current_mesh: Handle<Mesh>,
    current_material: Option<Handle<StandardMaterial>>,
}

fn restore_part(world: &mut World, part: Part) {
    let Ok(mut entity) = world.get_entity_mut(part.entity) else { return; };
    // 其他编辑器可能已在命令排队后换代；只撤回仍由权重预览持有的句柄。
    if part.current_mesh != part.original_mesh
        && entity.get::<Mesh3d>().is_some_and(|mesh| mesh.0 == part.current_mesh)
    {
        entity.insert(Mesh3d(part.original_mesh));
    }
    if part.current_material != part.original_material
        && entity.get::<MeshMaterial3d<StandardMaterial>>().map(|material| &material.0)
            == part.current_material.as_ref()
    {
        if let Some(material) = part.original_material {
            entity.insert(MeshMaterial3d(material));
        } else {
            entity.remove::<MeshMaterial3d<StandardMaterial>>();
        }
    }
}

#[derive(Resource, Default)]
pub(super) struct WeightPreview {
    key: Option<Key>,
    source_gltf: Option<Handle<Gltf>>,
    baseline_key: Option<Key>,
    baseline_revision: u64,
    baseline: HashMap<usize, Handle<Mesh>>,
    roots: [Option<Entity>; 3],
    ready_revision: u64,
    scanned_ready: u64,
    sources: HashMap<AssetId<Mesh>, Geometry>,
    source_cursor: usize,
    stack: Vec<(Entity, Entity, usize)>,
    parts: Vec<Part>,
    pose_parts: HashMap<Entity, Vec<(Entity, Geometry)>>,
    scan_epoch: u64,
    heat_material: Option<Handle<StandardMaterial>>,
    applied: Option<(u64, bool, bool)>,
}

impl WeightPreview {
    fn restore(&mut self, commands: &mut Commands) {
        for part in self.parts.drain(..) {
            commands.queue(move |world: &mut World| restore_part(world, part));
        }
        self.stack.clear();
        self.pose_parts.clear();
        self.scan_epoch = self.scan_epoch.wrapping_add(1);
        self.applied = None;
    }

    pub(super) fn pose_parts(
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
    ) -> impl Iterator<Item = Entity> + '_ {
        let matches = self.key.as_ref() == Some(key);
        // 静置和两个动作容器已经按当前模型登记，无需遍历场景层级或刚性附件。
        self.parts
            .iter()
            .filter(move |part| matches && part.surface == surface)
            .map(|part| part.entity)
    }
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
    if session.root() == event.entity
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
    meshes: Query<(
        &Mesh3d,
        Option<&MeshMaterial3d<StandardMaterial>>,
        Has<SkinnedMesh>,
    )>,
    mut draw: ResMut<WeightPreview>,
) {
    let session = state
        .session
        .as_ref()
        .filter(|session| target.matches(&session.key) && target.projection_ready(session) && !session.stale
            && !target.source_conflict(animation.as_deref(), session));
    let Some(session) = session else {
        if draw.key.take().is_some() {
            draw.restore(&mut commands);
            draw.sources.clear();
            draw.source_cursor = 0;
            draw.source_gltf = None;
            draw.roots = [None; 3];
        }
        if state.session.is_none() {
            draw.baseline.clear();
            draw.baseline_key = None;
        }
        return;
    };
    if draw.baseline_key.as_ref() != Some(&session.key) || draw.baseline_revision != state.baseline_revision {
        draw.baseline.clear();
        draw.baseline_key = Some(session.key.clone());
        draw.baseline_revision = state.baseline_revision;
    }
    let model = Some(session.root());
    let [first, second] = binding
        .as_ref()
        .filter(|binding| session.asset_source().is_some_and(|(source, _)| target.pose_projection_ready(source, binding)))
        .map_or([None; 2], |binding| binding.weight_roots(&session.key.path));
    let roots = [model, first, second];
    let changed_source = draw.key.as_ref() != Some(&session.key) || draw.source_gltf.as_ref() != Some(&session.gltf);
    if changed_source || draw.roots != roots || draw.scanned_ready != draw.ready_revision {
        draw.restore(&mut commands);
        draw.key = Some(session.key.clone());
        draw.source_gltf = Some(session.gltf.clone());
        draw.roots = roots;
        draw.scanned_ready = draw.ready_revision;
        draw.stack
            .extend(roots.into_iter().flatten().map(|root| (root, root, 0)));
        if changed_source {
            draw.sources.clear();
            draw.source_cursor = 0;
        }
        return; // 等原组件归位，避免将上个版本的私有句柄误当成原始图元。
    }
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
            let (mesh, primitive, geometry) = if index < skinned {
                let part = session.doc.surface(index);
                (part.mesh, part.primitive, Geometry::Skin(index))
            } else {
                let index = index - skinned;
                let (mesh, primitive) = session.doc.rigid_primitive(index);
                (mesh, primitive, Geometry::Rigid(index))
            };
            let Some(mesh) = gltf.meshes.get(mesh).and_then(|handle| assets.get(handle)) else {
                return;
            };
            let Some(primitive) = mesh.primitives.get(primitive) else {
                return;
            };
            if let Geometry::Skin(surface) = geometry {
                draw.baseline.entry(surface).or_insert_with(|| primitive.mesh.clone());
            }
            draw.sources.insert(primitive.mesh.id(), geometry);
            draw.source_cursor += 1;
        }
        if draw.source_cursor < source_count {
            return;
        }
    }
    // 同源内嵌动作暂停时，热力网格可沿用实际可见容器的 SkinnedMesh 与当前关节。
    // 顶点拾取和画笔仍从原静置姿势进入。
    let embedded_heat = session.asset_source().is_some() && animation.as_ref().is_some_and(|animation|
        animation.embedded_motion && !animation.playing);
    let heat = sidebar.right == EditorRightSidebarTab::Weights
        && session.heat
        && !session.original
        && (embedded_heat || session.asset_source().is_none()
            || animation.as_ref().is_none_or(|animation| !animation.weight_motion_active()));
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
        let Some((entity, root, depth)) = draw.stack.pop() else {
            break;
        };
        if depth < 128
            && let Ok(list) = children.get(entity)
        {
            draw.stack
                .extend(list.iter().map(|child| (child, root, depth + 1)));
        }
        if let Ok((mesh, material, skinned)) = meshes.get(entity)
            && let Some(&geometry) = draw.sources.get(&mesh.0.id())
            && skinned == matches!(geometry, Geometry::Skin(_))
        {
            draw.pose_parts
                .entry(root)
                .or_default()
                .push((entity, geometry));
            let Geometry::Skin(surface) = geometry else {
                continue;
            };
            let material = material.map(|material| material.0.clone());
            draw.parts.push(Part {
                entity,
                root,
                surface,
                original_mesh: mesh.0.clone(),
                original_material: material.clone(),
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
    for part in &mut draw.parts {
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
        if &part.current_mesh != mesh {
            commands
                .entity(part.entity)
                .try_insert(Mesh3d(mesh.clone()));
            part.current_mesh = mesh.clone();
        }
        if part.current_material.as_ref() != material {
            if let Some(material) = material {
                commands
                    .entity(part.entity)
                    .try_insert(MeshMaterial3d(material.clone()));
            } else {
                commands
                    .entity(part.entity)
                    .try_remove::<MeshMaterial3d<StandardMaterial>>();
            }
            part.current_material = material.cloned();
        }
    }
    draw.applied = Some(revision);
}

#[cfg(test)]
mod tests {
    use super::*;
    use bevy::{ecs::world::CommandQueue, mesh::PrimitiveTopology};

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
        let owned = world.spawn((Mesh3d(edited.clone()), MeshMaterial3d(heat.clone()))).id();
        let replaced = world.spawn((Mesh3d(edited.clone()), MeshMaterial3d(heat.clone()))).id();
        let removed = world.spawn((Mesh3d(edited.clone()), MeshMaterial3d(heat.clone()))).id();
        let mut draw = WeightPreview::default();
        for entity in [owned, replaced, removed] {
            draw.parts.push(Part { entity, root: entity, surface: 0, original_mesh: original.clone(),
                original_material: Some(original_material.clone()), current_mesh: edited.clone(),
                current_material: Some(heat.clone()) });
        }
        let mut queue = CommandQueue::default();
        draw.restore(&mut Commands::new(&mut queue, &world));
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
}
