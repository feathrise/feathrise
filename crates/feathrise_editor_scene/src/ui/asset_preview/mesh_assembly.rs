//! 植被模型是跨文件的图元组合。中央画布与串行缩略图使用同一套加载、变换和材质适配。
use super::{
    model::include_transformed_aabb,
    subassets::{HOT_RELOAD_EVENTS_PER_FRAME, advance_primitive_bounds, asset_ready},
    types::*,
};
use feathrise_editor_core::PresetWorkspaceState;
use crate::{
    components::SceneEditorOwnedEntity,
    ui::vegetation_preset_editor::MeshPreview,
};
use bevy::{
    asset::{AssetPath, UntypedAssetId, UntypedHandle},
    camera::{
        primitives::Aabb,
        visibility::{NoAutoAabb, RenderLayers},
    },
    gltf::Gltf,
    gizmos::config::{GizmoConfigGroup, GizmoConfigStore},
    light::NotShadowCaster,
    prelude::*,
    render::render_resource::Face,
};
use feathrise_scene_content::{MeshPresetAlphaMode, MeshPresetMaterialOverrides, VegetationPresetCollision};
use std::collections::{HashMap, HashSet};

/// 源文件换代时同时撤销当前组合与各档快照。建立强引用可避免私有材质副本提前释放其源材质。
#[derive(Resource, Default)]
pub(in crate::ui) struct Sources {
    owner: Option<(u64, u64)>,
    assets: HashMap<UntypedAssetId, UntypedHandle>,
    failed: HashSet<UntypedAssetId>,
}

pub(super) fn invalidate_sources(
    mut gltfs: feathrise_scene_core::residency::ResidentAssetEventReader<Gltf>,
    mut meshes: MessageReader<AssetEvent<Mesh>>,
    mut materials: MessageReader<AssetEvent<StandardMaterial>>,
    mut sources: ResMut<Sources>,
    workspace: Res<PresetWorkspaceState>,
    mut presets: ResMut<crate::ui::vegetation_preset_editor::VegetationPresetEditorState>,
    editor: Res<crate::resources::SceneEditorState>,
) {
    let owner = editor
        .open
        .then(|| presets.mesh_preview(workspace.active_tab))
        .flatten()
        .map(|s| (s.key.tab, s.key.revision));
    if sources.owner != owner {
        *sources = Sources { owner, ..default() };
    }
    fn changed<A: Asset>(event: &AssetEvent<A>, sources: &Sources) -> bool {
        match event {
            AssetEvent::Added { id } => sources.failed.contains(&id.untyped()),
            AssetEvent::Modified { id } | AssetEvent::Removed { id } => sources.assets.contains_key(&id.untyped()),
            _ => false,
        }
    }
    let changed = !sources.assets.is_empty()
        && (gltfs.len() > HOT_RELOAD_EVENTS_PER_FRAME
            || meshes.len() > HOT_RELOAD_EVENTS_PER_FRAME
            || materials.len() > HOT_RELOAD_EVENTS_PER_FRAME
            || gltfs.read().any(|e| changed(e, &sources))
            || meshes.read().any(|e| changed(e, &sources))
            || materials.read().any(|e| changed(e, &sources)));
    gltfs.clear();
    meshes.clear();
    materials.clear();
    if changed {
        sources.failed.clear();
        presets.invalidate_mesh_preview(workspace.active_tab);
        // 热更继续持有同一 GLTF 根，避免重新请求标签又触发一轮同源 Modified。
        sources.owner = presets.mesh_preview(workspace.active_tab).map(|s| (s.key.tab, s.key.revision));
    }
}

pub(in crate::ui) fn spawn_root(commands: &mut Commands, source: &MeshPreview, layer: usize) -> Entity {
    commands
        .spawn((
            Name::new("植被档位预览"),
            SceneEditorOwnedEntity,
            Visibility::Hidden,
            Transform::from_xyz(0., -source.embed, 0.).with_scale(Vec3::splat(source.scale)),
            RenderLayers::layer(layer),
        ))
        .id()
}

#[derive(Component)]
pub(super) struct Retired;

/// 每个组合只有一层静态部件。切档立即隐藏旧根，逐帧移除其子节点。
pub(super) fn retire_parts(mut commands: Commands, roots: Query<(Entity, Option<&Children>), With<Retired>>) {
    let Some((root, children)) = roots.iter().next() else {
        return;
    };
    if let Some(children) = children.filter(|c| !c.is_empty()) {
        for child in children.iter().rev().take(32) {
            commands.entity(child).try_despawn();
        }
    } else {
        commands.entity(root).try_despawn();
    }
}

struct Pending {
    mesh: Handle<Mesh>,
    material: Handle<StandardMaterial>,
    bounds: AssetPreviewPrimitiveBoundsScan,
}

#[derive(Default)]
pub(in crate::ui) struct Assembly {
    pub count: usize,
    pub bounds: Option<AssetPreviewModelBounds>,
    pub triangles: usize,
    pending: Option<Pending>,
}

pub(in crate::ui) struct Part {
    pub entity: Entity,
    pub mesh: Handle<Mesh>,
    pub material: Handle<StandardMaterial>,
}

fn preview_material(
    materials: &mut Assets<StandardMaterial>,
    source: &Handle<StandardMaterial>,
    overrides: &MeshPresetMaterialOverrides,
) -> Option<Handle<StandardMaterial>> {
    let value = materials.get(source)?;
    if overrides.alpha_mode.is_none() && overrides.double_sided.is_none() {
        return Some(source.clone());
    }
    let mut value = value.clone();
    if let Some(alpha) = overrides.alpha_mode {
        value.alpha_mode = match alpha {
            MeshPresetAlphaMode::Opaque => AlphaMode::Opaque,
            MeshPresetAlphaMode::Mask { cutoff } => AlphaMode::Mask(cutoff),
            MeshPresetAlphaMode::Blend => AlphaMode::Blend,
        };
    }
    if let Some(double) = overrides.double_sided {
        value.double_sided = double;
        value.cull_mode = (!double).then_some(Face::Back);
    }
    Some(materials.add(value))
}

impl Sources {
    /// 各档共享 GLTF 根和精确标签。场景未引用的独立材质按需加载并保活。
    fn resolve<A: Asset>(
        &mut self,
        server: &AssetServer,
        path: AssetPath<'static>,
    ) -> Result<Option<Handle<A>>, String> {
        let handle = if path.label().is_some()
            && path
                .path()
                .to_str()
                .is_some_and(|s| preview_file_kind(s) == AssetPreviewFileKind::Model)
        {
            let root = server.load::<Gltf>(path.without_label().into_owned());
            let id = root.id().untyped();
            self.assets.entry(id).or_insert_with(|| root.untyped());
            match asset_ready(server, id, &path.to_string()) {
                Ok(false) => return Ok(None),
                Err(error) => {
                    self.failed.insert(id);
                    return Err(error);
                }
                Ok(true) => server
                    .get_handle::<A>(path.clone())
                    .unwrap_or_else(|| server.load(path)),
            }
        } else {
            server.load::<A>(path)
        };
        self.assets
            .entry(handle.id().untyped())
            .or_insert_with(|| handle.clone().untyped());
        Ok(Some(handle))
    }
}

impl Assembly {
    /// 每次最多采用一个部件。未带 AABB 的源网格沿用公共分帧顶点游标，根在全部完成前隐藏。
    pub(in crate::ui) fn step(
        &mut self,
        commands: &mut Commands,
        server: &AssetServer,
        meshes: &Assets<Mesh>,
        materials: &mut Assets<StandardMaterial>,
        sources: &mut Sources,
        source: &MeshPreview,
        root: Entity,
        layer: usize,
    ) -> Result<Option<Part>, String> {
        let part = source.parts.get(self.count).ok_or("当前档没有可预览的部件")?;
        if self.pending.is_none() {
            let path = |s: &str| {
                AssetPath::try_parse(s)
                    .map(|p| p.into_owned())
                    .map_err(|_| format!("无效的子资产路径：{s}"))
            };
            let mesh = sources.resolve::<Mesh>(server, path(&part.mesh_path)?)?;
            let material_path = path(&part.material_path)?;
            // 旧目录保存 GLTF 材质标签，当前 Bevy 从同一标签的 /std 取得 PBR 材质。
            let material_path = match material_path.label() {
                Some(label)
                    if label == "DefaultMaterial"
                        || label
                            .strip_prefix("Material")
                            .is_some_and(|id| id.parse::<usize>().is_ok()) =>
                {
                    material_path.clone().with_label(format!("{label}/std"))
                }
                _ => material_path,
            };
            let material = sources.resolve::<StandardMaterial>(server, material_path)?;
            let (Some(mesh), Some(material)) = (mesh, material) else {
                return Ok(None);
            };
            self.pending = Some(Pending {
                mesh,
                material,
                bounds: default(),
            });
        }
        let pending = self.pending.as_mut().unwrap();
        for (id, path) in [
            (pending.mesh.id().untyped(), &part.mesh_path),
            (pending.material.id().untyped(), &part.material_path),
        ] {
            match asset_ready(server, id, path) {
                Ok(true) => {}
                Ok(false) => return Ok(None),
                Err(error) => {
                    sources.failed.insert(id);
                    return Err(format!("部件 {} · {error}", part.part_id));
                }
            }
        }
        let Some(mesh) = meshes.get(&pending.mesh) else {
            return Ok(None);
        };
        if feathrise_scene::direct_primitive_requires_skinning(mesh) {
            return Err(format!("部件 {} 依赖骨架，无法独立绘制", part.part_id));
        }
        let Some((min, max)) = advance_primitive_bounds(&mut pending.bounds, mesh)? else {
            return Ok(None);
        };
        let transform = Transform {
            translation: Vec3::from(part.transform.translation),
            rotation: Quat::from_rotation_y(part.transform.yaw_degrees.to_radians()),
            scale: Vec3::from(part.transform.scale),
        };
        let world =
            GlobalTransform::from(Transform::from_xyz(0., -source.embed, 0.).with_scale(Vec3::splat(source.scale)))
                .mul_transform(transform);
        let aabb = Aabb::from_min_max(min, max);
        let bounds = self.bounds.get_or_insert(AssetPreviewModelBounds {
            minimum: Vec3::splat(f32::INFINITY),
            maximum: Vec3::splat(f32::NEG_INFINITY),
        });
        include_transformed_aabb(&mut bounds.minimum, &mut bounds.maximum, &world, &aabb);
        if !bounds.minimum.is_finite() || !bounds.maximum.is_finite() {
            return Err("模型部件的变换或边界无效".into());
        }
        let Some(material) = preview_material(materials, &pending.material, &part.material_overrides) else {
            return Ok(None);
        };
        let vertices = mesh.indices().map_or_else(|| mesh.count_vertices(), |i| i.len());
        self.triangles += match mesh.primitive_topology() {
            bevy::mesh::PrimitiveTopology::TriangleList => vertices / 3,
            bevy::mesh::PrimitiveTopology::TriangleStrip => vertices.saturating_sub(2),
            _ => 0,
        };
        let mesh = self.pending.take().unwrap().mesh;
        let mut entity = commands.spawn((
            Name::new(format!("部件 {}", part.part_id)),
            ChildOf(root),
            Mesh3d(mesh.clone()),
            MeshMaterial3d(material.clone()),
            transform,
            aabb,
            NoAutoAabb,
            RenderLayers::layer(layer),
        ));
        if !part.casts_shadow {
            entity.insert(NotShadowCaster);
        }
        self.count += 1;
        Ok(Some(Part {
            entity: entity.id(),
            mesh,
            material,
        }))
    }
}

pub(super) fn advance_preview(
    mut commands: Commands,
    server: Res<AssetServer>,
    meshes: Res<Assets<Mesh>>,
    mut materials: ResMut<Assets<StandardMaterial>>,
    mut sources: ResMut<Sources>,
    workspace: Res<PresetWorkspaceState>,
    presets: Res<crate::ui::vegetation_preset_editor::VegetationPresetEditorState>,
    mut state: ResMut<AssetPreviewState>,
    mut active: Local<Option<(Entity, Assembly)>>,
) {
    let Some(key) = state.embedded_model else {
        *active = None;
        return;
    };
    let AssetPreviewContent::Model {
        root,
        phase: AssetPreviewPhase::Loading,
        ..
    } = state.content
    else {
        *active = None;
        return;
    };
    let Some(source) = presets.mesh_preview(workspace.active_tab).filter(|s| s.key == key) else {
        return;
    };
    if active.as_ref().is_none_or(|(previous, _)| *previous != root) {
        *active = Some((root, Assembly::default()));
    }
    let (_, build) = active.as_mut().unwrap();
    let result = build.step(
        &mut commands,
        &server,
        &meshes,
        &mut materials,
        &mut sources,
        &source,
        root,
        feathrise_editor_core::constants::render_layers::SCENE_EDITOR_ASSET_PREVIEW_LAYER,
    );
    match result {
        Err(error) => {
            if let AssetPreviewContent::Model { phase, .. } = &mut state.content {
                *phase = AssetPreviewPhase::Failed;
            }
            state.status = error;
        }
        Ok(Some(_)) if build.count == source.parts.len() => {
            state.model_bounds = build.bounds;
            let model = state.model.as_mut().unwrap();
            model.scene_ready = true;
            model.scene_mesh_count = build.count;
            model.scene_bounds = build.bounds;
            if let AssetPreviewContent::Model { phase, .. } = &mut state.content {
                *phase = AssetPreviewPhase::RevealPending;
            }
            state.status = format!("{} 个部件 · {} 个源三角形", build.count, build.triangles);
        }
        _ => {}
    }
}

#[derive(Default, Reflect, GizmoConfigGroup)]
pub(in crate::ui) struct CollisionGizmos;

pub(super) fn install(app: &mut App) {
    app.init_resource::<Sources>()
        .init_gizmo_group::<CollisionGizmos>()
        .add_systems(Startup, |mut store: ResMut<GizmoConfigStore>| {
            let (config, _) = store.config_mut::<CollisionGizmos>();
            config.render_layers = RenderLayers::layer(feathrise_editor_core::constants::render_layers::SCENE_EDITOR_ASSET_PREVIEW_LAYER);
            config.depth_bias = -1.0;
            config.line.width = 2.5;
        })
        .add_systems(PostUpdate, draw_collision);
}

/// 只在碰撞分区向资产专层提交轮廓，世界下扎不乘实例缩放，符合近场碰撞的实例根定义。
fn draw_collision(
    state: Res<AssetPreviewState>,
    workspace: Res<PresetWorkspaceState>,
    presets: Res<crate::ui::vegetation_preset_editor::VegetationPresetEditorState>,
    mut gizmos: Gizmos<CollisionGizmos>,
) {
    let Some(key) = state.embedded_model.filter(|_| state.render_visible) else {
        return;
    };
    let Some(source) = presets.mesh_preview(workspace.active_tab).filter(|s| s.key == key) else {
        return;
    };
    let scale = |follow: bool| if follow { source.scale } else { 1.0 };
    let root = -Vec3::Y * source.embed;
    let color = Color::srgb(1.0, 0.68, 0.24);
    match source.collision {
        Some(VegetationPresetCollision::Cylinder {
            radius,
            height,
            center_y,
            scale_with_instance,
            ..
        }) => {
            let s = scale(*scale_with_instance);
            let center = root + Vec3::Y * (*center_y * s);
            let half = Vec3::Y * (*height * s * 0.5);
            let r = *radius * s;
            for y in [-half, half] {
                gizmos.circle(
                    Isometry3d::new(center + y, Quat::from_rotation_x(std::f32::consts::FRAC_PI_2)),
                    r,
                    color,
                );
            }
            for offset in [Vec3::X, Vec3::Z, Vec3::NEG_X, Vec3::NEG_Z] {
                gizmos.line(center + offset * r - half, center + offset * r + half, color);
            }
        }
        Some(VegetationPresetCollision::Cuboid {
            size,
            center,
            scale_with_instance,
            ..
        }) => {
            let s = scale(*scale_with_instance);
            gizmos.cube(
                Transform::from_translation(root + Vec3::from(*center) * s).with_scale(Vec3::from(*size) * s),
                color,
            );
        }
        _ => {}
    }
}
