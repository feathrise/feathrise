//! 地表预设的固定米制样块。用正式索引 PBR 材质显示单层草稿，贴图沿用保存链路。

use std::path::Path;

use bevy::asset::RenderAssetUsages;
use bevy::image::{
    CompressedImageFormats, ImageAddressMode, ImageFilterMode, ImageSampler,
    ImageSamplerDescriptor, ImageType,
};
use bevy::mesh::{Indices, PrimitiveTopology};
use bevy::prelude::*;
use bevy::render::render_resource::{
    Extent3d, TextureDimension, TextureFormat, TextureViewDescriptor, TextureViewDimension,
};
use bevy::render::storage::ShaderBuffer;
use feathrise_editor_surface_model::indexed_surface_layer;
use feathrise_environment::terrain_surface::{
    TerrainSurfaceExtension, TerrainSurfaceFallbackImages, TerrainSurfaceIndexedDescriptor,
    TerrainSurfaceMaterial,
};
use feathrise_scene_content::SurfacePresetDescriptor;

use super::{
    helpers::{Rgba8ArrayKind, encode_rgba8_array},
    persistence::{SurfaceTextureSlot, load_rgba_slice},
};

const HALF_SAMPLE_METERS: f32 = 4.0;

pub(super) fn sample_mesh() -> Mesh {
    // 近侧留足平地观察平铺，背侧保留能看出世界 XZ 拉伸的 63° 陡坡。
    let profile = [
        (-HALF_SAMPLE_METERS, 3.5),
        (-2.0, 3.5),
        (-0.25, 0.0),
        (HALF_SAMPLE_METERS, 0.0),
    ];
    let mut positions = Vec::with_capacity(12);
    let mut normals = Vec::with_capacity(12);
    for section in profile.windows(2) {
        let (z0, y0) = section[0];
        let (z1, y1) = section[1];
        positions.extend(rectangle(
            [-HALF_SAMPLE_METERS, HALF_SAMPLE_METERS],
            [z0, z1],
            [y0, y1],
        ));
        // 各段独立法线，让坡脚和坡顶的投影变化落在真实转折处。
        let normal = Vec3::new(0.0, z1 - z0, y0 - y1).normalize().to_array();
        normals.extend([normal; 4]);
    }
    quad_mesh(positions, normals)
}

pub(super) fn sample_ruler_mesh() -> Mesh {
    // 刻线中心相距一米。随样块投影，覆盖在左前沿，留出主要材质观察区。
    let positions = [
        rectangle([-3.37, -2.43], [3.55, 3.61], [0.02; 2]),
        rectangle([-3.43, -3.37], [3.43, 3.73], [0.02; 2]),
        rectangle([-2.43, -2.37], [3.43, 3.73], [0.02; 2]),
    ]
    .concat();
    let normals = vec![Vec3::Y.to_array(); positions.len()];
    quad_mesh(positions, normals)
}

fn rectangle([left, right]: [f32; 2], [z0, z1]: [f32; 2], [y0, y1]: [f32; 2]) -> [[f32; 3]; 4] {
    [
        [left, y0, z0],
        [left, y1, z1],
        [right, y1, z1],
        [right, y0, z0],
    ]
}

fn quad_mesh(positions: Vec<[f32; 3]>, normals: Vec<[f32; 3]>) -> Mesh {
    let indices: Vec<u32> = (0..positions.len() as u32)
        .step_by(4)
        .flat_map(|start| [start, start + 1, start + 2, start, start + 2, start + 3])
        .collect();
    Mesh::new(
        PrimitiveTopology::TriangleList,
        RenderAssetUsages::default(),
    )
    .with_inserted_attribute(Mesh::ATTRIBUTE_POSITION, positions)
    .with_inserted_attribute(Mesh::ATTRIBUTE_NORMAL, normals)
    .with_inserted_indices(Indices::U32(indices))
}

pub(super) fn sample_weight_map() -> Image {
    // 正式四槽索引读到的整块权重均为第一层；局部索引用插件已有的零图。
    Image::new_fill(
        Extent3d {
            width: 1,
            height: 1,
            depth_or_array_layers: 1,
        },
        TextureDimension::D2,
        &[255, 0, 0, 0],
        TextureFormat::Rgba8Unorm,
        RenderAssetUsages::default(),
    )
}

pub(super) fn sample_layer_table(preset: &SurfacePresetDescriptor, slice: u32) -> ShaderBuffer {
    // 地表局部层始终为零，三路纹理共用同一个正式数组切片。草稿的单层数组使用切片零。
    ShaderBuffer::from(vec![indexed_surface_layer(preset, slice)])
}

pub(super) fn sample_material(
    fallback: &TerrainSurfaceFallbackImages,
    weight_map: Handle<Image>,
    [base_color_array, normal_array, arm_height_array]: [Handle<Image>; 3],
    layer_table: Handle<ShaderBuffer>,
) -> TerrainSurfaceMaterial {
    let world_min = Vec2::splat(-HALF_SAMPLE_METERS);
    let world_max = Vec2::splat(HALF_SAMPLE_METERS);
    let mut extension = TerrainSurfaceExtension::new_indexed(TerrainSurfaceIndexedDescriptor {
        world_min,
        world_max,
        index_map: fallback.zero_index.clone(),
        weight_map,
        base_color_array,
        normal_array,
        arm_height_array,
        layer_table,
        layer_count: 1,
        zero_weight: fallback.zero_weight.clone(),
    });
    // 样块拥有自己的世界范围和空积水遮罩，工程场景换图时不接管该材质的遮罩。
    extension.set_source_puddle_mask(
        None,
        Vec4::new(world_min.x, world_min.y, world_max.x, world_max.y),
    );
    TerrainSurfaceMaterial {
        base: StandardMaterial {
            base_color: Color::WHITE,
            perceptual_roughness: 1.0,
            metallic: 0.0,
            ..default()
        },
        extension,
    }
}

pub(super) fn sample_texture_paths(preset: &SurfacePresetDescriptor) -> [Option<String>; 3] {
    SurfaceTextureSlot::ALL.map(|slot| slot.source(preset).map(str::to_owned))
}

pub(super) fn sample_texture_fallbacks(
    fallback: &TerrainSurfaceFallbackImages,
    images: &mut Assets<Image>,
) -> [Handle<Image>; 3] {
    // ARM+高度的保存回退保留作者金属度乘数，并使用中值高度。
    let mut arm_height = Image::new_fill(
        Extent3d {
            width: 1,
            height: 1,
            depth_or_array_layers: 1,
        },
        TextureDimension::D2,
        &SurfaceTextureSlot::ArmHeight.fallback(),
        TextureFormat::Rgba8Unorm,
        RenderAssetUsages::default(),
    );
    arm_height.sampler = repeat_sampler();
    set_array_view(&mut arm_height);
    [
        fallback.white_base_color_array.clone(),
        fallback.neutral_normal_array.clone(),
        images.add(arm_height),
    ]
}

/// 纹理路径变化时，由调用方的单个后台任务准备完整三路数据。
pub(super) fn prepare_sample_textures(
    root: &Path,
    paths: &[Option<String>; 3],
    resolution: [u32; 2],
) -> Result<[Option<Image>; 3], String> {
    let mut prepared = [None, None, None];
    for ((output, slot), path) in prepared.iter_mut().zip(SurfaceTextureSlot::ALL).zip(paths) {
        let Some(path) = path.as_deref() else {
            continue;
        };
        let rgba = load_rgba_slice(root, Some(path), resolution, slot, None)?;
        // 复用保存的 Lanczos 源图处理与按语义构建的完整 Mip 链，远处采样也与正式材质一致。
        let kind = slot.array_kind();
        let data = encode_rgba8_array(&[rgba], resolution, kind)?;
        let mut image = Image::from_buffer(
            &data,
            ImageType::Extension("ktx2"),
            CompressedImageFormats::NONE,
            kind == Rgba8ArrayKind::SrgbColor,
            repeat_sampler(),
            RenderAssetUsages::RENDER_WORLD,
        )
        .map_err(|error| format!("地表样块贴图 {path} 无法读取：{error}"))?;
        set_array_view(&mut image);
        *output = Some(image);
    }
    Ok(prepared)
}

fn repeat_sampler() -> ImageSampler {
    ImageSampler::Descriptor(ImageSamplerDescriptor {
        address_mode_u: ImageAddressMode::Repeat,
        address_mode_v: ImageAddressMode::Repeat,
        mag_filter: ImageFilterMode::Linear,
        min_filter: ImageFilterMode::Linear,
        mipmap_filter: ImageFilterMode::Linear,
        ..default()
    })
}

fn set_array_view(image: &mut Image) {
    // KTX2 解码按高度和切片数推断默认视图，单行、单切片仍须满足正式二维数组绑定。
    image.texture_descriptor.dimension = TextureDimension::D2;
    image.texture_view_descriptor = Some(TextureViewDescriptor {
        dimension: Some(TextureViewDimension::D2Array),
        ..default()
    });
}
