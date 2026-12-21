//! 后台生成完整的草本与模型密度输入，主线程按原有预算登记，整组齐备后发布。
use bevy::asset::RenderAssetUsages; // CPU净空派生和GPU上传共同持有密度。
use bevy::image::ImageSampler; // 概率纹理采用线性最近采样。
use bevy::prelude::*;
use feathrise_editor_scene_model::vegetation::preview::*;
use feathrise_scene::DynamicBladeDraft;

mod dynamic;
mod fixed;
use bevy::render::render_resource::{Extent3d, TextureDimension, TextureFormat}; // 正式单层R8格式。
use feathrise_editor_surface_model::vegetation::{PreparedDensityImages, PreviousDensities};
use feathrise_scene_content::SceneVegetationAsset;
use std::{
    collections::{BTreeMap, BTreeSet},
    sync::Arc,
};

pub(super) fn sync(
    live: &mut LiveBladeDensityState,
    frame: PreviewFrame<'_>,
    asset_server: &AssetServer,
    images: &mut Assets<Image>,
    output: &mut DynamicBladeDraft,
) {
    // 即使转入固定场景也要归还旧动态任务的单飞槽，并清除跨场景草稿。
    dynamic::sync(&mut live.dynamic, &frame, images, output);
    if let PreviewFrame::Fixed(view) = frame {
        fixed::sync(live, view, asset_server, images);
    }
}

/// 正式与临时显示快照共用相同的 R8 布局、净空像素和非零标记。调用方在后台运行。
pub(super) fn prepare_density_images(
    definition: &SceneVegetationAsset,
    densities: &BTreeMap<String, Arc<Vec<u8>>>,
    previous: Option<PreviousDensities<'_>>,
    nonzero: Option<&BTreeSet<String>>,
) -> Result<PreparedDensityImages, String> {
    let density_only = if let Some(previous) = previous {
        previous.definition.layers == definition.layers
            && definition
                .layers
                .iter()
                .filter(|layer| layer.kind == feathrise_scene_content::SceneVegetationKind::Mesh)
                .all(|layer| {
                    previous
                        .sources
                        .get(&layer.id)
                        .zip(densities.get(&layer.id))
                        .is_some_and(|(before, after)| before.as_ref() == after.as_slice())
                })
    } else {
        false
    }; // 整图比较留在worker；Mesh散布或正式布局改变仍走完整原子重建。
    let mut prepared = PreparedDensityImages {
        density_only,
        ..Default::default()
    };
    for layer in &definition.layers {
        let source = densities
            .get(&layer.id)
            .ok_or_else(|| format!("{}缺少编译密度", layer.id))?;
        if source.len() != layer.resolution[0] as usize * layer.resolution[1] as usize {
            return Err(format!("{}密度尺寸不匹配", layer.id));
        }
        let mut image = Image::new(
            Extent3d {
                width: layer.resolution[0],
                height: layer.resolution[1],
                depth_or_array_layers: 1,
            },
            TextureDimension::D2,
            source.as_ref().clone(),
            TextureFormat::R8Unorm,
            RenderAssetUsages::MAIN_WORLD | RenderAssetUsages::RENDER_WORLD,
        );
        image.sampler = ImageSampler::nearest();
        // 已编译本代输出复用编译结果，只有从旧文件重建的草稿需要扫描原始像素。
        if nonzero.map_or_else(
            || source.iter().any(|value| *value != 0),
            |ids| ids.contains(&layer.id),
        ) {
            prepared.nonzero_layers.insert(layer.id.clone());
        }
        prepared
            .sources
            .insert(layer.id.clone(), Arc::from(source.as_slice()));
        prepared.images.push_back((layer.id.clone(), image));
    }
    Ok(prepared)
}
