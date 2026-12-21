//! 独立编辑器常驻工程视口的只读作者投影：固定预算捕获元数据，后台编码完整运行源。
//! 复用生产 KTX2/GLB 格式，不触发保存、不清脏位，不改变原撤销历史和工程磁盘内容。

mod capture;
mod encode;
mod resources;
mod systems;
/// 只有场景集成测试需要精确控制迟到任务并核对分帧进度，普通宿主看不到工作槽。
#[cfg(feature = "test-support")]
pub mod test_support {
    pub use super::{capture::Capture, encode::encode, resources::SnapshotWorker, systems::advance};
}

use bevy::prelude::*;
pub use feathrise_editor_scene_model::embedded::{EmbeddedPoseTargets, EmbeddedSnapshot, EmbeddedSnapshotState};
use resources::SnapshotWorker;

/// 高度和草木沿同一规则读取直属地形。活动标记在批次根上，候选与退役实例仍可能保留资源。
pub(crate) fn active_terrain_id<'w>(
    world: &'w World,
    entity: Entity,
    map: &feathrise_scene_content::SceneId,
) -> Option<&'w feathrise_scene_content::TerrainId> {
    let instance = world.get::<feathrise_scene::SubsceneInstance>(entity)?;
    world.get::<feathrise_scene::SubsceneActive>(instance.batch)?;
    if &instance.path.root_scene_id != map || !instance.path.instances.is_empty() {
        return None;
    }
    instance.path.terrain_id.as_ref()
}

pub struct SnapshotCapturePlugin;

impl Plugin for SnapshotCapturePlugin {
    fn build(&self, app: &mut App) {
        app.init_resource::<feathrise_editor_core::retirement::AuthoringRetirement>()
            .init_resource::<EmbeddedSnapshotState>()
            .init_resource::<SnapshotWorker>()
            .add_systems(
                Update,
                systems::advance.after(feathrise_editor_core::SceneEditorSystemSet::Tasks),
            );
    }
}

/// 发起试玩时再次核对全部来源身份和未完成手势；旧成功帧不能替当前草稿提供信用。
pub fn ready_is_current(world: &World) -> bool {
    let Some(state) = world.get_resource::<EmbeddedSnapshotState>() else {
        return false;
    };
    state.enabled
        && !state.pending
        && state.error.is_none()
        && state
            .ready
            .as_ref()
            .is_some_and(|ready| ready.author_revision == state.revision)
        && world.get_resource::<SnapshotWorker>().is_some_and(|worker|
            worker.source.is_some() && worker.source == capture::source_identity(world))
        && systems::busy_reason(world).is_none()
}

/// 宿主的等待提示只读取固定状态，不扫描作者文档，也不把进度查询当作成功回执。
pub fn waiting_reason(world: &World) -> Option<&'static str> {
    let state = world.get_resource::<EmbeddedSnapshotState>()?;
    if !state.enabled || state.error.is_some() {
        return None;
    }
    if let Some(reason) = systems::busy_reason(world) {
        return Some(reason);
    }
    if !state.pending {
        return None;
    }
    let worker = world.get_resource::<SnapshotWorker>()?;
    Some(if worker.task.is_some() {
        "正在后台编码当前作者草稿"
    } else if worker.capture.is_some() {
        "正在按帧捕获当前作者草稿"
    } else {
        "正在准备当前作者草稿"
    })
}

/// 仅复制当前作者相机的小型数值；离屏图像、Entity 和 GPU 纹理都不进入进程合同。
pub fn capture_camera(world: &World) -> Option<(Transform, Projection)> {
    let camera = world
        .get_resource::<feathrise_editor_scene_model::viewport::SceneEditorViewportState>()?
        .camera;
    Some((
        *world.get::<Transform>(camera)?,
        world.get::<Projection>(camera)?.clone(),
    ))
}
