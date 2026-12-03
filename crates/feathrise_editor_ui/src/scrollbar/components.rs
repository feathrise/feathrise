//! 标记使用共享滑条的作者视口，缓存每个轴的轨道以避免扫描正文子节点。

use bevy::prelude::*;

/// 附在实际负责 Overflow 和 ScrollPosition 的 Node 上。可按需切换 Node 的横纵溢出模式。
#[derive(Component, Clone, Default)]
#[require(ScrollPosition, ScrollAreaTracks)]
pub struct EditorScrollArea;

impl EditorScrollArea {
    /// 固定高度的工具栏可提前计入轨道厚度，避免内容换行时移动画布。
    pub const THICKNESS: f32 = 7.0;
}

/// 用户按下轨道或滑块时通知原视口，可取消等待中的程序定位。
#[derive(EntityEvent, Clone, Copy)]
pub struct EditorScrollbarPress {
    pub entity: Entity,
}

#[derive(Component, Default)]
pub(super) struct ScrollAreaTracks {
    pub horizontal: Option<Track>,
    pub vertical: Option<Track>,
}

#[derive(Clone, Copy)]
pub(super) struct Track {
    pub entity: Entity,
    pub thumb: Entity,
}
