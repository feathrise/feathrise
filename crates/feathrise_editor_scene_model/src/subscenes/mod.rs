//! 子场景引用的操作契约和当前可见文档快照。引用集合沿用作者草稿的 Arc。
pub mod components;
mod coordinates;
pub use coordinates::{ReferenceCoordinates, SceneReferenceCoordinates};

use bevy::{prelude::*, tasks::Task};
use feathrise_scene::{SubsceneActive, SubsceneInstance};
use feathrise_scene_content::{SceneId, SceneInstanceId, SceneInstancePlacement, SceneManifestAsset};
use std::sync::Arc;

pub type References = Arc<[SceneInstancePlacement]>;
pub type ReferenceTask = Task<Result<References, String>>;

/// 编辑器在原输入阶段校验当前场景、选择和历史。插件只接触被选引用的作者数据。
#[derive(Resource)]
pub struct SubsceneOperations {
    pub add: fn(SceneManifestAsset, SceneInstancePlacement, bool) -> ReferenceTask,
    pub rename: fn(SceneId, References, usize, String) -> ReferenceTask,
    pub numeric: fn(&[SceneInstancePlacement], &SceneInstanceId, usize, f32) -> Option<References>,
    pub freeze: fn(
        &SceneReferenceCoordinates, &SceneId, &SceneInstancePlacement,
        &Query<(&SubsceneInstance, &GlobalTransform)>, &Query<(), With<SubsceneActive>>,
    ) -> Result<ReferenceCoordinates, String>,
}

/// 始终先由场景会话选出本帧的变换预览，再绑定行、右键菜单和数值控件。
#[derive(SystemSet, Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct SubscenePanelPrepared;

#[derive(Resource, Default)]
pub struct SubscenePanel {
    pub scene_id: Option<SceneId>,
    pub revision: u64,
    pub references: References,
    pub selected: Option<SceneInstanceId>,
    pub reveal: Option<usize>,
    pub enabled: bool,
    pub checking: bool,
}
