//! F12区域边界绘制、控制点编辑、可视预览和未保存碰撞同步。

mod cursor; // Clipmap 查询按稳定墙 ID 冻结作者落点。
mod edit; // 使用真实地面点击放置。
pub(crate) mod placement;
mod helpers;
mod pose;
pub(crate) use pose::{BoundaryPose, BoundaryShape, commit_geometry_change, commit_mesh_record, mesh_record};
pub(crate) use helpers::confirmed_path;
mod numeric_input; // 墙面高度复用公共数值框和单次碰撞重建事务。
pub(crate) mod objects; // 独立空气墙对象列表与单墙管理。
pub(crate) mod path_history;
mod preview; // Gizmo、状态文本和正式运行时未保存覆盖。 // 单对象作者变更与撤销共享身份检查。

pub(crate) use cursor::clipmap_cursor_target;
pub(crate) use edit::edit_boundary_from_viewport; // 插件输入与作者阶段注册入口。
pub(crate) use numeric_input::{
    BoundaryThicknessInputSlot, BoundaryThicknessInputState, handle_boundary_thickness_input,
    setup_boundary_thickness_input, sync_boundary_thickness_input,
}; // 主界面只组合槽位，稳定路径事务和独立灵敏度由边界领域拥有。
/// 放置、已完成以及公共网格编辑手势共用同一墙面颜色。
pub(crate) const SURFACE_COLOR: bevy::prelude::Color = bevy::prelude::Color::srgba(0.44, 0.44, 0.44, 0.36);

pub(crate) use preview::{draw_scene_boundaries, sync_boundary_text, sync_live_boundary_override}; // 插件显示与运行时同步阶段注册入口。
