//! 场景集成测试使用与插件内部回归相同的真实调度和夹具。

pub use super::{
    components::ThumbnailRoot,
    demand::sync_demand,
    fixtures::{Fixture, current_state, job, source},
    jobs::{drive_jobs, ensure_view, poll_reloaded_assets},
    presentation::sync_presentation,
    resources::ThumbnailState,
    types::{InspectionResult, JobPhase, WindowKey},
};
use bevy::prelude::*;
pub const IMAGE_SIZE: u32 = super::constants::IMAGE_SIZE;

pub fn install_presentation(app: &mut App) {
    super::install_resources(app);
    super::install_presentation(app);
}

/// 真实离屏测试逐项设置输入和 COPY_SRC，其余流程与正式串行相机一致。
pub fn install_gpu(app: &mut App) {
    super::install_resources(app);
    super::install_pipeline(app);
}
