//! 作者图层只交换局部草稿和 R8 浅快照。会话验证选区和来源，完整变化才写一笔历史。
use crate::input::EditorAction;
use bevy::prelude::Resource;
use std::collections::BTreeMap; // 图层结构命令使用稳定ID到Arc画布的浅快照。
use std::sync::Arc; // 复制图层先共享只读像素，首次落笔时才写时复制整图。

use feathrise_scene_content::{
    SceneVegetationAuthoring, SceneVegetationLayer, VegetationPresetDescriptor, VegetationPresetRegistry,
}; // 公共格式与开发者预设目录共同负责稳定引用，UI不建立第二套内容枚举。

pub enum NewLayerCanvas {
    Blank(Vec<u8>),
    Surface {
        pixels: Vec<u8>,
        resolution: [u32; 2],
        source_name: String,
        preset_id: String,
    },
}

impl NewLayerCanvas {
    /// 地表填充以二级菜单冻结的预设为准，普通空白图层使用植被工具当前选择。
    pub fn preset<'a>(&'a self, selected: Option<&'a str>) -> Option<&'a str> {
        match self {
            Self::Surface { preset_id, .. } => Some(preset_id),
            Self::Blank(_) => selected,
        }
    }
}

pub fn output_uses_preset(output: &SceneVegetationLayer, preset: &VegetationPresetDescriptor) -> bool {
    output.runtime_profile.as_ref().is_some_and(|profile| *profile == preset.id || preset.aliases.contains(profile))
}

pub fn pixel_count(resolution: [u32; 2]) -> Result<usize, String> {
    (resolution[0] as usize)
        .checked_mul(resolution[1] as usize)
        .ok_or_else(|| "植被作者层分辨率乘法溢出".to_owned())
}

pub fn validate_density_table(
    authoring: &SceneVegetationAuthoring,
    densities: &BTreeMap<String, Arc<Vec<u8>>>,
) -> Result<(), String> {
    for layer in &authoring.layers {
        let expected = pixel_count(layer.resolution)?;
        let actual = densities
            .get(&layer.id)
            .ok_or_else(|| format!("作者图层{}缺少R8画布", layer.id))?
            .len();
        if actual != expected {
            return Err(format!(
                "作者图层{}为{actual}字节，期望{expected}字节",
                layer.id
            ));
        }
    }
    Ok(())
}


pub struct LayerEdit<'a> {
    pub action: EditorAction,
    pub selected: Option<usize>,
    pub preset: Option<&'a str>,
    pub registry: Option<&'a VegetationPresetRegistry>,
    pub replacement: Option<&'a VegetationPresetDescriptor>,
    pub canvas: Option<NewLayerCanvas>,
    pub folder: &'a str,
    pub outputs: &'a mut Vec<SceneVegetationLayer>,
    pub authoring: &'a mut SceneVegetationAuthoring,
    pub densities: &'a mut BTreeMap<String, Arc<Vec<u8>>>,
}

pub struct LocalMutation {
    pub selected: Option<usize>,
    pub status: String,
    pub changed: bool,
}

#[derive(Resource, Clone, Copy)]
pub struct VegetationLayerWrites {
    pub apply: fn(LayerEdit<'_>) -> Result<LocalMutation, String>,
    pub blank_size: fn(Option<usize>, Option<&str>, &str, &[SceneVegetationLayer],
        &SceneVegetationAuthoring, Option<&VegetationPresetRegistry>) -> Result<usize, String>,
    pub replace: fn(&VegetationPresetDescriptor, &str, &mut Vec<SceneVegetationLayer>,
        &mut SceneVegetationAuthoring, &[usize]) -> Result<usize, String>,
}
