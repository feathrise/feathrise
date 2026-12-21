//! 唯一捕获/编码槽。旧任务直到实际结束仍占槽，切换场景只取消采用资格。
use super::capture::Capture;
use bevy::{prelude::*, tasks::Task};
use feathrise_editor_scene_model::embedded::{EmbeddedSnapshot, SourceIdentity};
use std::sync::Arc;

#[derive(Resource, Default)]
pub struct SnapshotWorker {
    pub source: Option<SourceIdentity>,
    pub capture: Option<Capture>,
    pub task: Option<Task<(SourceIdentity, u64, Result<Arc<EmbeddedSnapshot>, String>)>>,
}
