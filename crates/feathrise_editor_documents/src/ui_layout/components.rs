//! 设计尺寸与实际预览范围共享同一棵节点树。
use bevy::prelude::*;

#[derive(Component)]
pub(super) struct CanvasViewport;

#[derive(Component)]
pub(super) struct DesignCanvas(pub Vec2);
