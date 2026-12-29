//! 场景保存事务中的源 GLB 删除。提交前核对跨场景引用，提交后重验待删字节。
use feathrise_editor_assets::files::{asset_path_collision_key, read_scene_catalog,
    read_scene_manifest_for_reference_check, safe_asset_path};
use feathrise_editor_project_browser_model::file_operations::platform_path;
use feathrise_editor_scene_model::source_glbs::deletion::*;
use feathrise_scene_content::{SceneId, ScenePlacementRecord};
use feathrise_scene_glb::read_scene_placements;
use std::{collections::{BTreeMap, BTreeSet}, path::{Path, PathBuf}};

pub fn backend() -> GlbDeletionBackend { GlbDeletionBackend { index, preflight, finish } }

fn index(root: PathBuf, pending: GlbDeletions) -> GlbDeletionSources {
    let mut relative_keys = BTreeSet::new();
    let files = pending.values().map(|deletion| {
        relative_keys.insert(asset_path_collision_key(Path::new(deletion.relative())));
        root.join(deletion.relative())
    }).collect::<Vec<_>>().into();
    GlbDeletionSources { root, pending, files, relative_keys }
}

/// 只在正常保存的已有后台事务中读取项目目录及摆放。失败发生在开始写入前。
fn preflight<'a>(root: &Path, draft: DeletionDraft<'a>) -> Result<Vec<&'a GlbDeletion>, String> {
    if draft.pending.is_empty() { return Ok(Vec::new()); }
    let mut targets = BTreeMap::<_, &GlbDeletion>::new();
    for deletion in draft.pending.values() {
        let key = asset_path_collision_key(Path::new(deletion.relative()));
        let previous = targets.entry(key).or_insert(deletion);
        if !previous.same_version(deletion) {
            return Err(format!("同一源 GLB 的待删除版本不同：{}", deletion.relative()));
        }
    }
    for deletion in targets.values() { feathrise_editor_scene_files::verify_deletion(root, deletion)?; }
    let key = |path: &str| asset_path_collision_key(Path::new(path));
    let shared = |scene: &SceneId, relative: &str| format!("源 GLB「{relative}」仍被场景 {scene} 使用；请移除引用或撤销文件删除");
    let verify_records = |scene: &SceneId, records: &[ScenePlacementRecord]| {
        for record in records {
            if let Some(target) = targets.get(&key(&record.asset_path)) {
                return Err(shared(scene, target.relative()));
            }
        }
        Ok(())
    };
    let verify_path = |scene: &SceneId, path: &str| {
        targets.get(&key(path)).map_or(Ok(()), |target| Err(shared(scene, target.relative())))
    };
    verify_records(draft.scene, draft.placements)?;
    verify_path(draft.scene, &draft.path)?;
    for path in draft.edits.paths() {
        verify_path(draft.scene, path)?;
    }
    verify_path(draft.scene, &draft.manifest.terrain.glb_path)?;
    for terrain in draft.manifest.terrains.as_deref().into_iter().flatten() {
        verify_path(draft.scene, &terrain.terrain.glb_path)?;
    }
    let catalog = read_scene_catalog(root)
        .map_err(|error| format!("核对 GLB 引用时场景目录不可用：{error}"))?;
    for entry in catalog.scenes.iter().filter(|entry| &entry.id != draft.scene) {
        let relative = entry.placements_path();
        verify_path(&entry.id, &relative)?;
        let path = safe_asset_path(root, &relative)?;
        let bytes = std::fs::read(&path).map_err(|error| format!("读取场景 {} 摆放以核对 GLB 引用失败：{error}", entry.id))?;
        let placements = read_scene_placements(&bytes, &relative)?;
        if placements.scene_id != entry.id {
            return Err(format!("场景 {} 摆放身份不一致，无法核对 GLB 引用", entry.id));
        }
        verify_records(&entry.id, &placements.placements)?;
        let manifest = read_scene_manifest_for_reference_check(root, entry)?;
        verify_path(&entry.id, &manifest.terrain.glb_path)?;
        for terrain in manifest.terrains.as_deref().into_iter().flatten() {
            verify_path(&entry.id, &terrain.terrain.glb_path)?;
        }
    }
    Ok(targets.into_values().collect())
}

/// 场景已持久化且作者锁仍在。文件失败时保留源，报告实际的部分完成结果。
fn finish(root: &Path, deletions: Vec<&GlbDeletion>) -> GlbDeletionReceipt {
    let mut receipt = GlbDeletionReceipt::default();
    for deletion in deletions {
        let result = feathrise_editor_scene_files::verify_deletion(root, deletion).and_then(|path| {
            std::fs::remove_file(&path).map_err(|error| format!("永久删除源 GLB 失败：{error}"))?;
            Ok(platform_path(&path))
        });
        match result {
            Ok(path) => { receipt.removed.insert(path); }
            Err(error) => receipt.failures.push(format!("「{}」{error}", deletion.relative())),
        }
    }
    receipt
}
