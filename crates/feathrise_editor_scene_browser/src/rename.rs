//! 只核对和更新目录及场景清单中的名称与备注，不重新生成地形和场景内容。
use bevy::{prelude::*, tasks::IoTaskPool};
use feathrise_editor_assets::files::safe_asset_path;
use feathrise_editor_scene_model::browser::{
    folders::normalize_scene_name, resources::SceneFolderPersistence,
    types::{EditedScene, SceneEditRequest, SceneEditTarget, SceneEditTask},
};
use feathrise_scene_content::authoring_transaction::{PreparedWrite, commit_prepared_writes_checked};
use feathrise_scene_content::{
    SCENE_CATALOG_ASSET_PATH, SceneCatalogAsset, SceneCatalogEntry, SceneManifestAsset,
};
use std::path::Path;


pub(crate) fn start(mut persistence: ResMut<SceneFolderPersistence>) {
    if !matches!(persistence.rename_task, Some(SceneEditTask::Queued(_))) { return; }
    let Some(SceneEditTask::Queued(request)) = persistence.rename_task.take() else { return; };
    persistence.rename_task = Some(SceneEditTask::Running(IoTaskPool::get().spawn(async move {
        let SceneEditRequest { root, entry, target, name, notes } = *request;
        (entry.manifest_path(), edit_on_disk(&root, &entry, &target, &name, &notes))
    })));
}

pub fn edit_on_disk(
    root: &Path,
    expected: &SceneCatalogEntry,
    target: &SceneEditTarget,
    name: &str,
    notes: &str,
) -> Result<EditedScene, String> {
    let name = normalize_scene_name(name)?;
    let catalog_path = safe_asset_path(root, SCENE_CATALOG_ASSET_PATH)?;
    let catalog_bytes =
        std::fs::read(&catalog_path).map_err(|error| format!("读取场景目录失败：{error}"))?;
    let catalog: SceneCatalogAsset =
        serde_json::from_slice(&catalog_bytes).map_err(|error| format!("场景目录损坏：{error}"))?;
    if catalog.schema_version != feathrise_scene_content::SCENE_SCHEMA_VERSION
        || catalog
            .scenes
            .iter()
            .filter(|entry| entry.id == expected.id)
            .count()
            != 1
    {
        return Err("场景目录版本或场景唯一身份无效".into());
    }
    let entry = catalog
        .scenes
        .iter()
        .find(|entry| entry.id == expected.id)
        .ok_or("待编辑场景已从目录移除")?;
    if entry.folder != expected.folder || entry.display_name != expected.display_name {
        return Err("场景名称或目录已被其他操作修改，请刷新后重试".into());
    }
    let manifest_relative = entry.manifest_path();
    let manifest_path = safe_asset_path(root, &manifest_relative)?;
    let manifest_bytes =
        std::fs::read(&manifest_path).map_err(|error| format!("读取场景清单失败：{error}"))?;
    let manifest: SceneManifestAsset = serde_json::from_slice(&manifest_bytes)
        .map_err(|error| format!("场景清单损坏：{error}"))?;
    if manifest.schema_version != feathrise_scene_content::SCENE_SCHEMA_VERSION
        || manifest.id != target.id
        || manifest.display_name != target.original_name
        || manifest.notes != target.original_notes
    {
        return Err("场景资料已被其他操作修改，请重新打开".into());
    }
    // 仅覆盖资料字段，保留磁盘上的完整网格和LOD；不加载高度源或创建运行时几何候选。
    let mut catalog_value: serde_json::Value =
        serde_json::from_slice(&catalog_bytes).map_err(|error| error.to_string())?;
    let mut manifest_value: serde_json::Value =
        serde_json::from_slice(&manifest_bytes).map_err(|error| error.to_string())?;
    let position = catalog
        .scenes
        .iter()
        .position(|entry| entry.id == expected.id)
        .ok_or("目标场景已不存在")?;
    catalog_value["scenes"][position]["display_name"] = name.clone().into();
    manifest_value["display_name"] = name.clone().into();
    if notes.is_empty() {
        manifest_value
            .as_object_mut()
            .ok_or("场景清单不是JSON对象")?
            .remove("notes");
    } else {
        manifest_value["notes"] = notes.into();
    }
    let name_changed = name != expected.display_name;
    let mut writes = vec![PreparedWrite::new(
        manifest_path.clone(),
        serde_json::to_vec_pretty(&manifest_value).map_err(|error| error.to_string())?,
    )];
    if name_changed {
        writes.push(PreparedWrite::new(
            catalog_path.clone(),
            serde_json::to_vec_pretty(&catalog_value).map_err(|error| error.to_string())?,
        ));
    }
    // 同一事务保留目录与清单的精确字节基线，外部更新仍会阻止部分发布并回滚。
    commit_prepared_writes_checked(writes, |_, path| {
        if std::fs::read(&catalog_path).map_err(|error| error.to_string())? != catalog_bytes {
            return Err("场景目录已被外部修改，已停止资料编辑".to_owned());
        }
        let baseline = if path == catalog_path {
            &catalog_bytes
        } else {
            &manifest_bytes
        };
        if std::fs::read(path).map_err(|error| error.to_string())? != *baseline {
            return Err(format!("{}已被外部修改，已停止资料编辑", path.display()));
        }
        Ok(())
    })
    .map_err(|error| error.message().to_owned())?;
    Ok(EditedScene {
        id: expected.id.clone(),
        name,
        notes: notes.into(),
        name_changed,
        manifest_path: manifest_relative,
    })
}
