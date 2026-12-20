//! 地表作者层删除、整图索引重映射与共享画布写侧的单任务事务入口。

mod helpers; // 场景的快照、历史和读侧适配。四槽写入统一由地表插件提供。
mod resources; // 删除与写侧物化共用一个后台任务槽。
mod systems; // 冻结输入、非阻塞轮询与同修订原子采用。
mod types; // 历史、笔划与完成值的会话身份。

pub(super) use helpers::apply_surface_authoring_change; // 统一撤销系统恢复同一份定义和两张作者图。
pub(crate) use helpers::surface_layer_weights; // 选层覆盖和植被建层读取同一份四槽作者权重。
pub(crate) use resources::SurfaceLayerEditTask; // 插件只注册一个有界后台资源。
pub(super) use systems::start_surface_materialization_if_shared; // 笔刷和局部撤销共用后台独立写侧。
pub(crate) use systems::{poll_surface_layer_edit, start_surface_layer_delete}; // UI提交稳定层身份，插件持续轮询。
pub(super) use types::{PendingSurfaceBrushSample, SurfaceAuthoringChange}; // 命令持有浅快照，笔刷冻结固定大小待补段。

#[cfg(test)] // 算法、生命周期与精确历史回归不进入正式构建。
mod tests; // 测试按纯数据边界验证失败时绝不发布半套地表。
