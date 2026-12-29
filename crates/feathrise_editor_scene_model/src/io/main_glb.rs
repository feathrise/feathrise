//! 从同一份主场景 GLB 读取摆放、文件夹和动画，供普通场景加载和外部编辑交接共用。

use std::{path::PathBuf, sync::Arc};

use bevy::tasks::AsyncComputeTaskPool;
use feathrise_editor_animation_model::data::{GlbExternalSnapshot, file_matches_bytes};
use feathrise_scene_content::{ScenePlacementsAsset, authoring_io::bytes_hash};
use feathrise_scene_glb::read_scene_placements;

use crate::{
    motion::SceneMotionDocument,
    placement_folders::{self, PlacementFolders},
};

pub struct MainSceneGlb {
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

pub async fn read_main_scene_glb(path: PathBuf, relative: String) -> Result<MainSceneGlb, String> {
    let canonical = path
        .canonicalize()
        .map_err(|error| format!("读取场景 GLB {} 失败：{error}", path.display()))?;
    let bytes = Arc::new(
        std::fs::read(&path)
            .map_err(|error| format!("读取场景 GLB {} 失败：{error}", path.display()))?,
    );
    let external = GlbExternalSnapshot::capture_async(&path, bytes.clone()).await?;
    let (placements, digest, motion, folders, placement_basis) = {
        let (path, bytes, external) = (path.clone(), bytes.clone(), external.clone());
        AsyncComputeTaskPool::get()
            .spawn(async move {
                let placements = read_scene_placements(&bytes, &relative)?;
                let digest = bytes_hash(&bytes);
                let folders = Arc::new(placement_folders::read_glb(&bytes)?);
                let placement_basis =
                    crate::source_glbs::MainPlacementBasis::capture(&placements, &folders)?;
                let motion = SceneMotionDocument::from_glb_frozen(
                    &path,
                    bytes.as_ref().clone(),
                    &placements,
                    external,
                )?;
                Ok::<_, String>((placements, digest, motion, folders, placement_basis))
            })
            .await?
    };
    // 整组解析期间发生路径或正文换代时，禁止把混合版本交给作者文档。
    let same_path = || path.canonicalize().ok().as_ref() == Some(&canonical);
    if !same_path()
        || !file_matches_bytes(&path, &bytes)
            .map_err(|error| format!("校验场景 GLB {} 失败：{error}", path.display()))?
        || !same_path()
    {
        return Err("场景 GLB 在打开期间已变化，请重新打开".into());
    }
    external.check_disk()?;
    Ok(MainSceneGlb {
        placements,
        digest,
        motion,
        folders,
        external,
        bytes,
        publish_placements: None,
        placement_basis,
    })
}
