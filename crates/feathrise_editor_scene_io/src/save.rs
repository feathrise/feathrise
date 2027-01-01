//! 同一作者锁下校验引用、预留写入和删除目标，最后通过 SDK 的统一事务发布。
use feathrise_editor_assets::files::{
    asset_path_collision_key, decode_scene_catalog, safe_asset_path,
};
use feathrise_editor_scene_model::io::save::{DraftSaveError, SaveBatch};
use feathrise_scene_content::{SceneManifestAsset, ScenePlacementsAsset};
use feathrise_scene_save::authoring_transaction::commit_recoverable_writes_checked;
use std::path::Path;

#[cfg(feature = "validation")]
mod validation;

pub(super) fn check_references(
    root: &Path,
    manifest: &SceneManifestAsset,
    placements: &ScenePlacementsAsset,
) -> Result<(), String> {
    if placements
        .placements
        .iter()
        .any(|p| !p.collision_layer.is_world())
    {
        let catalog = feathrise_scene_content::CollisionCatalog::read(&root)?;
        for record in &placements.placements {
            if catalog.layer(record.collision_layer).is_none() {
                return Err(format!(
                    "对象 {} 的碰撞层已删除，请重新选择碰撞层",
                    record.id
                ));
            }
        }
    }
    if !manifest.subscenes.is_empty() {
        let catalog_path = root.join(feathrise_scene_content::SCENE_CATALOG_ASSET_PATH);
        let bytes =
            std::fs::read(&catalog_path).map_err(|e| format!("读取子场景引用目录失败：{e}"))?;
        let catalog = decode_scene_catalog(&catalog_path, &bytes)?;
        feathrise_scene_content::validate_saved_scene_instances(&root, &catalog, manifest)?;
    } // 同一作者锁内验证完整来源链，任何失败发生在首个stage创建之前。
    Ok(())
}

pub(super) fn commit(batch: SaveBatch<'_, '_>) -> Result<(), DraftSaveError> {
    let SaveBatch {
        root,
        mut writes,
        deletions,
        access,
        check_source,
    } = batch;
    let catalog_path = root.join(feathrise_scene_content::SCENE_CATALOG_ASSET_PATH);
    if let Some(index) = writes.iter().position(|write| write.path == catalog_path) {
        let catalog = writes.remove(index);
        writes.push(catalog); // 根水首次登记要在所有根/私有源、派生和容器清单完整发布之后。
    }
    let mut deletion_paths = Vec::with_capacity(deletions.len());
    for deletion in deletions {
        let path = safe_asset_path(&root, deletion.relative())?;
        let key = asset_path_collision_key(&path);
        if writes
            .iter()
            .any(|write| asset_path_collision_key(&write.path) == key)
        {
            return Err(format!("源 GLB「{}」仍是本次保存的输出文件", deletion.relative()).into());
        }
        deletion_paths.push(path);
    }
    if let Some(access) = access {
        // 未变的主 GLB 不在实际输出里。整笔写入与删除先取得同一个权限，再开始暂存。
        access.reserve_outputs(
            writes
                .iter()
                .map(|write| write.path.as_path())
                .chain(deletion_paths.iter().map(|path| path.as_path())),
        )?;
    }
    // SDK 回滚清单只包含已经替换的文件。保留拒绝当前替换的独立来源，不能把整批标成已回滚。
    let mut conflict = None;
    #[cfg(feature = "validation")]
    let mut probe = validation::Probe::arm(root, &mut writes, deletions.is_empty())?;
    let result = commit_recoverable_writes_checked(root, writes, |_index, path| {
        check_source(path).inspect_err(|_| conflict = Some(path.to_owned()))?;
        #[cfg(feature = "validation")]
        if let Some(probe) = &mut probe && probe.before_replace(_index, path)? {
            // 仅本轮自有夹具，首件已发布且观测文件已刷盘。异常退出不再进入 SDK 回滚或析构。
            std::process::exit(86);
        }
        Ok(())
    }).map_err(|failure| {
        let error = DraftSaveError::from_transaction(root, failure);
        match conflict {
            Some(path) => error.with_conflict(&path),
            None => error,
        }
    });
    #[cfg(feature = "validation")]
    if let Some(probe) = probe {
        probe.record(&result);
    }
    result
}
