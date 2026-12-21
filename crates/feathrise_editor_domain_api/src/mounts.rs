//! 原生作者和游戏插件通过这些组件定位同一个工作台。节点创建、布局和显隐仍由场景工作区管理。

use bevy::prelude::Component;

/// 中央离屏三维视口图像节点。
#[derive(Component, Clone, Copy, Default)]
pub struct SceneEditorViewport;

/// 中央永久标签条中动态内容的挂载点。
#[derive(Component, Clone, Copy, Debug, Default)]
pub struct PresetWorkspaceTabHost;

/// 活动预设详细正文的动态挂载点。
#[derive(Component, Clone, Copy, Debug, Default)]
pub struct PresetWorkspaceEditorHost;

/// 固定的属性域只负责显隐，正式选择和作者事务仍归原功能所有。
#[derive(Component, Clone, Copy, Default, PartialEq, Eq)]
pub enum InspectorSection {
    #[default]
    Terrain,
    Water,
    Vegetation,
    Domain,
    Subscene,
    ObjectManagement,
    ObjectName,
    PlacementControls,
    Overview,
    SceneOnly,
}
