//! 编辑器公共三维视口渲染。场景、模型与动画工具向同一个前景通道发布画面。

mod foreground;
mod resources;

use bevy::prelude::*;

pub struct ViewportPlugin;

impl Plugin for ViewportPlugin {
    fn build(&self, app: &mut App) {
        foreground::install(app);
    }
}
