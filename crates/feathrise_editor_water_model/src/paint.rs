//! 静水覆盖笔刷契约。坐标由场景按画布变换还原到米制，算法只访问 R8 遮罩。

use bevy::prelude::Vec3;

pub const MAX_WATER_GRID_VISITS_PER_FRAME: usize = 32_768; // R8固定主线程访问预算。
pub const MAX_WATER_STROKE_SAMPLES: usize = 32_768; // 内部临时块硬上限，不划分用户撤销事务。

/// 一段已经冻结的笔迹。插值数量由公共笔刷采样器按同一帧预算确定。
pub struct WaterMaskSegment {
    pub resolution: [u32; 2],
    pub world_min: [f32; 2],
    pub world_max: [f32; 2],
    pub from: Vec3,
    pub to: Vec3,
    pub radius: f32,
    pub erase: bool,
    pub amount: f32,
    pub dab_count: u32,
    pub cursor: usize,
}

/// 一次刷段的两份作者源是否真实变化。
#[derive(Clone, Copy, Default)]
pub struct WaterDabChanges {
    pub mask_changed: bool,   // R8至少一个像素变化。
    pub height_changed: bool, // 兼容旧复合历史接口；普通刷水始终为false。
}

pub enum WaterSegmentOutcome {
    Progressed {
        changed: WaterDabChanges,  // 本帧局部块的真实变化。
        next_cursor: usize,        // 下一帧从同一冻结线段的精确访问位置继续。
        complete: bool,            // 完整线段完成后才能推进连续鼠标端点。
        checkpoint_required: bool, // 临时块满时回收差分，整笔快照继续保留最初值。
    },
    Deferred, // R8仍被后台消费者持有，本帧不做整图复制。
}
