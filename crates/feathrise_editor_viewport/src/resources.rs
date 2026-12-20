//! 仅渲染世界持有的前景着色器、深度布局和动态顶点缓冲。

use bevy::{prelude::*, render::render_resource::{BindGroupLayoutDescriptor, RawBufferVec}};
use feathrise_editor_core::viewport::ForegroundVertex;

#[derive(Resource)]
pub(super) struct ForegroundPipeline {
    pub(super) shader: Handle<Shader>,
    pub(super) depth_layouts: [BindGroupLayoutDescriptor; 2],
}

#[derive(Resource)]
pub(super) struct ForegroundBuffer(pub(super) RawBufferVec<ForegroundVertex>);
