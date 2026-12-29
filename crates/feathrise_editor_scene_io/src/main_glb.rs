//! 普通场景加载和外部编辑交接从同一份主 GLB 取得摆放、文件夹和动画。

use std::{path::PathBuf, sync::Arc};

use bevy::tasks::AsyncComputeTaskPool;
use feathrise_editor_animation_model::data::GlbExternalSnapshot;
use feathrise_editor_scene_glb::{motion::SceneMotionGlb, placement_folders};
use feathrise_editor_scene_model::{
    io::main_glb::MainSceneGlb, motion::SceneMotionDocument,
    source_glbs::{MainPlacementBasis, OriginalGlb},
};
use feathrise_scene_content::authoring_io::bytes_hash;
use feathrise_scene_glb::read_scene_placements;

pub(super) async fn read_main_scene_glb(path: PathBuf, relative: String) -> Result<MainSceneGlb, String> {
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
                let placement_basis = MainPlacementBasis::capture(&placements, &folders)?;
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
    let original = OriginalGlb { canonical, bytes: bytes.clone() };
    feathrise_editor_scene_files::check_frozen_source(&path, &original, &external)?;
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
