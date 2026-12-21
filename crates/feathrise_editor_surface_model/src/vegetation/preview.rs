//! 一次后台准备完成的草本和模型密度图，正式与临时显示不能混用不同代的元数据。
use bevy::prelude::Image;
use feathrise_scene_content::SceneVegetationAsset;
use std::{collections::{BTreeMap, BTreeSet, VecDeque}, sync::Arc};

/// 仅同源动态预览提供上一完整布局，比较始终在后台完成。
pub struct PreviousDensities<'a> {
    pub definition: &'a SceneVegetationAsset,
    pub sources: &'a BTreeMap<String, Arc<[u8]>>,
}

#[derive(Default)]
pub struct PreparedDensityImages {
    pub density_only: bool,
    pub images: VecDeque<(String, Image)>,
    pub sources: BTreeMap<String, Arc<[u8]>>,
    pub nonzero_layers: BTreeSet<String>,
}
