//! 场景、资产和前景渲染共用的视口与相机身份。

use bevy::prelude::*;

/// 唯一的三维文档工作台，时间线与视口共享它的可用尺寸。
#[derive(Component, Default, Clone)]
pub struct ViewportWorkspace;

/// 场景和资产可以同屏展示，实例状态分开，构造、导航和渲染系统共用。
#[derive(Component, Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum ViewportHost {
    #[default]
    Scene,
    Asset,
}

/// 编辑器独立三维相机。
#[derive(Component, Clone, Copy, Default, bevy::render::extract_component::ExtractComponent)]
#[extract_app(bevy::render::RenderApp)]
pub struct SceneEditorCamera;

#[derive(Component, Clone, Copy, bevy::render::extract_component::ExtractComponent)]
#[extract_app(bevy::render::RenderApp)]
pub struct ViewportCamera(pub ViewportHost);
