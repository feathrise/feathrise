//! 场景资料目录与 SDK 地形目录的独占边界。共享寻址不等于取得递归删除权限。
use feathrise_editor_assets::{
    files::{read_scene_manifest_for_reference_check, safe_asset_path},
    glb_metadata::ordinary,
};
use feathrise_scene_content::{
    SceneCatalogEntry, SceneId, SceneTerrainKind, SparseHeightDocument, TerrainId,
    authoring_io::read_json_file, sparse_height_manifest_terrain_id,
};
use std::{fs, io, path::Path};

pub(crate) fn same_path(left: &str, right: &str) -> bool {
    left == right || cfg!(windows) && left.to_lowercase() == right.to_lowercase()
}

pub(crate) fn folder_tail<'a>(folder: &str, path: &'a str) -> Option<(&'a str, &'a str)> {
    // 按完整分量定界，不能让 scenes/门 误匹配 scenes/门楼。
    let split = path
        .match_indices('/')
        .nth(folder.matches('/').count())
        .map_or(path.len(), |(index, _)| index);
    let (prefix, tail) = path.split_at(split);
    same_path(folder, prefix).then_some((prefix, tail))
}

pub(crate) fn contains_folder(folder: &str, path: &str) -> bool {
    folder_tail(folder, path).is_some()
}

pub(crate) fn overlaps(a: &str, b: &str) -> bool {
    contains_folder(a, b) || contains_folder(b, a)
}

pub(super) fn sdk_folder(id: &SceneId) -> String {
    format!("scenes/{id}")
}

/// 复制和删除都不得占用另一场景的稳定 ID 目录，即使对方尚未创建地形。
pub(super) fn check_isolation<'a>(
    other: &SceneCatalogEntry,
    roots: impl IntoIterator<Item = &'a str>,
) -> Result<(), String> {
    let sdk = sdk_folder(&other.id);
    for root in roots {
        for reserved in [other.folder.trim_end_matches('/'), sdk.as_str()] {
            if overlaps(root, reserved) {
                return Err(format!(
                    "目录 {reserved} 与场景 {} 的独立归属冲突",
                    other.id
                ));
            }
        }
    }
    Ok(())
}

/// 仅枚举当前实际存在的独立根。旧场景把两类数据放在同一个目录时只处理一次。
pub(super) fn separate_sdk_folder(
    assets: &Path,
    entry: &SceneCatalogEntry,
) -> Result<Option<String>, String> {
    let sdk = sdk_folder(&entry.id);
    let folder = entry.folder.trim_end_matches('/');
    if same_path(folder, &sdk) {
        return Ok(None);
    }
    let path = safe_asset_path(assets, &sdk)?;
    match fs::symlink_metadata(&path) {
        Ok(_) => {
            if overlaps(folder, &sdk) || !ordinary(&path)?.is_dir() {
                return Err(format!(
                    "场景地形目录不是独立的真实文件夹：{}",
                    path.display()
                ));
            }
            Ok(Some(sdk))
        }
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(error) => Err(format!("检查场景地形目录 {} 失败：{error}", path.display())),
    }
}

/// 根已经规范化。主清单、地形清单及中间目录不得经由任何重定向提供身份证据。
fn identity_file(assets: &Path, relative: &str) -> Result<std::path::PathBuf, String> {
    let path = safe_asset_path(assets, relative)?;
    if !ordinary(&path)?.is_file() || path.canonicalize().map_err(|e| e.to_string())? != path {
        return Err(format!("场景归属文件不是未重定向的普通文件：{relative}"));
    }
    Ok(path)
}

/// 名称目录依靠主清单确认归属。另一个同名目录只有在主清单与 SDK 的源文件双向证明后才能删除。
pub(super) fn verified_sdk_folder(
    assets: &Path,
    entry: &SceneCatalogEntry,
) -> Result<Option<String>, String> {
    if entry.folder.trim_end_matches('/') == sdk_folder(&entry.id) {
        return Ok(None);
    }
    identity_file(assets, &entry.manifest_path())?;
    let manifest = read_scene_manifest_for_reference_check(assets, entry)?;
    let Some(sdk) = separate_sdk_folder(assets, entry)? else {
        return Ok(None);
    };
    let mut verified = false;
    for object in manifest.terrain_objects_for_edit().iter() {
        match object.terrain.kind {
            SceneTerrainKind::SparseClipmap => {
                let path = object
                    .terrain
                    .height_path
                    .as_deref()
                    .ok_or("Clipmap 缺少高度清单路径")?;
                let terrain = sparse_height_manifest_terrain_id(&entry.id, path)?;
                if terrain.as_ref() != Some(&object.id)
                    && !(terrain.is_none() && object.id == TerrainId::legacy())
                {
                    return Err(format!("高度路径不属于当前地形：{path}"));
                }
                identity_file(assets, path)?;
                // 只读校验版本化清单中的场景和地形身份，不展开任何高度页。
                SparseHeightDocument::load_source(assets, &entry.id, terrain.as_ref(), path)?;
                verified = true;
            }
            SceneTerrainKind::Voxel => {
                let path = &object
                    .voxel
                    .as_ref()
                    .ok_or("体素地形缺少作者源")?
                    .source_path;
                if !path.starts_with(&format!("{}/", object.private_folder(&entry.id)))
                    || !path.ends_with(".scene_voxel_source.json")
                {
                    return Err(format!("体素路径不属于当前地形：{path}"));
                }
                let source: feathrise_scene_content::SceneVoxelTerrainSource =
                    read_json_file(&identity_file(assets, path)?)?;
                source.validate()?;
                if source.scene_id != entry.id || source.terrain_id != object.id {
                    return Err(format!("体素文件不属于当前场景和地形：{path}"));
                }
                verified = true;
            }
            _ => {}
        }
    }
    if !verified {
        return Err(format!("无法确认地形目录 {sdk} 归属，已拒绝删除"));
    }
    Ok(Some(sdk))
}
