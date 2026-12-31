//! 静水笔刷和水域预设的编辑契约。场景只持有任务、会话与结果，不链接业务实现。

pub mod fields;
pub mod paint;

use std::{collections::BTreeMap, path::PathBuf, sync::Arc};
use bevy::prelude::{Mesh, Resource};
use feathrise_scene_content::{WaterPresetCatalogAsset, WaterPresetDescriptor};
use fields::WaterPresetField;
use paint::{WaterMaskSegment, WaterSegmentOutcome};

pub const PREVIEW_WIDTH_METERS: f32 = 10.0; // 扩大后的样品河面使用十米真实横向宽度。
pub const PREVIEW_LENGTH_METERS: f32 = 50.0; // 扩大后的样品河面使用五十米真实纵向长度。

pub use feathrise_editor_core::preset_catalog::CatalogWriteResult as WaterCatalogWriteResult;
pub type WaterCatalogMutation = feathrise_editor_core::preset_catalog::CatalogMutation<WaterPresetDescriptor>;

/// 正式输入、保存预检和后台发布共用宿主注册的操作表。
#[derive(Resource, Clone, Copy)]
pub struct WaterOperations {
    pub paint_segment: fn(
        &mut Arc<Vec<u8>>, &mut BTreeMap<usize, u8>, WaterMaskSegment,
    ) -> Result<WaterSegmentOutcome, String>,
    pub preview_mesh: fn() -> Mesh,
    pub commit_field: fn(&mut WaterPresetDescriptor, WaterPresetField, &str) -> Result<(), String>,
    pub mutate_catalog: fn(WaterPresetCatalogAsset, &WaterCatalogMutation) -> Result<WaterPresetCatalogAsset, String>,
    pub write_catalog: fn(
        PathBuf, WaterPresetCatalogAsset, WaterCatalogMutation, u64, Option<u64>,
    ) -> Result<WaterCatalogWriteResult, feathrise_editor_core::preset_catalog::CatalogFailure>,
}
