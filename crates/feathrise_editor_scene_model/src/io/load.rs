//! 场景加载的文件边界。请求仅借用本轮冻结的文档，不暴露场景会话、历史或 ECS。
use crate::{
    motion::SceneMotionDocument, placement_folders::PlacementFolders, source_glbs::SourceGlbEdits,
};
use bevy::{
    asset::RenderAssetUsages,
    image::{CompressedImageFormats, ImageSampler, ImageType},
    prelude::Image,
};
use feathrise_scene_content::{
    SceneBoundariesAsset, SceneManifestAsset, ScenePlacementsAsset, SceneSurfaceAsset,
};
use std::{future::Future, path::Path, pin::Pin, sync::Arc};

pub type LoadScene =
    for<'a> fn(
        SceneLoadRequest<'a>,
    ) -> Pin<Box<dyn Future<Output = Result<LoadedScene, String>> + Send + 'a>>;

pub struct SceneLoadRequest<'a> {
    pub root: &'a Path,
    pub folder: &'a str,
    pub manifest: &'a SceneManifestAsset,
    pub placement_path: String,
    pub placement_glb: bool,
    pub boundaries: Option<SceneBoundariesAsset>,
    pub water_path: Option<&'a str>,
    pub surface: Option<&'a SceneSurfaceAsset>,
}

/// 清单引用与摆放版本、源文件摘要、动画、文件夹必须来自同一轮文件读取。
#[derive(Default)]
pub struct LoadedScene {
    /// 只有真实的 GLB 主场景名可以替代旧工程索引名。
    pub standard_scene_name: Option<String>,
    /// 旧 JSON 没有磁盘摆放文件时保留 AssetServer 的记录。
    pub placements: Option<ScenePlacementsAsset>,
    pub folders: Arc<PlacementFolders>,
    pub motion: SceneMotionDocument,
    pub placement_glb_hash: Option<String>,
    pub placement_json_hash: Option<String>,
    pub manifest_hash: Option<String>,
    pub source_glb_edits: SourceGlbEdits,
    pub boundaries: Option<SceneBoundariesAsset>,
    pub heights: Option<Arc<Vec<u16>>>,
    pub puddle_mask: Option<Arc<Vec<u8>>>,
    pub surface_weights: Option<Arc<Vec<u8>>>,
    pub surface_indices: Option<Arc<Vec<u8>>>,
}

/// 只解码已读入的字节。密度和高度沿用线性采样与原始 CPU 数据。
pub fn decode_png(encoded: &[u8], path: &Path, label: &str) -> Result<Image, String> {
    Image::from_buffer(
        encoded,
        ImageType::Extension("png"),
        CompressedImageFormats::NONE,
        false, // 密度和高度都是线性数值，禁止sRGB转换。
        ImageSampler::nearest(),
        RenderAssetUsages::MAIN_WORLD,
    )
    .map_err(|error| format!("解码{label}{}失败：{error}", path.display()))
}
