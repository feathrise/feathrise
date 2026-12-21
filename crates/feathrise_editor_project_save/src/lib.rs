//! 工程关闭、保存全部及重试的唯一队列。具体文件由作者原事务写入，Last 只核对回执。
mod queue;
mod resources;

use bevy::prelude::*;
pub use feathrise_editor_domain_api::project_save::ProjectSaveProgress;
use feathrise_editor_domain_api::project_save::ProjectSaveStep;
pub use queue::{cancel_project_save, project_save_progress, request_save_all};

pub struct ProjectSavePlugin;

impl Plugin for ProjectSavePlugin {
    fn build(&self, app: &mut App) {
        app.init_resource::<resources::ProjectSaveState>()
            .add_systems(Last, queue::advance_project_save.in_set(ProjectSaveStep));
    }
}

#[cfg(feature = "test-support")]
pub mod test_support {
    pub use super::queue::advance_project_save;
    pub use super::resources::{ActiveSave, ProjectSaveState};
}
