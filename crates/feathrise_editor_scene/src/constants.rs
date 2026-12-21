//! F12场景编辑器跨界面与作者事务共享的固定输入边界。

pub(crate) use feathrise_editor_scene_model::workbench::constants::*;

/// 水层静止水位允许的最低世界Y；沿用旧按钮作者域的防损坏边界。
pub(crate) const MIN_WATER_LEVEL_METERS: f32 = -10_000.0;
/// 水层静止水位允许的最高世界Y；沿用旧按钮作者域的防损坏边界。
pub(crate) const MAX_WATER_LEVEL_METERS: f32 = 10_000.0;
/// 水位输入保留到毫米；比旧半米步进精确，同时仍处在`f32`大场景坐标的有效精度内。
pub(crate) const WATER_LEVEL_INPUT_DECIMALS: u8 = 3;

/// F12 Mesh 植被预览只在正式运行时层 ID 的最高位增加会话所有权隔离标记。
pub(crate) use feathrise_editor_monitor_model::EDITOR_VEGETATION_PREVIEW_LAYER_BIT;

pub(crate) use feathrise_editor_scene_model::browser::constants::*;
