//! 水体工作台的文档层级与按钮视觉身份；不承载作者数据。

use bevy::prelude::*;

#[derive(Component, Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(super) enum WaterButtonKind {
    #[default]
    Ordinary,
    Navigation,
}

#[derive(Component)]
pub(super) struct WaterDocumentHeader;

#[derive(Component)]
pub(super) struct WaterDocumentBadge;

#[derive(Component)]
pub(super) struct WaterEditorNavigation;

#[derive(Component)]
pub(super) struct WaterEditorForm;

#[derive(Component)]
pub(in crate::ui) struct WaterNumericField {
    pub(in crate::ui) tab: u64,
    pub(super) field: super::types::WaterPresetField,
}

#[derive(Component)]
pub(super) struct WaterDocumentName;
