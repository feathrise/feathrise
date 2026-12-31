//! 建筑预设和院落的编辑契约。场景只持有任务、会话与结果，不链接业务实现。

pub mod fields;

use std::path::PathBuf;
use bevy::prelude::{Resource, Vec3};
use feathrise_scene_content::{BuildingPresetCatalogAsset, BuildingPresetDescriptor, CourtyardPresetDescriptor, ScenePlacementRecord};
use fields::BuildingPresetField;

pub use feathrise_editor_core::preset_catalog::CatalogWriteResult as BuildingCatalogWriteResult;
pub type BuildingCatalogMutation = feathrise_editor_core::preset_catalog::CatalogMutation<BuildingPresetDescriptor>;

/// 正式输入、保存预检和后台发布共用宿主注册的操作表。
#[derive(Resource, Clone, Copy)]
pub struct BuildingOperations {
    pub commit_text: fn(&mut BuildingPresetDescriptor, BuildingPresetField, &str) -> Result<(), String>,
    pub commit_number: fn(&mut BuildingPresetDescriptor, BuildingPresetField, f32) -> Result<(), String>,
    pub mutate_catalog: fn(BuildingPresetCatalogAsset, &BuildingCatalogMutation) -> Result<BuildingPresetCatalogAsset, String>,
    pub write_catalog: fn(
        PathBuf, BuildingPresetCatalogAsset, BuildingCatalogMutation, u64, Option<u64>,
    ) -> Result<BuildingCatalogWriteResult, feathrise_editor_core::preset_catalog::CatalogFailure>,
    pub preset_from_placements: fn(
        String, String, &[(usize, ScenePlacementRecord)],
    ) -> Result<(CourtyardPresetDescriptor, Vec3, f32), String>,
    pub instantiate_preset: fn(
        &CourtyardPresetDescriptor, &[String], &str, Vec3, f32,
    ) -> Result<Vec<ScenePlacementRecord>, String>,
    pub transform_group: fn(
        &[(usize, ScenePlacementRecord)], Vec3, f32, Option<(&str, &[String])>,
    ) -> Result<Vec<ScenePlacementRecord>, String>,
    pub write_courtyard: fn(PathBuf, CourtyardPresetDescriptor) -> Result<(), String>,
}

/// 返回当前规范 ID 与全部历史别名的借用集合。
pub fn preset_reference_names(preset: &BuildingPresetDescriptor) -> std::collections::BTreeSet<&str> {
    std::iter::once(preset.id.as_str())
        .chain(preset.aliases.iter().map(String::as_str))
        .collect() // 删除保护不遗漏重命名前场景。
}
