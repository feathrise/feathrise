//! 共用时间轴分隔条的捕获身份与时间轴手势的鼠标所有权。

use bevy::prelude::*;

#[derive(Clone, Copy)]
pub(super) struct Capture {
    pub(super) splitter: Entity,
    pub(super) dock: Entity,
    pub(super) owner: u64,
    pub(super) revision: u64,
    pub(super) window: Entity,
    pub(super) window_scale: f32,
    pub(super) scale: f32,
}

/// 分隔条和视区平移在完成、取消帧仍占鼠标，总鼠标门到下一静默帧才归还。
#[derive(Resource, Default)]
pub struct TimelineDockPointer {
    pub(super) capture: Option<Capture>,
    pub owned_this_frame: bool,
}
