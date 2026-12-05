//! 同步草稿、实时滑块和独立样块。相机、取景及交互全部由公共资产画布负责。

use bevy::{
    asset::{AssetPath, embedded_asset, embedded_path},
    camera::visibility::{RenderLayers, VisibilitySystems},
    ecs::system::SystemParam,
    prelude::*,
    render::{
        RenderApp, render_resource::AsBindGroup, renderer::RenderDevice, storage::ShaderBuffer,
    },
    shader::ShaderRef,
    ui::UiSystems,
};
use feathrise_editor_core::{
    PresetWorkspaceTab, WorkspacePreviewModel,
    constants::render_layers::SCENE_EDITOR_ASSET_PREVIEW_LAYER,
};
use feathrise_editor_surface_model::components::SurfaceSampleMaterial;
use feathrise_editor_ui::{NumericInputScrubConfig, NumericInputValue};
use feathrise_environment::terrain_surface::{
    TerrainSurfaceFallbackImages, TerrainSurfaceMaterial,
};
use feathrise_scene_content::{SurfacePresetDescriptor, SurfacePresetRegistry};

use super::{
    components::SurfaceNumericInput,
    fields::TileSensitivityText,
    interaction::commit_number,
    persistence::SurfaceTextureSlot,
    preview::{PreviewCanvas, PreviewCaption},
    preview_sample::*,
    preview_textures::{self, SampleTextures, SavedSource, TextureSource, UploadProbe},
    types::{SurfacePresetEditorState, SurfacePresetField},
};

#[derive(Asset, TypePath, AsBindGroup, Clone)]
struct TileGrid {
    #[uniform(0)]
    tile_meters: f32,
}

impl Material for TileGrid {
    fn fragment_shader() -> ShaderRef {
        AssetPath::from(embedded_path!("surface_tile_grid.wesl"))
            .with_source("embedded")
            .into()
    }

    fn alpha_mode(&self) -> AlphaMode {
        AlphaMode::Blend
    }
    fn enable_prepass() -> bool {
        false
    }
    fn enable_shadows() -> bool {
        false
    }
}

pub(super) fn register(app: &mut App) {
    if app.get_sub_app(RenderApp).is_none() {
        return; // 纯 ECS 布局夹具只有正文宿主。
    }
    embedded_asset!(app, "surface_tile_grid.wesl");
    app.add_plugins(MaterialPlugin::<TileGrid>::default());
    preview_textures::register(app);
    app.add_systems(
        PostUpdate,
        sync_sample
            .after(VisibilitySystems::VisibilityPropagate)
            .before(UiSystems::Content)
            .run_if(resource_exists::<TerrainSurfaceFallbackImages>),
    );
}

#[derive(SystemParam)]
struct SampleAssets<'w> {
    fallback: Res<'w, TerrainSurfaceFallbackImages>,
    device: Res<'w, RenderDevice>,
    asset_server: Res<'w, AssetServer>,
    images: ResMut<'w, Assets<Image>>,
    meshes: ResMut<'w, Assets<Mesh>>,
    standard: ResMut<'w, Assets<StandardMaterial>>,
    surface: ResMut<'w, Assets<TerrainSurfaceMaterial>>,
    tables: ResMut<'w, Assets<ShaderBuffer>>,
    grids: ResMut<'w, Assets<TileGrid>>,
}

struct SampleGeometry {
    mesh: Handle<Mesh>,
    ruler: Handle<Mesh>,
    ruler_material: Handle<StandardMaterial>,
    weight: Handle<Image>,
    neutral: [Handle<Image>; 3],
}

impl SampleGeometry {
    fn create(assets: &mut SampleAssets) -> Self {
        Self {
            mesh: assets.meshes.add(sample_mesh()),
            ruler: assets.meshes.add(sample_ruler_mesh()),
            ruler_material: assets.standard.add(StandardMaterial {
                base_color: Color::srgb(1.0, 0.88, 0.64),
                unlit: true,
                ..default()
            }),
            weight: assets.images.add(sample_weight_map()),
            neutral: sample_texture_fallbacks(&assets.fallback, &mut assets.images),
        }
    }
}

struct SampleInstance {
    tab: u64,
    root: Entity,
    material: Handle<TerrainSurfaceMaterial>,
    table: Handle<ShaderBuffer>,
    texture_slice: u32,
    grid: Entity,
    grid_material: Handle<TileGrid>,
    grid_visible: bool,
    descriptor: SurfacePresetDescriptor,
}

impl SampleInstance {
    fn spawn(
        commands: &mut Commands,
        assets: &mut SampleAssets,
        geometry: &SampleGeometry,
        tab: u64,
        descriptor: SurfacePresetDescriptor,
        grid_visible: bool,
    ) -> Self {
        let layers = RenderLayers::layer(SCENE_EDITOR_ASSET_PREVIEW_LAYER);
        let table = assets.tables.add(sample_layer_table(&descriptor, 0));
        let material = assets.surface.add(sample_material(
            &assets.fallback,
            geometry.weight.clone(),
            geometry.neutral.clone(),
            table.clone(),
        ));
        let root = commands
            .spawn((
                Name::new("地表预设坡面样块"),
                Mesh3d(geometry.mesh.clone()),
                MeshMaterial3d(material.clone()),
                SurfaceSampleMaterial {
                    layer_table: table.clone(),
                    sources: None,
                },
                Visibility::Hidden, // 公共资产视口计算完整取景后才公开样块。
                layers.clone(),
            ))
            .id();
        let grid_material = assets.grids.add(TileGrid {
            tile_meters: descriptor.tile_meters,
        });
        let grid = commands
            .spawn((
                ChildOf(root),
                Mesh3d(geometry.mesh.clone()),
                MeshMaterial3d(grid_material.clone()),
                Transform::from_xyz(0.0, 0.008, 0.0), // 微抬边界线以避免与正式片元争夺深度。
                grid_visibility(grid_visible),
                layers.clone(),
            ))
            .id();
        commands.spawn((
            ChildOf(root),
            Mesh3d(geometry.ruler.clone()),
            MeshMaterial3d(geometry.ruler_material.clone()),
            layers,
        ));
        commands.insert_resource(WorkspacePreviewModel {
            tab: PresetWorkspaceTab::Surface(tab),
            root,
        });
        Self {
            tab,
            root,
            material,
            table,
            texture_slice: 0,
            grid,
            grid_material,
            grid_visible,
            descriptor,
        }
    }
}

fn grid_visibility(visible: bool) -> Visibility {
    if visible {
        Visibility::Inherited
    } else {
        Visibility::Hidden
    }
}

#[derive(Default)]
struct SampleScene {
    geometry: Option<SampleGeometry>,
    instance: Option<SampleInstance>,
    textures: SampleTextures,
}

fn sync_sample(
    mut commands: Commands,
    state: Res<SurfacePresetEditorState>,
    registry: Option<Res<SurfacePresetRegistry>>,
    canvases: Query<(&PreviewCanvas, &InheritedVisibility)>,
    inputs: Query<(
        &SurfaceNumericInput,
        &NumericInputValue,
        Ref<NumericInputScrubConfig>,
    )>,
    mut captions: Query<(&mut PreviewCaption, &mut Text)>,
    mut sensitivity: Query<&mut Text, (With<TileSensitivityText>, Without<PreviewCaption>)>,
    mut assets: SampleAssets,
    mut probe: ResMut<UploadProbe>,
    mut scene: Local<SampleScene>,
) {
    let active = canvases
        .single()
        .ok()
        .filter(|(_, visibility)| visibility.get())
        .and_then(|(canvas, _)| state.tabs.iter().find(|tab| tab.id == canvas.0));
    let SampleScene {
        geometry,
        instance,
        textures,
    } = &mut *scene;
    if instance.as_ref().map(|sample| sample.tab) != active.map(|tab| tab.id)
        && let Some(old) = instance.take()
    {
        commands.entity(old.root).try_despawn();
        WorkspacePreviewModel::release(&mut commands, old.root);
    }
    let Some(tab) = active else {
        if let Some(geometry) = geometry {
            textures.advance(
                None,
                &geometry.neutral,
                &assets.device,
                &assets.asset_server,
                &mut assets.images,
                &mut probe,
            );
        }
        return;
    };

    let mut descriptor = tab.draft.descriptor.clone();
    for (field, value, config) in inputs.iter().filter(|(input, _, _)| input.0 == tab.id) {
        // 公共滑块候选经过同一值域校验，只更新展示层。松手仍由公共提交写入草稿。
        if let Some(value) = value.0.as_f32() {
            let _ = commit_number(&mut descriptor, field.1, value);
        }
        if field.1 == SurfacePresetField::TileMeters
            && config.is_changed()
            && let Ok(mut label) = sensitivity.single_mut()
        {
            label.0 = format!("灵敏度 {:.2}×", config.sensitivity);
        }
    }

    let geometry = geometry.get_or_insert_with(|| SampleGeometry::create(&mut assets));
    let sample = instance.get_or_insert_with(|| {
        SampleInstance::spawn(
            &mut commands,
            &mut assets,
            geometry,
            tab.id,
            descriptor.clone(),
            tab.preview_grid_visible,
        )
    });
    if sample.descriptor != descriptor {
        if let Some(mut table) = assets.tables.get_mut(&sample.table) {
            *table = sample_layer_table(&descriptor, sample.texture_slice);
        }
        if sample.descriptor.tile_meters != descriptor.tile_meters
            && let Some(mut grid) = assets.grids.get_mut(&sample.grid_material)
        {
            grid.tile_meters = descriptor.tile_meters;
        }
        sample.descriptor = descriptor;
    }
    if sample.grid_visible != tab.preview_grid_visible {
        sample.grid_visible = tab.preview_grid_visible;
        commands
            .entity(sample.grid)
            .try_insert(grid_visibility(sample.grid_visible));
    }

    let source = texture_source(sample.root, &sample.descriptor, registry.as_deref());
    if let Some(binding) = textures.advance(
        Some(source),
        &geometry.neutral,
        &assets.device,
        &assets.asset_server,
        &mut assets.images,
        &mut probe,
    ) && let Some(mut material) = assets.surface.get_mut(&sample.material)
    {
        if sample.texture_slice != binding.slice {
            // 三路数组共用一个切片号。换数组时一并换表，旧 GPU 绑定继续读取旧表。
            sample.texture_slice = binding.slice;
            sample.table = assets.tables.add(sample_layer_table(&sample.descriptor, binding.slice));
        }
        *material = sample_material(
            &assets.fallback,
            geometry.weight.clone(),
            binding.handles,
            sample.table.clone(),
        );
        commands
            .entity(sample.root)
            .try_insert(SurfaceSampleMaterial {
                layer_table: sample.table.clone(),
                sources: binding.sources,
            });
    }

    let repeats = 8.0 / sample.descriptor.tile_meters.max(0.01);
    let phase = textures.phase();
    if let Ok((mut caption, mut text)) = captions.single_mut()
        && (caption.repeats != repeats || caption.phase != phase)
    {
        caption.repeats = repeats;
        caption.phase = phase.to_owned();
        let count = if repeats < 0.01 {
            "不到 0.01".into()
        } else {
            format!("{repeats:.2}")
        };
        text.0 = format!("8 m × 8 m · 每边 {count} 次\n{phase}\n前沿刻线间距 1 m");
    }
}

fn texture_source(
    root: Entity,
    descriptor: &SurfacePresetDescriptor,
    registry: Option<&SurfacePresetRegistry>,
) -> TextureSource {
    let paths = sample_texture_paths(descriptor);
    let resolution = registry
        .map(|registry| registry.resolved.texture_resolution())
        .filter(|resolution| !resolution.contains(&0))
        .unwrap_or([256, 256]);
    let saved = registry.and_then(|registry| {
        let catalog = &registry.resolved;
        let stored = catalog.resolve(&descriptor.id)?;
        // 参数改动不影响数组。换图或清空一路时使用整组草稿数组，避免读错正式切片。
        if stored.id != descriptor.id || SurfaceTextureSlot::ALL.into_iter().zip(&paths)
            .any(|(slot, path)| slot.source(stored) != path.as_deref())
        {
            return None;
        }
        let (base, normal, arm) = catalog.array_paths();
        Some(SavedSource {
            preset: stored.id.clone(),
            slice: catalog.texture_slice(&stored.id)?,
            arrays: [base, normal, arm].map(str::to_owned),
        })
    });
    TextureSource { root, paths, resolution, saved }
}
