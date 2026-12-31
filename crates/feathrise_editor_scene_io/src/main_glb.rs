//! 普通场景加载和外部编辑交接从同一份主 GLB 取得摆放、文件夹和动画。

use std::{path::PathBuf, sync::Arc};

use feathrise_editor_glb_edit::data::GlbExternalSnapshot;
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
    let (external, (standard_scene_name, placements, digest, motion, folders, placement_basis)) =
        GlbExternalSnapshot::capture_with_document(&path, bytes.clone(), move |source| {
            let glb = source.document();
            let bytes = glb.disk_bytes();
            let placements = read_scene_placements(bytes, &relative)?;
            let standard_scene_name = feathrise_scene_glb::scene_glb_name(
                glb.source_structure().json(), placements.scene_id.as_str(),
            )?;
            let digest = bytes_hash(bytes);
            let folders = Arc::new(placement_folders::read_root(glb.source_structure().json())?);
            let mut placement_basis = MainPlacementBasis::capture(&placements, &folders)?;
            // 复用后台已解码的原件和 SDK 的同一引用检查。检查错误仍由原保存预检处理。
            let document = glb.source_structure().json();
            if document["animations"].as_array().is_some_and(|clips| !clips.is_empty()) {
                placement_basis.needs_binding_repair = feathrise_scene_glb::references::inspect_document(document)
                    .is_ok_and(|report| !report.missing_bindings.is_empty());
            }
            let motion = SceneMotionDocument::from_captured_glb(source, &placements)?;
            Ok((standard_scene_name, placements, digest, motion, folders, placement_basis))
        }).await?;
    // 整组解析期间发生路径或正文换代时，禁止把混合版本交给作者文档。
    let original = OriginalGlb { canonical, bytes: bytes.clone() };
    feathrise_editor_scene_files::check_frozen_source(&path, &original, &external)?;
    Ok(MainSceneGlb {
        standard_scene_name,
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
