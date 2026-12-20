//! 作者视口交给渲染世界的完整前景，独立于工具、选区与文档会话。

use super::{ForegroundVertex, ViewportHost};
use bevy::prelude::Resource;

/// 一帧只属于一个宿主。相机和编辑目标可以独立换代，不能跨视口复用投影。
#[derive(Resource, Default)]
pub struct ExtractedForeground {
    pub vertices: Vec<ForegroundVertex>,
    pub host: ViewportHost,
}
