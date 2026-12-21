//! 场景集成测试只观察生产信用、任务槽与来源序号，不替游戏侧写入回执。
pub use super::resources::Key;
use super::{EmbeddedAuthorPreviewState, poses, source};
use bevy::prelude::*;
use feathrise_scene_content::SceneId;
use std::sync::Arc;

impl EmbeddedAuthorPreviewState {
    pub fn epoch(&self) -> u64 {
        self.epoch
    }
    pub fn sequence(&self) -> u64 {
        self.sequence
    }
    pub fn offered(&self) -> bool {
        self.offered.is_some()
    }
    pub fn encoding(&self) -> bool {
        self.task.is_some()
    }
    pub fn acknowledged(&self) -> impl Iterator<Item = &Key> {
        self.acknowledged.keys()
    }

    pub fn capture_key(&mut self, world: &World, map: &SceneId) -> Option<Key> {
        source::capture(world, self, map).map(|(key, _, _)| key)
    }

    pub fn observe_terrain(&mut self, world: &World, map: &SceneId) -> usize {
        poses::observe(world, self, map);
        self.terrain_pose.pending_count()
    }

    pub fn pose_targets(&self) -> Option<&Arc<crate::embedded_snapshot::EmbeddedPoseTargets>> {
        self.applied_pose_targets
            .as_ref()
            .map(|credit| &credit.targets)
    }

    pub fn retire_stale(&mut self, world: &mut World) {
        poses::retire_stale(world, self);
    }
}
