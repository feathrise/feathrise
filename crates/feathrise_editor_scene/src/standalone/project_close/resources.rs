//! 仅独立编辑器持有一条工程保存队列；取消不丢弃原有在途任务句柄。

use super::types::{AnimationCloseDrafts, ProjectAuthorAdapter, ProjectSaveProgress, SaveItem, SaveTarget};
use bevy::prelude::*;
use std::{collections::VecDeque, sync::Arc};

/// 地表仍是普通编辑器作者；完整实现由宿主注入，场景库不反向引用其实现包。
#[derive(Resource, Clone, Copy)]
pub struct ProjectCloseSaveAdapters {
    pub surface: fn(&mut World, u64) -> Result<(), String>,
}

/// 当前应用装配的外部作者事务；固定上限避免错误装配不断追加回调。
#[derive(Resource, Default)]
pub struct ProjectAuthorAdapters {
    pub(super) entries: Vec<ProjectAuthorAdapter>,
}

impl ProjectAuthorAdapters {
    pub fn register(&mut self, adapter: ProjectAuthorAdapter) -> Result<(), String> {
        if adapter.domain.is_empty()
            || self
                .entries
                .iter()
                .any(|item| item.domain == adapter.domain)
        {
            return Err(format!("作者保存域为空或重复：{}", adapter.domain));
        }
        if self.entries.len() >= 16 {
            return Err("作者保存参与者超过当前装配上限16，原队列保持".into());
        }
        self.entries.push(adapter);
        self.entries.sort_by_key(|item| (item.order, item.domain));
        Ok(())
    }
}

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
