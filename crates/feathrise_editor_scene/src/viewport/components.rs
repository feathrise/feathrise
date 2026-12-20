//! 公共三维视口的实例身份；内容宿主只适配数据，不再各自拥有预览实现。

use bevy::prelude::*;

pub(crate) use feathrise_editor_core::viewport::{ViewportCamera, ViewportHost, ViewportWorkspace};

pub(crate) use feathrise_editor_ui::DocumentCanvas;

/// 可以在小预览和编辑器之间转移的媒体内容，不同时注册两次鼠标目标。
#[derive(Component, Clone, Default)]
pub(crate) struct MediaSurface;

#[derive(Component, Clone, Copy)]
pub(crate) struct ViewportCanvas(pub ViewportHost);

#[derive(Component, Clone, Copy)]
pub(crate) struct ViewportSurface(pub ViewportHost);
