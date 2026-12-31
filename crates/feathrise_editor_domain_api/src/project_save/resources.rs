//! 工程调度只持有作者入口和正式回执，场景、文件及预设草稿仍归各自所有者。
use super::types::{ProjectCloseSnapshot, SaveItem, SaveStage, SaveTarget};
use feathrise_editor_scene_model::io::save::SceneSaveWait;
use bevy::prelude::*;
use feathrise_scene_content::SceneId;

/// 地表仍是普通编辑器作者；完整实现由宿主注入，场景库不反向引用其实现包。
#[derive(Resource, Clone, Copy)]
pub struct ProjectCloseSaveAdapters {
    pub surface: fn(&mut World, u64) -> Result<(), String>,
}

/// 共享插件组装配时绑定一次。采集与回执查询不改变草稿，只有提交意图才可写入 World。
#[derive(Resource, Clone, Copy)]
pub struct ProjectSaveSources {
    pub collect: fn(&World) -> (ProjectCloseSnapshot, Vec<SaveItem>),
    pub planned: fn(&World, &SaveTarget) -> std::sync::Arc<[super::SaveFile]>,
    pub request_plans: fn(&mut World, &[SceneId]),
    pub poll_plans: fn(&mut World) -> bool,
    pub start: fn(&mut World, &SaveItem) -> Result<SaveStage, String>,
    pub poll: fn(&World, &SaveTarget, Option<&SceneSaveWait>) -> Result<bool, String>,
    pub selected: fn(&World, &SceneId) -> Result<bool, String>,
    pub cancelled: fn(&mut World),
}

/// Last 中先完成本帧动画清单采样，再按原业务顺序推进一笔保存。
#[derive(SystemSet, Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct ProjectSaveStep;
