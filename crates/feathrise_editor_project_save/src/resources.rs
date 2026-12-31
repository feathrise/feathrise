//! 工程保存按原文档顺序派发；取消不丢弃在途任务或未采用的回执。
use bevy::prelude::*;
use feathrise_editor_domain_api::project_save::SaveTargets;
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
    pub preparing_files: bool,
    /// 与非动画队列同序。GLB 原盘点已有冻结行，不能在受理时逐项复制。
    pub files: VecDeque<SaveTargets>,
    pub current_files: SaveTargets,
    pub active: Option<ActiveSave>,
    /// 保留未采用的原回执和对应错误。重试若在预检阶段取消，仍需原失败阻止直接关闭。
    pub failed_active: Option<(ActiveSave, String)>,
    /// 仅当前工程失败关联的作者请求。预检或队列尾部失败不能沿用旧回执。
    pub failed_request: Option<u64>,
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
                    self.current_files = animation.drafts.files.get(animation.index).map_or_else(
                        SaveTargets::default, |file| SaveTargets::new(Arc::from([file.clone()]), &mut false));
                    animation.index += 1;
                    return Some(item);
                }
                self.animation = None;
            } else {
                animation.before -= 1;
            }
        }
        self.current_files = self.files.pop_front().unwrap_or_default();
        self.queue.pop_front()
    }
}

#[derive(Clone)]
pub struct ActiveSave {
    pub item: SaveItem,
    pub stage: SaveStage,
    pub catalog_before: Option<String>,
    pub file_request: Option<feathrise_editor_domain_api::project_save::SaveFilesObserved>,
}
