//! F12场景编辑器跨界面与作者事务共享的固定输入边界。

pub(crate) use feathrise_editor_scene_model::workbench::constants::*;

/// 场景Clipmap后台入口与添加地形面板共用厘米下限；不足一格仍保留来源两端。
pub(crate) const MIN_NEW_SCENE_EXTENT_METERS: f32 = 0.01;
/// 单轴允许的最大世界尺寸；与受检大场景量级一致，同时限制坐标与派生资源跨度。
pub(crate) const MAX_NEW_SCENE_EXTENT_METERS: f32 = 8_192.0;
/// 新建稀疏作者地形的默认目标格距；显示LOD和作者精度分离。
pub(crate) const TARGET_TERRAIN_CELL_METERS: f32 = 2.0;
/// 作者可输入的最细目标边长；所有合法场景尺寸都允许选择。
pub(crate) const MIN_TERRAIN_CELL_METERS: f32 = 0.125;
/// 作者可输入的最粗目标边长；两轴实际格距与逻辑格点数在弹框同步预览。
pub(crate) const MAX_TERRAIN_CELL_METERS: f32 = 64.0;
/// 水层静止水位允许的最低世界Y；沿用旧按钮作者域的防损坏边界。
pub(crate) const MIN_WATER_LEVEL_METERS: f32 = -10_000.0;
/// 水层静止水位允许的最高世界Y；沿用旧按钮作者域的防损坏边界。
pub(crate) const MAX_WATER_LEVEL_METERS: f32 = 10_000.0;
/// 水位输入保留到毫米；比旧半米步进精确，同时仍处在`f32`大场景坐标的有效精度内。
pub(crate) const WATER_LEVEL_INPUT_DECIMALS: u8 = 3;

/// F12 Mesh 植被预览只在正式运行时层 ID 的最高位增加会话所有权隔离标记。
pub(crate) use feathrise_editor_monitor_model::EDITOR_VEGETATION_PREVIEW_LAYER_BIT;

pub(crate) use feathrise_editor_scene_model::browser::constants::*;
