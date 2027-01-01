//! 将已保存的场景复制成独立作者数据，最后发布目录登记。

#[cfg(test)]
mod character_tests;
mod content;
mod filesystem;
mod glb;
use super::create::{ensure_unique_scene_name, next_scene_id};
use content::{CopyPaths, SCENE_CHARACTERS_FILE, same_path};
use feathrise_editor_assets::files::{decode_scene_catalog, safe_asset_path};
use feathrise_editor_scene_files::transaction::{prepare_scene_assignment_mutation, publish_catalog_edit};
use feathrise_editor_scene_model::{
    browser::{constants::SCENE_FOLDER_ASSET_PATH, folders::decode_folder_document},
    io::{
        CopiedScene,
        creation_input::{normalize_display_name, scene_directory_name},
    },
};
use feathrise_scene_content::{
    SCENE_CATALOG_ASSET_PATH, SceneCatalogEntry, SceneId,
    authoring_io::{ContentAuthorLock, RawValue, edit_json_bytes, parse_json_bytes},
};
use filesystem::{OwnedFolders, collect_entries, ordinary};
use std::{
    fs, io,
    path::Path,
    sync::atomic::{AtomicBool, Ordering},
    time::{SystemTime, UNIX_EPOCH},
};

/// 由作者后台任务调用。整个复制与场景写入共用同一作者锁，场景目录最后提交。
pub fn copy_scene(
    asset_root: &Path,
    source_id: &SceneId,
    display_name: &str,
    cancelled: &AtomicBool,
    mut progress: impl FnMut(&'static str),
) -> Result<CopiedScene, String> {
    let display_name = normalize_display_name(display_name)?;
    let directory_name = scene_directory_name(&display_name)?;
    SceneId::parse(source_id.as_str())?;
    check_cancelled(cancelled)?;

    let asset_root = asset_root
        .canonicalize()
        .map_err(|error| format!("无法定位项目资产目录 {}：{error}", asset_root.display()))?;
    let scenes_root = asset_root.join("scenes");
    filesystem::checked_directory(&scenes_root)?;
    let _author_lock = ContentAuthorLock::acquire(&asset_root)?;
    progress("正在读取源场景…");

    let catalog_path = asset_root.join(SCENE_CATALOG_ASSET_PATH);
    let original_catalog = read_file(&catalog_path)?;
    let catalog = decode_scene_catalog(&catalog_path, &original_catalog)?;
    let source_index = catalog
        .scenes
        .iter()
        .position(|entry| &entry.id == source_id)
        .ok_or_else(|| format!("场景目录中没有来源场景 {source_id}"))?;
    let source = &catalog.scenes[source_index];
    ensure_unique_scene_name(&catalog.scenes, &display_name, &directory_name)?;
    let unix_millis = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_err(|error| format!("系统时间早于 Unix 纪元：{error}"))?
        .as_millis();
    let scene_id = next_scene_id(&scenes_root, &catalog.scenes, unix_millis)?;
    let paths = CopyPaths::new(&asset_root, source, &scene_id, &directory_name)?;
    for other in catalog.scenes.iter().filter(|entry| &entry.id != source_id) {
        paths.check_scene_isolation(other)?;
    }

    let original_folder = match fs::symlink_metadata(asset_root.join(SCENE_FOLDER_ASSET_PATH)) {
        Ok(_) => Some(read_file(&asset_root.join(SCENE_FOLDER_ASSET_PATH))?),
        Err(error) if error.kind() == io::ErrorKind::NotFound => None,
        Err(error) => return Err(format!("检查场景分类失败：{error}")),
    };
    let folder_id = original_folder
        .as_deref()
        .map(decode_folder_document)
        .transpose()?
        .and_then(|document| document.scene_folders.get(source_id.as_str()).cloned());
    let folder_mutation = prepare_scene_assignment_mutation(
        &asset_root,
        original_folder,
        &scene_id,
        folder_id.as_deref(),
    )?;

    let roles = source.characters_path.clone().unwrap_or_else(|| {
        format!(
            "{}/{SCENE_CHARACTERS_FILE}",
            source.folder.trim_end_matches('/')
        )
    });
    // 旧角色模块也读取私有目录内未登记的标准文件；登记仍沿用源场景的语义。
    let roles = match fs::symlink_metadata(safe_asset_path(&asset_root, &roles)?) {
        Ok(_) => Some(roles),
        Err(error)
            if error.kind() == io::ErrorKind::NotFound && source.characters_path.is_none() =>
        {
            None
        }
        Err(error) => return Err(format!("读取源场景角色文件 {roles} 失败：{error}")),
    };
    if let Some(roles) = &roles {
        content::require_private_file(&paths, roles)?;
    }
    let mut target = source.clone();
    target.id = scene_id.clone();
    target.display_name.clone_from(&display_name);
    target.folder = paths.target_folder().to_owned();
    for field in [
        &mut target.surface_path,
        &mut target.vegetation_path,
        &mut target.water_path,
        &mut target.boundary_path,
        &mut target.characters_path,
    ] {
        if let Some(relative) = field {
            content::require_private_file(&paths, relative)?;
            *relative = paths
                .rebase(relative)
                .ok_or_else(|| format!("场景作者文件不在源场景目录：{relative}"))?;
        }
    }
    // 在写目标以前冻结源文件清单，避免把同名、外部重解析链接或其他场景文件带入副本。
    let entries = collect_entries(&paths, cancelled)?;
    // 打开工程需要这三份正式文件。复核冻结清单，以免枚举前消失的文件在副本登记时被遗漏。
    for required in [
        source.manifest_path(),
        source.placements_path(),
        source.portals_path(),
    ] {
        if !entries
            .iter()
            .any(|entry| !entry.directory && same_path(&entry.source, &required))
        {
            return Err(format!("源场景复制清单缺少必需文件：{required}"));
        }
        content::require_private_file(&paths, &required)?;
    }
    let mut owned = OwnedFolders::new(&scenes_root);
    let result = (|| {
        progress("正在复制场景文件…");
        check_cancelled(cancelled)?;
        for root in paths.roots() {
            owned.create(&asset_root.join(&root.target))?;
        }
        let documents = content::Documents::new(&paths, source, &target, roles.as_deref());
        for file in entries.iter().filter(|entry| entry.directory) {
            file.create_directory(&asset_root)?;
        }
        for file in entries.iter().filter(|entry| !entry.directory) {
            check_cancelled(cancelled)?;
            documents.copy_file(file, cancelled)?;
        }

        progress("正在校验场景副本…");
        for entry in &entries {
            check_cancelled(cancelled)?;
            entry.recheck(&asset_root)?;
        }
        progress("正在登记场景副本…");
        check_cancelled(cancelled)?;
        let next = copied_catalog(&catalog_path, &original_catalog, source_index, &target, &paths)?;
        check_cancelled(cancelled)?;
        publish_catalog_edit(&catalog_path, &original_catalog, &next, folder_mutation.as_ref())?;
        Ok(CopiedScene {
            scene_id,
            display_name,
            folder: target.folder,
            folder_snapshot: folder_mutation.as_ref().map(|mutation| mutation.snapshot()),
        })
    })();
    match result {
        Ok(receipt) => Ok(receipt),
        Err(error) => match owned.cleanup() {
            Ok(()) => Err(error),
            Err(cleanup) => Err(format!("{error}，清理未登记副本失败：{cleanup}")),
        },
    }
}

/// 新 ID 在旧目录中没有可匹配的项。以源条目原文为副本基线，避免未知大整数经 Value 舍入。
fn copied_catalog(
    path: &Path,
    original: &[u8],
    source_index: usize,
    target: &SceneCatalogEntry,
    paths: &CopyPaths,
) -> Result<Vec<u8>, String> {
    #[derive(serde::Deserialize)]
    struct Entries<'a> {
        #[serde(borrow)]
        scenes: Vec<&'a RawValue>,
    }
    let entries: Entries = parse_json_bytes(original).map_err(|e| format!("解析{}失败：{e}", path.display()))?;
    let raw = entries.scenes.get(source_index).ok_or("目录缺少来源场景")?.get();
    let copied = edit_json_bytes(path, raw.as_bytes(), target)?;
    feathrise_editor_assets::json_fields::visit_strings(
        std::str::from_utf8(&copied).map_err(|e| e.to_string())?, None, &|| false,
        |_, field, value, _| paths.reject_private_reference(field, value),
    )?;
    // RawValue 直接借用通过 SDK 校验的原字节。插入最后一项之后，保留目录其余内容与 BOM。
    let last = entries.scenes.last().ok_or("目录缺少来源场景")?.get();
    let end = last.as_ptr() as usize - original.as_ptr() as usize + last.len();
    let next = [&original[..end], b",", copied.trim_ascii(), &original[end..]].concat();
    decode_scene_catalog(path, &next)?;
    Ok(next)
}

fn check_cancelled(cancelled: &AtomicBool) -> Result<(), String> {
    if cancelled.load(Ordering::Acquire) {
        Err("已取消复制场景".into())
    } else {
        Ok(())
    }
}

fn read_file(path: &Path) -> Result<Vec<u8>, String> {
    if !ordinary(path)?.is_file() {
        return Err(format!("场景作者文件不是普通文件：{}", path.display()));
    }
    fs::read(path).map_err(|error| format!("读取 {} 失败：{error}", path.display()))
}
