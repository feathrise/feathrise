//! 公共三维视口的实例身份；内容宿主只适配数据，不再各自拥有预览实现。

use bevy::prelude::*;

/// 场景和资产可以同屏展示，实例状态分开，构造、导航和渲染系统共用。
#[derive(Component, Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum ViewportHost {
    Scene,
    Asset,
}

/// 验收按宿主定位公共布局根，并核对工具栏和画布共用该根。
#[cfg(any(test, feature = "validation"))]
#[derive(Component, Clone, Copy)]
pub(crate) struct ViewportWorkspace(pub ViewportHost);

#[derive(Component, Clone, Copy)]
pub(crate) struct ViewportCanvas(pub ViewportHost);

#[derive(Component, Clone, Copy)]
pub(crate) struct ViewportSurface(pub ViewportHost);

#[derive(Component, Clone, Copy, bevy::render::extract_component::ExtractComponent)]
#[extract_app(bevy::render::RenderApp)]
pub(crate) struct ViewportCamera(pub ViewportHost);
