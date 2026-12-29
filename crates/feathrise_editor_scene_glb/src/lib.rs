//! 场景来源 GLB 的受检编辑与主场景合并。草稿由模型共享，磁盘冻结由来源文件库负责。
pub mod mesh_properties;
pub mod motion;
pub mod placement_folders;
pub mod primitive;
pub mod publication;
pub mod scene_native_merge;
pub mod surface;
pub use primitive::add as append_primitive;

use bevy::{prelude::{Mat4, Transform}, tasks::{AsyncComputeTaskPool, TaskPool}};
#[cfg(any(test, feature = "test-support"))]
use bevy::prelude::Vec3;
use feathrise_editor_animation_model::data::{AnimationDocument, GlbStructure, verify_scene_mesh_edit};
use feathrise_editor_scene_model::source_glbs::*;
use feathrise_editor_scene_files::{freeze_baseline_async, freeze_source_with_original};
use std::{path::Path, sync::{Arc, atomic::AtomicBool}};

pub async fn read_node_async(
    root: &Path,
    target: &SourceGlbTarget,
    draft: &SourceGlbEdits,
) -> Result<(Transform, Mat4, SourceMeshProperties, Option<feathrise_editor_animation_model::data::MeshGeometry>, String), String> {
    let source = freeze_source_with_original(root, draft, &target.path).await?;
    let target = target.clone();
    let draft = draft.clone();
    AsyncComputeTaskPool::get_or_init(TaskPool::new).spawn(async move {
        let document = source.structure()?;
        let target = target.for_version(&document, &draft)?;
        let node = target.node(&document)?;
        let scene = target.node.as_ref().expect("已核对节点地址").scene;
        Ok((document.node_transform(node)?, document.node_parent_matrix(scene, node)?,
            mesh_properties::read(&document, node)?, document.mesh_geometry(node), source.hash().to_owned()))
    }).await
}

/// 草稿可能先改过动画或材质；先冻结磁盘基线，再用同一校验保护原作者配方。
pub async fn load_mesh_baseline(root: &Path, relative: &str, draft: &SourceGlbEdits)
    -> Result<Option<Arc<GlbStructure>>, String>
{
    let Some(version) = draft.version(relative) else { return Ok(None); };
    // 文件和外链已经冻结。首次转换后不得再拿带创建参数的磁盘原件约束已授权的网格。
    if let Some(baseline) = version.baseline() { return Ok(Some(baseline)); }
    let (bytes, _, external) = freeze_baseline_async(root, draft, relative).await?;
    let baseline = AsyncComputeTaskPool::get_or_init(TaskPool::new).spawn(async move {
        external.open_structure(&bytes)
    }).await?;
    Ok(Some(Arc::new(baseline)))
}

/// 新增、迁移等整文件操作没有单一目标，不能借用网格转换的授权。
pub fn verify_whole_mesh_source(document: &GlbStructure, baseline: Option<&GlbStructure>) -> Result<(), String> {
    verify_scene_mesh_edit(document)?;
    if let Some(baseline) = baseline { verify_scene_mesh_edit(baseline)?; }
    Ok(())
}

/// 读取与写入核对相同的节点。创建参数由文档负责展开，只有经过校验的转换才能更新基线。
/// 不能把旧草稿中失效的参数当作已经完成转换，绕过仍有效的原配方。
fn checked_mesh_node(document: &GlbStructure, baseline: Option<&GlbStructure>, source: &SourceGlbTarget,
    cancel: &AtomicBool) -> Result<usize, String> {
    let node = source.node(document)?;
    if let Some(baseline) = baseline {
        verify_native_mesh_partition(baseline, node, cancel)?;
        if baseline.node_extra(node, "feathrise_builtin")?.is_some()
            && let Some(before) = feathrise_scene_glb::read_scene_author_mesh_node(&baseline.encode()?, node)?
            && feathrise_scene_glb::read_scene_author_mesh_node(&document.encode()?, node)?
                .is_none_or(|current| current.id != before.id)
        {
            return Err("场景作者网格的创建参数已失效，请重新加载来源".into());
        }
    }
    Ok(node)
}

/// 在后台冻结源节点的全部图元；优先读取场景草稿，并核对源文件和节点身份。
/// 选区、手势、UV 和修改器必须读同一份完整文档；磁盘仅用于核对基线与外链。
async fn open_mesh_document(root: &Path, target: &SourceGlbTarget, draft: &SourceGlbEdits, cancel: &AtomicBool)
    -> Result<(FrozenSource, Arc<AnimationDocument>, usize), String> {
    let frozen = freeze_source_with_original(root, draft, &target.path).await?;
    let baseline = load_mesh_baseline(root, &target.path, draft).await?;
    check_edit_cancel(cancel)?;
    let document = frozen.document()?;
    let node = document.inspect_structure(|structure| {
        checked_mesh_node(structure, baseline.as_deref(), &target.for_version(structure, draft)?, cancel)
    })?;
    Ok((frozen, document, node))
}

#[cfg(any(test, feature = "test-support"))]
pub fn read_node(root: &Path, target: &SourceGlbTarget, draft: &SourceGlbEdits)
    -> Result<(Transform, Mat4, SourceMeshProperties, Option<feathrise_editor_animation_model::data::MeshGeometry>, String), String>
{
    bevy::tasks::block_on(read_node_async(root, target, draft))
}

#[cfg(any(test, feature = "test-support"))]
pub fn read_mesh(root: &Path, target: &SourceGlbTarget, draft: &SourceGlbEdits)
    -> Result<(usize, Vec<(Vec<Vec3>, Vec<u32>)>, String), String>
{
    let cancel = AtomicBool::new(false);
    let (source, document, node) = bevy::tasks::block_on(open_mesh_document(root, target, draft, &cancel))?;
    let (mesh, primitives, _, _) = document.inspect_editable_mesh(node, |s| read_editable_geometry(s, node, &cancel))?;
    Ok((mesh, primitives, source.hash().to_owned()))
}

#[cfg(test)]
mod mesh_source_tests {
    use super::*;
    use std::path::PathBuf;
    use feathrise_editor_scene_model::tree::mounted::MountedFile;
    use feathrise_scene_content::authoring_io::bytes_hash;
    use feathrise_scene_content::{ScenePlacementsAsset, SCENE_SCHEMA_VERSION};
    use feathrise_scene_glb::write_scene_placements_glb;
    use serde_json::json;

    #[test]
    fn stale_draft_hash_does_not_hide_valid_recipes_in_the_disk_baseline() {
        let scene: ScenePlacementsAsset = serde_json::from_value(json!({
            "schema_version": SCENE_SCHEMA_VERSION, "scene_id": "SCENE-guard",
            "placements": [{"id":"box", "asset_target":{"kind":"cuboid", "size_mm":[1000,1000,1000],
                "color_srgb":[128,128,128], "roughness_milli":500, "collision":true},
                "translation":[0,0,0], "yaw_degrees":0, "scale":[1,1,1]}]
        })).unwrap();
        let original = write_scene_placements_glb(&scene, "model.glb", None).unwrap();
        let root = std::env::temp_dir().canonicalize().unwrap();
        let nonce = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos();
        let relative = format!("feathrise-recipe-{}-{nonce}.glb", std::process::id());
        let path = root.join(&relative);
        struct TempFile(PathBuf);
        impl Drop for TempFile { fn drop(&mut self) { let _ = std::fs::remove_file(&self.0); } }
        let _temp = TempFile(path.clone());
        std::fs::write(&path, &original).unwrap();

        // 模拟另一项草稿修改了文件级几何哈希；正式基线仍有可恢复的作者配方。
        let mut document = GlbStructure::from_bytes(&original).unwrap();
        document.set_node_extra(0, "feathrise_geometry_hash", Some(json!("stale"))).unwrap();
        assert!(verify_scene_mesh_edit(&document).is_ok());
        let bytes = document.encode().unwrap();
        let mut draft = SourceGlbEdits::default();
        let loaded = bevy::tasks::block_on(freeze_source_with_original(&root, &draft, &relative)).unwrap();
        let checked = CheckedSourceFile {
            document: loaded.external().open_document(bytes.clone()).unwrap(),
            file_hash: bytes_hash(&bytes), file: MountedFile::from_bytes(&path, &bytes).unwrap(),
            bytes: Arc::new(bytes), preview_requires_rewrite: false, cleanup: None,
            material_changes: Arc::default(),
        };
        let source = SourceGlbTarget { path: relative.clone(), world: Mat4::IDENTITY, node: None };
        draft.record_file(relative.clone(), loaded, checked, Arc::default(), &source, false);
        let baseline = bevy::tasks::block_on(load_mesh_baseline(&root, &relative, &draft)).unwrap();
        assert!(verify_whole_mesh_source(&document, baseline.as_deref()).unwrap_err().contains("作者网格"));
        let target = SourceGlbTarget { path: relative.clone(), world: Mat4::IDENTITY,
            node: Some(SourceNodeAddress { scene: 0, index: 1, path: document.node_path_in_scene(0, 1).unwrap().into(),
                mesh: Some(document.node(1).unwrap().mesh.unwrap() as u32) }) };
        assert!(read_mesh(&root, &target, &draft).unwrap_err().contains("创建参数已失效"));
        std::fs::write(&path, b"external change").unwrap();
        assert!(bevy::tasks::block_on(load_mesh_baseline(&root, &relative, &draft)).err().unwrap().contains("外部修改"));
    }
}
