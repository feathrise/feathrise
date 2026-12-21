//! 检查器只读概览和反馈的固定组件，不创建第二份选择或编辑状态。

use super::types::SceneInspectorField;
use bevy::prelude::*;

/// 新挂载概览时强制一次回显，后续稳定帧只观察原资源的变化。
#[derive(Component, Clone, Copy, Default)]
pub struct SceneInspectorOverview;

/// 旧草稿、失效结构下标和无图时，一次收起两个原属性域，概览仍显示原因。
#[derive(Component, Clone, Copy, Default)]
pub struct SceneInspectorProperties;
/// 已有网格专用来源分组时收起通用元数据入口，操作反馈统一留在全局底栏。
#[derive(Component, Clone, Copy, Default)]
pub struct SceneInspectorMetadata;

/// 身份、来源与操作反馈分开排版，避免把数值和长路径塞进同一摘要。
#[derive(Component, Clone, Copy, Default)]
pub struct SceneInspectorText(pub(super) SceneInspectorField);

pub use feathrise_editor_domain_api::mounts::InspectorSection;

#[derive(Component, Clone, Copy, Default)]
pub struct InspectorTree;
#[derive(Component, Clone, Copy, Default)]
pub struct InspectorBody;

pub use feathrise_editor_scene_model::tree::inspector::{SelectedToolProperties, SelectedToolPropertiesHost};
