//! 宿主仅提供场景着色选择及内嵌网格的线框偏好，模型标签自持对应视角。
pub mod components;
pub mod resources;
pub mod types;

use bevy::prelude::*;
#[derive(Resource, Clone, Copy, PartialEq)]
pub struct ShadingInputs {
    pub scene: types::ViewportShading,
    pub embedded_wire: Option<bool>,
}

#[derive(SystemSet, Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct ApplyShading;
