//! 场景资料与主 GLB 的标准场景名同批发布，备注更新不触碰 GLB 和地形。
use bevy::{prelude::*, tasks::IoTaskPool};
use feathrise_editor_assets::files::{decode_scene_catalog, safe_asset_path};
use feathrise_editor_scene_model::browser::{
    folders::normalize_scene_name, resources::SceneFolderPersistence,
    scene_name::{check_main_name, checked_position},
    types::{EditedScene, SceneEditRequest, SceneEditTarget, SceneEditTask},
};
use feathrise_scene_save::authoring_transaction::{PreparedWrite, commit_prepared_writes_checked};
use feathrise_scene_content::{
    authoring_io::{bytes_hash, edit_json_bytes, file_hash, parse_json_bytes},
    SCENE_CATALOG_ASSET_PATH, SceneCatalogEntry, SceneManifestAsset,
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
    let mut catalog = decode_scene_catalog(&catalog_path, &catalog_bytes)?;
    let manifest_relative = expected.manifest_path();
    let manifest_path = safe_asset_path(root, &manifest_relative)?;
    let manifest_bytes =
        std::fs::read(&manifest_path).map_err(|error| format!("读取场景清单失败：{error}"))?;
    let mut manifest: SceneManifestAsset = parse_json_bytes(&manifest_bytes)
        .map_err(|error| format!("场景清单{}损坏：{error}", manifest_path.display()))?;
    let position = checked_position(
        &catalog, &manifest, &expected.id, &expected.folder, expected.placements_glb, &expected.display_name,
    )?;
    if manifest.id != target.id
        || manifest.display_name != target.original_name
        || manifest.notes != target.original_notes
    {
        return Err("场景资料已被其他操作修改，请重新打开".into());
    }
    // 资料编辑不触发整图版本迁移。只将名称和备注的差异合入原件，保留旧配置与扩展词元。
    manifest.display_name.clone_from(&name);
    manifest.notes = notes.into();
    let name_changed = name != expected.display_name;
    let mut writes = vec![PreparedWrite::new(
        manifest_path.clone(),
        edit_json_bytes(&manifest_path, &manifest_bytes, &manifest)?,
    )];
    if name_changed {
        catalog.scenes[position].display_name.clone_from(&name);
        writes.push(PreparedWrite::new(
            catalog_path.clone(),
            edit_json_bytes(&catalog_path, &catalog_bytes, &catalog)?,
        ));
    }
    // 先写可回滚的主 GLB，再发布目录。每次替换都比对本批读取的确切版本。
    let mut glb_baseline = None;
    let mut glb_hashes = None;
    if expected.placements_glb {
        let path = safe_asset_path(root, &expected.placements_path())?;
        let bytes = std::fs::read(&path).map_err(|e| format!("读取主场景失败：{e}"))?;
        // 只改备注也要确认仍在编辑同一份场景资料，不能把旧表单中的名称写回索引。
        let standard = feathrise_scene_glb::read_scene_glb_name(&bytes, expected.id.as_str())?;
        check_main_name(standard, &expected.display_name, &name)?;
        let before = bytes_hash(&bytes);
        if name_changed
            && let Some(next) = feathrise_scene_glb::sync_scene_glb_names(&bytes, expected.id.as_str(), &name)?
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
