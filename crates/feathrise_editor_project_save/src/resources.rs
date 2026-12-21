//! 工程保存按原文档顺序派发；取消不丢弃在途任务或未采用的回执。
use bevy::prelude::*;
use feathrise_editor_domain_api::project_save::types::{
    AnimationCloseDrafts, ProjectSaveProgress, SaveItem, SaveStage, SaveTarget,
};
use std::{collections::VecDeque, sync::Arc};

#[derive(Resource, Default)]
pub struct ProjectSaveState {
    pub progress: ProjectSaveProgress,
    pub queue: VecDeque<SaveItem>,
    pub animation: Option<AnimationSaveQueue>,
    pub awaiting_animation_inventory: bool,
    pub active: Option<ActiveSave>,
    pub failed_active: Option<ActiveSave>,
    pub cancel_after_active: bool,
}

#[derive(Clone)]
pub struct AnimationSaveQueue {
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
pub struct ActiveSave {
    pub item: SaveItem,
    pub stage: SaveStage,
    pub catalog_before: Option<String>,
}
