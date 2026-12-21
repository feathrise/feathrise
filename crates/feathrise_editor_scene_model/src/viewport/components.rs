//! 公共三维视口的实例身份；内容宿主只适配数据，不再各自拥有预览实现。

use bevy::prelude::*;

pub use feathrise_editor_core::viewport::{ViewportCamera, ViewportHost, ViewportWorkspace};

pub use feathrise_editor_ui::DocumentCanvas;

/// 可以在小预览和编辑器之间转移的媒体内容，不同时注册两次鼠标目标。
#[derive(Component, Clone, Default)]
pub struct MediaSurface;

#[derive(Component, Clone, Copy)]
pub struct ViewportCanvas(pub ViewportHost);

#[derive(Component, Clone, Copy)]
pub struct ViewportSurface(pub ViewportHost);

/// 四球工具区域阻止下层手势起手。
#[derive(Component)]
pub struct ViewShadingRoot;

/// 正文可给公共视口提供开场视角与画布高度，后续操作仍由同一个视口控制器管理。
#[derive(Component)]
pub struct EmbeddedPreviewView {
    pub initial: feathrise_editor_core::viewport::ViewportView,
    pub height: f32,
    pub scene_lighting: bool,
}

#[derive(Component, Clone, Default)]
pub struct ViewportControlsRoot; // 面板空隙也阻止鼠标穿透，手柄读取同帧 RelativeCursorPosition。
