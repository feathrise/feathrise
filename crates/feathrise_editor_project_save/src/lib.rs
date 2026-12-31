//! 工程关闭、保存全部及重试的唯一队列。具体文件由作者原事务写入，Last 只核对回执。
mod queue;
mod resources;

use bevy::prelude::*;
pub use feathrise_editor_domain_api::project_save::{ProjectSaveProgress, ProjectSaveReport};
use feathrise_editor_domain_api::project_save::ProjectSaveStep;
pub use queue::{cancel_project_save, project_save_progress, request_save_all};

/// 与 SaveFilesObserved.request 同一标识。只对实际派发并轮询失败的原作者建立关联。
/// 调用方仍须匹配该请求的错误行，不能因文件发布成功就隐藏队列的采用错误。
pub fn project_save_failed_request(world: &World) -> Option<u64> {
    world.get_resource::<resources::ProjectSaveState>()?.failed_request
}

pub struct ProjectSavePlugin;

impl Plugin for ProjectSavePlugin {
    fn build(&self, app: &mut App) {
        app.init_resource::<resources::ProjectSaveState>()
            .init_resource::<ProjectSaveReport>()
            .add_systems(Last, (queue::observe_files, queue::advance_project_save).chain().in_set(ProjectSaveStep));
    }
}

#[cfg(feature = "test-support")]
pub mod test_support {
    pub use super::queue::advance_project_save;
    pub use super::resources::{ActiveSave, ProjectSaveState};
}
