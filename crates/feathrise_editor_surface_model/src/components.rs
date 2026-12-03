//! 地表工作台的文档层级与按钮视觉身份；不承载作者数据。

use bevy::prelude::*;

/// 样块正在使用的层表和整组源图。三路图片上传完成后才发布源路径。
#[derive(Component)]
pub struct SurfaceSampleMaterial {
    pub layer_table: Handle<bevy::render::storage::ShaderBuffer>,
    pub sources: Option<[Option<String>; 3]>,
}

#[derive(Component, Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum SurfaceButtonKind {
    #[default]
    Ordinary,
    Navigation,
}

#[derive(Component)]
pub struct SurfaceDocumentHeader;

#[derive(Component)]
pub struct SurfaceDocumentBadge;

#[derive(Component)]
pub struct SurfaceEditorNavigation;

#[derive(Component)]
pub struct SurfaceEditorForm;

/// 三路纹理各请求一张源图缩略图，由场景宿主的公共缓存提供。
#[derive(Component)]
pub struct SurfaceTextureThumbnail {
    pub path: String,
    pub placeholder: Entity,
}

impl SurfaceTextureThumbnail {
    pub const SIZE: f32 = 64.0;
}

/// 公共数值框的提交归属到创建该控件的标签和作者字段。
#[derive(Component)]
pub struct SurfaceNumericInput(pub u64, pub SurfacePresetField);

use super::types::*;

#[derive(Component, Clone, Copy, Debug)]
pub struct SurfacePresetButton(pub SurfacePresetAction);

impl Default for SurfacePresetButton {
    fn default() -> Self {
        Self(SurfacePresetAction::Create)
    }
}

#[derive(Component, Clone, Copy, Debug, Default)]
pub struct SurfacePresetList;

#[derive(Component, Clone, Copy, Debug, Default)]
pub struct SurfacePresetListTitle;

#[derive(Component, Clone, Copy, Debug, Default)]
pub struct SurfacePresetDynamicListRoot;

#[derive(Component, Clone, Copy, Debug, Default)]
pub struct SurfacePresetSummaryText;

#[derive(Component, Clone, Copy, Debug, Default)]
pub struct SurfacePresetStatusText;
