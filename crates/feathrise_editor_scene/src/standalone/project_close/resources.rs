//! 仅独立编辑器持有一条工程保存队列；取消不丢弃原有在途任务句柄。

use super::types::{AnimationCloseDrafts, ProjectSaveProgress, SaveItem, SaveTarget};
use bevy::prelude::*;
use std::{collections::VecDeque, sync::Arc};

/// 地表仍是普通编辑器作者；完整实现由宿主注入，场景库不反向引用其实现包。
#[derive(Resource, Clone, Copy)]
pub struct ProjectCloseSaveAdapters {
    pub surface: fn(&mut World, u64) -> Result<(), String>,
}

pub use feathrise_editor_domain_api::project_save::ProjectAuthorAdapters;

#[derive(Resource, Default)]
pub(super) struct ProjectSaveState {
    pub progress: ProjectSaveProgress,
    pub queue: VecDeque<SaveItem>,
    pub animation: Option<AnimationSaveQueue>,
    pub awaiting_animation_inventory: bool,
    pub active: Option<ActiveSave>,
    pub failed_active: Option<ActiveSave>,
    pub cancel_after_active: bool,
}

#[derive(Clone)]
pub(super) struct AnimationSaveQueue {
    pub before: usize,
    pub index: usize,
    pub drafts: Arc<AnimationCloseDrafts>,
}

impl ProjectSaveState {
    pub(super) fn next_item(&mut self) -> Option<SaveItem> {
        if let Some(animation) = self.animation.as_mut() {
            if animation.before == 0 {
                if let Some((path, label)) = animation.drafts.entries.get(animation.index) {
                    let item = SaveItem {
                        target: SaveTarget::Animation(path.clone()),
                        label: label.clone(),
                    };
                    animation.index += 1;
                    return Some(item);
                }
                self.animation = None;
            } else {
                animation.before -= 1;
            }
        }
        self.queue.pop_front()
    }
}

#[derive(Clone)]
pub(super) struct ActiveSave {
    pub item: SaveItem,
    pub stage: SaveStage,
    pub catalog_before: Option<String>,
}

#[derive(Clone)]
pub(super) enum SaveStage {
    SelectingScene,
    Submitted { scene: Option<super::super::resources::SceneSaveWait> },
}
