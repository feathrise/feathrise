//! 通过真实场景引用打开源文档时，冻结从源场景到原世界的坐标框架。

use bevy::prelude::*;
use feathrise_scene_content::{SceneId, SceneInstancePath};
use std::collections::{BTreeMap, BTreeSet};


#[derive(Clone, Debug)]
pub struct ReferenceCoordinates {
    pub scene: SceneId,
    pub path: SceneInstancePath,
    pub world_from_scene: Mat4,
}

/// 外层框架属于一次正式进入。引用地址随运行实体更新，点击时按精确路径读取实例。
#[derive(Resource, Default)]
pub struct SceneReferenceCoordinates {
    pub current: Option<ReferenceCoordinates>,
    pub direct_instances: BTreeMap<SceneInstancePath, BTreeSet<Entity>>,
}

impl SceneReferenceCoordinates {
    pub fn world_from_scene(&self, scene: &SceneId) -> Mat4 {
        self.for_scene(scene).map_or(Mat4::IDENTITY, |frame| frame.world_from_scene)
    }

    pub fn instance_path(&self, scene: &SceneId) -> Option<&SceneInstancePath> {
        Some(&self.for_scene(scene)?.path)
    }

    fn for_scene(&self, scene: &SceneId) -> Option<&ReferenceCoordinates> {
        self.current.as_ref().filter(|frame| &frame.scene == scene)
    }

    pub fn adopt(&mut self, scene: &SceneId, pending: Option<ReferenceCoordinates>) {
        self.current = pending.filter(|frame| &frame.scene == scene);
    }

}
