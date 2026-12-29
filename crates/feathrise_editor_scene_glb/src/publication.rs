//! 在已有的源 GLB 后台编辑批次内生成完整候选。原件复核和整批采用仍由调用方负责。

use bevy::prelude::Transform;
use feathrise_editor_animation_model::data::GlbStructure;
use feathrise_editor_scene_model::{
    source_glbs::{CheckedSourceFile, FrozenSource, MainFileCleanup, SourceGlbEdits, SourceGlbTarget},
    tree::{main_file::MainFile, mounted::MountedFile},
};
use feathrise_scene_content::authoring_io::bytes_hash;
use std::{collections::BTreeMap, path::Path, sync::Arc};

/// 编码、几何保护和目录解析都成功后才记录这一份文件。字节相同不生成空历史。
pub fn stage_file(
    edits: &mut SourceGlbEdits,
    root: &Path,
    path: String,
    document: GlbStructure,
    loaded: FrozenSource,
    original_node_poses: Arc<BTreeMap<usize, Option<Transform>>>,
    original_target: &SourceGlbTarget,
    materials: bool,
    cleanup: &Option<(Arc<MainFile>, usize)>,
) -> Result<usize, String> {
    let base = loaded.file_bytes()?;
    let bytes = document.encode()?;
    if bytes == *base { return Ok(0); }
    // 替换文件不能悄悄引入尚未冻结的 URI，也不能在编辑时重读另一代资源。
    let document = loaded.external().open_document(bytes.clone())?;
    let preview_requires_rewrite = document.requires_self_contained_preview();
    // 非几何结构事务同样不能悄悄破坏同文件的作者配方或未知数据块。
    feathrise_scene_glb::verify_scene_author_geometry_preserved(&base, &bytes)?;
    let changed_bytes = bytes.capacity();
    let file = if cleanup.is_some() {
        MountedFile::from_scene_bytes(&root.join(&path), &bytes)?
    } else {
        MountedFile::from_bytes(&root.join(&path), &bytes)?
    };
    let mut material_changes = edits.version(&path).map(|v| v.material_changes.clone()).unwrap_or_default();
    if materials && cleanup.is_some() {
        // 只在后台比较这次清理实际改变的原生绑定。场景历史仍持有保存前的网格号和材质号。
        let old = feathrise_scene_glb::read_scene_placements(&base, &path)?;
        let new = feathrise_scene_glb::read_scene_placements(&bytes, &path)?;
        if old.placements.len() != new.placements.len() { return Err("清理材质改变了场景摆放数量".into()); }
        for (old, new) in old.placements.into_iter().zip(new.placements) {
            if old.id != new.id { return Err("清理材质改变了场景对象身份".into()); }
            if old.asset_target != new.asset_target {
                Arc::make_mut(&mut material_changes).entry(old.id)
                    .and_modify(|pair| pair.1 = new.asset_target.clone())
                    .or_insert((old.asset_target, new.asset_target));
            }
        }
    }
    let cleanup = cleanup.as_ref().map(|(main, count)| Arc::new(MainFileCleanup {
        before: main.clone(), after: main.after_cleanup(file.clone()), count: *count,
    }));
    let checked = CheckedSourceFile {
        document, file_hash: bytes_hash(&bytes), bytes: Arc::new(bytes), file,
        preview_requires_rewrite, cleanup, material_changes,
    };
    edits.record_file(path, loaded, checked, original_node_poses, original_target, materials);
    Ok(changed_bytes)
}
