//! 主场景 GLB 读取请求与同一批摆放、文件夹、动画的回执。

use std::{future::Future, path::PathBuf, pin::Pin, sync::Arc};

use bevy::tasks::AsyncComputeTaskPool;
use feathrise_editor_animation_model::data::GlbExternalSnapshot;
use feathrise_scene_content::ScenePlacementsAsset;

use crate::{motion::SceneMotionDocument, placement_folders::PlacementFolders};

/// 入口仅把函数指针带进 IO 任务，不保留世界或会话借用。
pub type ReadMainSceneGlb =
    fn(PathBuf, String) -> Pin<Box<dyn Future<Output = Result<MainSceneGlb, String>> + Send>>;

pub struct MainSceneGlb {
    pub standard_scene_name: Option<String>,
    pub placements: ScenePlacementsAsset,
    pub digest: String,
    pub motion: SceneMotionDocument,
    pub folders: Arc<PlacementFolders>,
    pub external: GlbExternalSnapshot,
    pub bytes: Arc<Vec<u8>>,
    pub publish_placements: Option<ScenePlacementsAsset>,
    pub placement_basis: crate::source_glbs::MainPlacementBasis,
}

impl MainSceneGlb {
    /// 仅定向采用需要第二份摆放快照。正式句柄和作者草稿在同一帧各移动一份完整值。
    pub async fn prepare_adoption(&mut self) {
        let placements = std::mem::take(&mut self.placements);
        let (placements, published) = AsyncComputeTaskPool::get()
            .spawn(async move {
                let published = placements.clone();
                (placements, published)
            })
            .await;
        self.placements = placements;
        self.publish_placements = Some(published);
    }
}
