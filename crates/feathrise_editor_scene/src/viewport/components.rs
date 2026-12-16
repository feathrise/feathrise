//! 公共三维视口的实例身份；内容宿主只适配数据，不再各自拥有预览实现。

use bevy::prelude::*;

/// 场景和资产可以同屏展示，实例状态分开，构造、导航和渲染系统共用。
#[derive(Component, Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) enum ViewportHost {
    #[default]
    Scene,
    Asset,
}

pub(crate) use feathrise_editor_core::viewport::ViewportWorkspace;

pub(crate) use feathrise_editor_ui::DocumentCanvas;

/// 可以在小预览和编辑器之间转移的媒体内容，不同时注册两次鼠标目标。
#[derive(Component, Clone, Default)]
pub(crate) struct MediaSurface;

#[derive(Component, Clone, Copy)]
pub(crate) struct ViewportCanvas(pub ViewportHost);

#[derive(Component, Clone, Copy)]
pub(crate) struct ViewportSurface(pub ViewportHost);

#[derive(Component, Clone, Copy, bevy::render::extract_component::ExtractComponent)]
#[extract_app(bevy::render::RenderApp)]
pub(crate) struct ViewportCamera(pub ViewportHost);
