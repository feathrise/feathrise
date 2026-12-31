//! 场景资料与主 GLB 的标准场景名同批发布，备注更新不触碰 GLB 和地形。
use bevy::{prelude::*, tasks::IoTaskPool};
use feathrise_editor_assets::files::safe_asset_path;
use feathrise_editor_scene_model::browser::{
    folders::normalize_scene_name, resources::SceneFolderPersistence,
    scene_name::{check_main_name, checked_position},
    types::{EditedScene, SceneEditRequest, SceneEditTarget, SceneEditTask},
};
use feathrise_scene_save::authoring_transaction::{PreparedWrite, commit_prepared_writes_checked};
use feathrise_scene_content::{
    authoring_io::{bytes_hash, file_hash, parse_json_bytes},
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
    // 与整图保存、创建、复制和删除串行，防止资料表单和目录登记同时发布。
    let _author_lock = feathrise_scene_content::ContentAuthorLock::acquire(root)?;
    let catalog_path = safe_asset_path(root, SCENE_CATALOG_ASSET_PATH)?;
    let catalog_bytes =
        std::fs::read(&catalog_path).map_err(|error| format!("读取场景目录失败：{error}"))?;
    let catalog: SceneCatalogAsset =
        parse_json_bytes(&catalog_bytes).map_err(|error| format!("场景目录损坏：{error}"))?;
    let manifest_relative = expected.manifest_path();
    let manifest_path = safe_asset_path(root, &manifest_relative)?;
    let manifest_bytes =
        std::fs::read(&manifest_path).map_err(|error| format!("读取场景清单失败：{error}"))?;
    let manifest: SceneManifestAsset = parse_json_bytes(&manifest_bytes)
        .map_err(|error| format!("场景清单损坏：{error}"))?;
    let position = checked_position(
        &catalog, &manifest, &expected.id, &expected.folder, expected.placements_glb, &expected.display_name,
    )?;
    let entry = &catalog.scenes[position];
    if manifest.id != target.id
        || manifest.display_name != target.original_name
        || manifest.notes != target.original_notes
    {
        return Err("场景资料已被其他操作修改，请重新打开".into());
    }
    // 仅覆盖资料字段，保留磁盘上的完整网格和LOD；不加载高度源或创建运行时几何候选。
    let mut catalog_value: serde_json::Value =
        parse_json_bytes(&catalog_bytes).map_err(|error| error.to_string())?;
    let mut manifest_value: serde_json::Value =
        parse_json_bytes(&manifest_bytes).map_err(|error| error.to_string())?;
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
    // 先写可回滚的主 GLB，再发布目录。每次替换都比对本批读取的确切版本。
    let mut glb_baseline = None;
    let mut glb_hashes = None;
    if entry.placements_glb {
        let path = safe_asset_path(root, &entry.placements_path())?;
        let bytes = std::fs::read(&path).map_err(|e| format!("读取主场景失败：{e}"))?;
        // 只改备注也要确认仍在编辑同一份场景资料，不能把旧表单中的名称写回索引。
        let standard = feathrise_scene_glb::read_scene_glb_name(&bytes, entry.id.as_str())?;
        check_main_name(standard, &entry.display_name, &name)?;
        let before = bytes_hash(&bytes);
        if name_changed
            && let Some(next) = feathrise_scene_glb::sync_scene_glb_names(&bytes, entry.id.as_str(), &name)?
        {
            glb_hashes = Some((before.clone(), bytes_hash(&next)));
            writes.insert(0, PreparedWrite::new(path.clone(), next));
        }
        glb_baseline = Some((path, before));
    }
    commit_prepared_writes_checked(writes, |_, path| {
        if std::fs::read(&catalog_path).map_err(|error| error.to_string())? != catalog_bytes {
            return Err("场景目录已被外部修改，已停止资料编辑".to_owned());
        }
        if let Some((glb, before)) = &glb_baseline {
            // 主文件排在首项。其余索引发布时复核新版本，无写项时始终核对原版本。
            let expected = if path == glb { before } else {
                glb_hashes.as_ref().map_or(before, |(_, after)| after)
            };
            if file_hash(glb)? != *expected {
                return Err("主场景已被外部修改，已停止资料编辑".into());
            }
        }
        if path == manifest_path && std::fs::read(path).map_err(|error| error.to_string())? != manifest_bytes {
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
        glb_hashes,
        manifest_path: manifest_relative,
    })
}
