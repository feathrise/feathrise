//! 公共三维视口的实例身份；内容宿主只适配数据，不再各自拥有预览实现。

use bevy::prelude::*;

/// 场景和资产可以同屏展示，实例状态分开，构造、导航和渲染系统共用。
#[derive(Component, Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum ViewportHost {
    Scene,
    Asset,
}

/// 工具栏、画布和下方工作区的唯一公共布局根。
#[derive(Component, Clone, Copy)]
pub(crate) struct ViewportWorkspace(pub ViewportHost);

#[derive(Component, Clone, Copy)]
pub(crate) struct ViewportCanvas(pub ViewportHost);

#[derive(Component, Clone, Copy)]
pub(crate) struct ViewportSurface(pub ViewportHost);

#[derive(Component, Clone, Copy)]
pub(crate) struct ViewportCamera(pub ViewportHost);
