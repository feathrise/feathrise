//! 文档和预览共用同一个鼠标及滚轮捕获状态，取样不持有文档或场景资源。

use super::{ViewportHost, ViewportNavigationState};
use bevy::prelude::*;

#[derive(Clone, Copy, PartialEq, Eq)]
pub struct ViewportDrag {
    pub canvas: Entity,
    pub host: ViewportHost,
    pub button: MouseButton,
    pub generation: u64,
}

/// 一帧只读取一次设备输入，多个画布依次消费同一份所有权信息。
pub struct NavigationFrame<'a> {
    pub state: ViewportNavigationState,
    pub wheel_owner: Option<Entity>,
    pub mouse: &'a ButtonInput<MouseButton>,
    pub motion: Vec2,
    pub wheel: f32,
    pub timeline_wheel: bool,
}

pub struct NavigationCanvas {
    pub entity: Entity,
    pub host: ViewportHost,
    pub generation: u64,
    pub hovered: bool,
    pub height: f32,
}

/// 松手帧仍持有当前画布的指针，下一帧归还。
pub struct NavigationCapture {
    pub button: Option<MouseButton>,
    pub wheel_owned: bool,
}
