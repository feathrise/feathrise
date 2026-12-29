//! 编辑器场景的保护校验、回收或永久删除事务与后台结果采用。

use crate::private_roots::{check_isolation, verified_sdk_folder};
use feathrise_editor_assets::glb_metadata::ordinary;
use std::collections::BTreeSet;
use std::path::{Path, PathBuf}; // 目录身份校验与同文件系统回收路径构造。
use std::time::{SystemTime, UNIX_EPOCH}; // 回收目录使用稳定可读的时间后缀避免碰撞。

use feathrise_editor_assets::files::{
    atomic_write, atomic_write_json, decode_scene_catalog, safe_asset_path,
}; // 目录更新沿用现有原子文件工具并限制在assets根内。
use feathrise_editor_scene_files::transaction::prepare_scene_assignment_removal;
use feathrise_editor_scene_model::io::{
    DeletedScene, SceneDeletionMode, SceneDeletionRequest, scene_deletion_request,
};
use feathrise_scene_content::{
    SCENE_CATALOG_ASSET_PATH, SCENE_SCHEMA_VERSION, SceneCatalogAsset, SceneId, ScenePortalsAsset,
}; // 删除严格复用正式目录、传送图和版本契约。
const MAX_TRASH_NAME_ATTEMPTS: u32 = 10_000; // 同一毫秒回收目录碰撞具有固定最坏尝试次数。

/// 为本次删除选择一个尚不存在的回收目录；从不覆盖以前删除的场景。
fn next_trash_destination(
    trash_root: &Path, // 已验证位于`assets/scenes/.trash`的回收根。
    scene_id: &str,    // 文件夹名使用稳定ASCII SceneId。
    unix_millis: u128, // 时间后缀让人工恢复时可辨删除先后。
) -> Result<PathBuf, String> {
    let base = format!("{scene_id}-{unix_millis}"); // 首选名称不附加多余序号。
    for suffix in 0..MAX_TRASH_NAME_ATTEMPTS {
        let name = if suffix == 0 {
            base.clone() // 同毫秒首次删除使用最短名称。
        } else {
            format!("{base}-{suffix}") // 极少碰撞时使用有界递增后缀。
        };
        let destination = trash_root.join(name); // 目标始终是回收根的直接子目录。
        if std::fs::symlink_metadata(&destination)
            .is_err_and(|error| error.kind() == std::io::ErrorKind::NotFound)
        {
            return Ok(destination); // 不覆盖任何既有备份。
        }
    }
    Err(format!(
        "场景{scene_id}的回收目录名称尝试已超过{MAX_TRASH_NAME_ATTEMPTS}次"
    )) // 异常目录风暴下安全拒绝。
}

/// 在单一后台事务中逐项检查其他场景的正式传送图，防止发布悬空跨场景目标。
fn ensure_no_incoming_portals(
    asset_root: &Path,             // 所有相对作者路径都从同一assets根解析。
    catalog: &SceneCatalogAsset,   // 使用准备改写的同一目录快照。
    target: &SceneDeletionRequest, // 查找指向当前删除目标的外部引用。
) -> Result<BTreeSet<SceneId>, String> {
    let mut absent = BTreeSet::new();
    for entry in catalog
        .scenes
        .iter()
        .filter(|entry| entry.id != target.scene_id)
    {
        let portals_path = safe_asset_path(asset_root, &entry.portals_path())?; // 路径先通过assets边界校验。
        let bytes = match std::fs::read(&portals_path) {
            Ok(bytes) => bytes, // 正常场景仍必须解析并核查全部入向引用。
            Err(error)
                if error.kind() == std::io::ErrorKind::NotFound
                    && scene_deletion_request(entry).is_ok() =>
            {
                let folder = safe_asset_path(asset_root, &entry.folder)?; // 例外仅适用于精确的编辑器私有目录。
                match std::fs::symlink_metadata(&folder) {
                    Err(folder_error) if folder_error.kind() == std::io::ErrorKind::NotFound => {
                        absent.insert(entry.id.clone());
                        continue; // 整个私有目录已手动删除，不可能再含有效传送图；保留其catalog入口供单独清理。
                    }
                    Err(folder_error) => {
                        return Err(format!("读取场景{}目录失败：{folder_error}", entry.id)); // 权限等异常不能伪装成手动删除。
                    }
                    Ok(_) => {
                        return Err(format!("读取场景{}传送图失败：{error}", entry.id)); // 文件缺失但目录仍在时无法证明无引用。
                    }
                }
            }
            Err(error) => return Err(format!("读取场景{}传送图失败：{error}", entry.id)), // 受保护场景、损坏路径及其他IO错误继续阻止删除。
        };
        let portals: ScenePortalsAsset = serde_json::from_slice(&bytes)
            .map_err(|error| format!("解析场景{}传送图失败：{error}", entry.id))?; // 损坏传送图不能被静默忽略。
        if portals.schema_version != SCENE_SCHEMA_VERSION || portals.scene_id != entry.id {
            return Err(format!("场景{}传送图版本或所属身份不一致", entry.id)); // 只检查正式且身份一致的传送数据。
        }
        if let Some(portal) = portals
            .portals
            .iter()
            .find(|portal| portal.target.scene_id == target.scene_id)
        {
            return Err(format!(
                "场景{}的传送点“{}”仍指向{}；请先修改该传送目标",
                entry.display_name, portal.label, target.scene_id
            )); // 明确指出首个阻塞引用，禁止留下坏链接。
        }
    }
    Ok(absent) // 所有仍存在的正式传送图均不存在入向引用。
}

/// 共用目录事务先隔离完整文件夹；永久删除只在元数据发布和移动都成功后执行。
pub fn delete_scene_at(
    asset_root: &Path,              // 生产使用工作区assets，测试注入唯一临时根。
    request: &SceneDeletionRequest, // 请求在确认时冻结并在后台重新验证。
    mode: SceneDeletionMode,
) -> Result<DeletedScene, String> {
    delete_scene_with_cleanup(asset_root, request, mode, |path| {
        std::fs::remove_dir_all(path)
    })
}

/// 注入清理操作以验证部分删除失败；它只能接收本事务刚隔离且复核过的目录。
pub fn delete_scene_with_cleanup(
    asset_root: &Path,
    request: &SceneDeletionRequest,
    mode: SceneDeletionMode,
    cleanup: impl FnOnce(&Path) -> std::io::Result<()>,
) -> Result<DeletedScene, String> {
    delete_scene_transaction(asset_root, request, mode, cleanup, |from, to| {
        std::fs::rename(from, to)
    })
}

fn delete_scene_transaction(
    asset_root: &Path,
    request: &SceneDeletionRequest,
    mode: SceneDeletionMode,
    cleanup: impl FnOnce(&Path) -> std::io::Result<()>,
    rename: impl FnMut(&Path, &Path) -> std::io::Result<()>,
) -> Result<DeletedScene, String> {
    let canonical = asset_root
        .canonicalize()
        .map_err(|error| format!("资产根不可用：{error}"))?;
    let asset_root = canonical.as_path();
    if !ordinary(&asset_root.join("scenes"))?.is_dir() {
        return Err("场景根不是普通目录".into());
    }
    let _author_lock = feathrise_scene_content::ContentAuthorLock::acquire(asset_root)?; // 场景回收与AI角色保存、首次目录登记共享同一锁。
    let catalog_path = asset_root.join(SCENE_CATALOG_ASSET_PATH); // 全局场景发现入口。
    let original_catalog_bytes = std::fs::read(&catalog_path)
        .map_err(|error| format!("读取场景目录{}失败：{error}", catalog_path.display()))?; // 保留原字节用于失败精确回滚。
    let catalog = decode_scene_catalog(&catalog_path, &original_catalog_bytes)?; // JSON与版本失败绝不继续。
    let entry = catalog
        .scenes
        .iter()
        .find(|entry| entry.id == request.scene_id)
        .ok_or_else(|| format!("场景{}已不在正式目录中", request.scene_id))?; // 外部热更删除目标时拒收旧确认。
    let current_request = scene_deletion_request(entry)?; // 使用最新目录重新检查编辑器生成身份及路径。
    if &current_request != request {
        return Err(format!(
            "场景{}名称或目录在确认后发生变化，请重新操作",
            request.scene_id
        )); // 迟到确认不能移动新目录。
    }
    for other in catalog.scenes.iter().filter(|other| other.id != entry.id) {
        check_isolation(other, [request.folder.as_str()])?;
    }
    let absent = ensure_no_incoming_portals(asset_root, &catalog, request)?;
    // 子场景引用只检查仍存在的清单，确认已手动移除的目录在正式目录中留待单独清理。
    let filtered = (!absent.is_empty()).then(|| {
        let mut filtered = catalog.clone();
        filtered.scenes.retain(|scene| !absent.contains(&scene.id));
        filtered
    });
    let existing = filtered.as_ref().unwrap_or(&catalog);
    let referrers =
        feathrise_scene_content::saved_scene_referrers(asset_root, existing, &request.scene_id)?;
    if !referrers.is_empty() {
        return Err(format!(
            "场景{}仍被以下场景作为子场景引用：{}；请先移除引用",
            request.scene_id,
            referrers
                .iter()
                .map(ToString::to_string)
                .collect::<Vec<_>>()
                .join("、")
        ));
    } // 来源不能通过可恢复回收绕过引用保护，检查与目录删除共用作者锁。

    let scenes_root = asset_root.join("scenes"); // 删除目标与回收根必须同属该目录。
    let resolved_scenes_root = scenes_root
        .canonicalize()
        .map_err(|error| format!("无法解析场景根{}：{error}", scenes_root.display()))?; // 后续比较使用真实绝对路径。
    let source = safe_asset_path(asset_root, &request.folder)?;
    let mut roots = Vec::new();
    let mut source_folders = vec![request.folder.clone()];
    match std::fs::symlink_metadata(&source) {
        Ok(_) => {
            // 目录项已不存在时绝不因发现同 ID 文件夹而扩大清理范围。
            check_directory(&source)?;
            if let Some(sdk) = verified_sdk_folder(asset_root, entry)? {
                for other in catalog.scenes.iter().filter(|other| other.id != entry.id) {
                    check_isolation(other, [sdk.as_str()])?;
                }
                let path = safe_asset_path(asset_root, &sdk)?;
                check_directory(&path)?;
                roots.push(path);
                source_folders.push(sdk);
            }
            roots.push(source);
            // 真实路径也必须独占，防止其他目录项通过 junction 指向将被隔离的任一目录。
            for other in existing.scenes.iter().filter(|other| other.id != entry.id) {
                let folder = safe_asset_path(asset_root, other.folder.trim_end_matches('/'))?;
                let resolved = folder.canonicalize().map_err(|error| {
                    format!("解析其他场景目录{}失败：{error}", folder.display())
                })?;
                if roots
                    .iter()
                    .any(|root| resolved.starts_with(root) || root.starts_with(&resolved))
                {
                    return Err(format!(
                        "场景目录{}与其他场景共用，已拒绝删除",
                        request.folder
                    ));
                }
            }
        }
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
        Err(error) => return Err(format!("读取场景目录{}失败：{error}", source.display())),
    }

    let destination = if !roots.is_empty() {
        let trash_root = scenes_root.join(".trash"); // 只有真实文件夹需要创建可恢复备份目录。
        std::fs::create_dir_all(&trash_root)
            .map_err(|error| format!("创建场景回收区{}失败：{error}", trash_root.display()))?;
        let trash_metadata = std::fs::symlink_metadata(&trash_root)
            .map_err(|error| format!("读取场景回收区{}失败：{error}", trash_root.display()))?;
        if !trash_metadata.is_dir() || trash_metadata.file_type().is_symlink() {
            return Err(format!("场景回收区{}不是安全文件夹", trash_root.display())); // 拒绝把场景移动到外部链接。
        }
        let resolved_trash_root = trash_root
            .canonicalize()
            .map_err(|error| format!("无法解析场景回收区{}：{error}", trash_root.display()))?;
        if resolved_trash_root != resolved_scenes_root.join(".trash") {
            return Err(format!("场景回收区{}越过scenes根", trash_root.display())); // 回收区必须是scenes的直接子目录。
        }
        let unix_millis = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_err(|error| format!("系统时间早于Unix纪元：{error}"))?
            .as_millis(); // 只用于唯一且可读的备份目录名。
        Some(next_trash_destination(
            &trash_root,
            request.scene_id.as_str(),
            unix_millis,
        )?) // 真实目录仍不覆盖任何既有回收备份。
    } else {
        None // 缺失目录不创建空的回收项。
    };
    let trash_folder = if let Some(destination) = destination.as_ref() {
        let trash_name = destination
            .file_name()
            .and_then(|value| value.to_str())
            .ok_or_else(|| format!("回收目录名称不是有效Unicode：{}", destination.display()))?;
        Some(format!("scenes/.trash/{trash_name}")) // 发布目录前确定成功消息中的真实备份路径。
    } else {
        None // 手动删除的文件夹没有可以承诺恢复的备份。
    };

    let latest_catalog_bytes = std::fs::read(&catalog_path)
        .map_err(|error| format!("再次读取场景目录{}失败：{error}", catalog_path.display()))?; // 写入前检查外部并发修改。
    if latest_catalog_bytes != original_catalog_bytes {
        return Err("场景目录在删除检查期间发生变化，请重试".to_owned()); // 禁止覆盖同时发生的新建或外部编辑。
    }
    let folder_mutation = prepare_scene_assignment_removal(asset_root, &request.scene_id)?; // 损坏归类文件阻止留下失效键或覆盖原件。
    let mut next_catalog = catalog.clone(); // 完整副本只在后台单次删除事务中分配。
    next_catalog
        .scenes
        .retain(|entry| entry.id != request.scene_id); // 原子目录版本只移除唯一目标入口。
    if let Some(mutation) = folder_mutation.as_ref() {
        mutation.publish_checked()?; // 先移除编辑器归属，随后运行时catalog才隐藏场景入口。
    }
    if let Err(catalog_error) = atomic_write_json(&catalog_path, &next_catalog) {
        let rollback = folder_mutation.as_ref().map(|mutation| mutation.rollback()); // catalog失败同步恢复归类文件。
        return match rollback {
            Some(Err(rollback_error)) => Err(format!(
                "更新场景目录失败：{catalog_error}；恢复场景归类也失败：{rollback_error}"
            )),
            _ => Err(format!("更新场景目录失败：{catalog_error}")),
        };
    } // 先隐藏目录入口；崩溃时最多留下可恢复的原地孤儿目录。
    if let Some(destination) = destination.as_ref() {
        if let Err(move_error) = isolate(&roots, destination, rename) {
            let catalog_rollback = atomic_write(&catalog_path, &original_catalog_bytes); // 移动失败时尽力精确恢复原目录字节。
            let folder_rollback = folder_mutation.as_ref().map(|mutation| mutation.rollback()); // 同时恢复删除前归属。
            let mut message = format!("移动场景{}到回收区失败：{move_error}", request.scene_id); // 始终保留原始移动错误。
            if let Err(rollback_error) = catalog_rollback {
                message.push_str(&format!("；恢复场景目录也失败：{rollback_error}")); // 不笼统声称目录仍可见。
            }
            if let Some(Err(rollback_error)) = folder_rollback {
                message.push_str(&format!("；恢复场景归类也失败：{rollback_error}")); // 独立说明编辑器结构恢复结果。
            }
            return Err(message);
        }
    }

    // 永久清理可能已经移除部分文件。此时绝不能回滚catalog，把半个场景重新登记；
    // 以已提交结果刷新目录，同时用警告明确给出残余位置。回收模式完全不调用清理。
    let mut cleanup_warning = None;
    let mut permanently_deleted = false;
    if mode == SceneDeletionMode::Permanent
        && let Some(destination) = destination.as_ref()
    {
        cleanup_warning =
            finish_permanent_deletion(destination, &resolved_scenes_root, cleanup).err();
        permanently_deleted = cleanup_warning.is_none();
    }

    Ok(DeletedScene {
        scene_id: request.scene_id.clone(),         // 返回已采用稳定身份。
        display_name: request.display_name.clone(), // 返回作者可读名称。
        trash_folder: if mode == SceneDeletionMode::Recycle {
            trash_folder
        } else {
            None
        },
        permanently_deleted,
        cleanup_warning,
        source_folders,
        folder_snapshot: folder_mutation.as_ref().map(|mutation| mutation.snapshot()), // 主世界直接采用联合事务成功值。
    })
}

fn check_directory(path: &Path) -> Result<(), String> {
    if !ordinary(path)?.is_dir() || path.canonicalize().map_err(|e| e.to_string())? != path {
        return Err(format!(
            "场景目录{}不是未重定向的真实文件夹",
            path.display()
        ));
    }
    Ok(())
}

/// 单根保留原恢复布局。双根共用一个独占回收项，先移地形、再移资料，任一步失败先恢复已移走的根。
fn isolate(
    roots: &[PathBuf],
    destination: &Path,
    mut rename: impl FnMut(&Path, &Path) -> std::io::Result<()>,
) -> Result<(), String> {
    let mut move_root = |from: &Path, to: &Path| {
        check_directory(from)?;
        if !std::fs::symlink_metadata(to)
            .is_err_and(|error| error.kind() == std::io::ErrorKind::NotFound)
        {
            return Err(format!("目标目录已被占用或不可访问：{}", to.display()));
        }
        rename(from, to)
            .map_err(|error| format!("移动{}至{}失败：{error}", from.display(), to.display()))
    };
    if let [source] = roots {
        return move_root(source, destination);
    }
    std::fs::create_dir(destination).map_err(|error| format!("创建回收项失败：{error}"))?;
    for (index, source) in roots.iter().enumerate() {
        let target = destination.join(source.file_name().expect("已核对场景直接子目录"));
        if let Err(mut message) =
            check_directory(destination).and_then(|_| move_root(source, &target))
        {
            for previous in roots[..index].iter().rev() {
                let saved = destination.join(previous.file_name().unwrap());
                if let Err(error) = move_root(&saved, previous) {
                    message.push_str(&format!("；恢复原目录也失败：{error}"));
                }
            }
            // 失败时仅尝试移除本次新建的空目录，绝不递归清理残余原件。
            if let Err(error) = std::fs::remove_dir(destination) {
                message.push_str(&format!(
                    "；回收项{}仍有残余：{error}",
                    destination.display()
                ));
            }
            return Err(message);
        }
    }
    Ok(())
}

/// 递归删除前复核真实绝对路径仍位于本次隔离根，拒绝外部链接或临时路径替换。
fn finish_permanent_deletion(
    destination: &Path,
    resolved_scenes_root: &Path,
    cleanup: impl FnOnce(&Path) -> std::io::Result<()>,
) -> Result<(), String> {
    let result = (|| {
        let resolved = destination.canonicalize()?;
        let metadata = std::fs::symlink_metadata(destination)?;
        let expected = resolved_scenes_root.join(".trash").join(
            destination
                .file_name()
                .ok_or_else(|| std::io::Error::other("缺少隔离目录名称"))?,
        );
        if resolved != expected || !metadata.is_dir() || metadata.file_type().is_symlink() {
            return Err(std::io::Error::other("隔离目录身份变化，拒绝递归删除"));
        }
        cleanup(&resolved)
    })();
    result.map_err(|error: std::io::Error| format!(
        "已移除场景目录入口，但永久清理未完成：{error}；残余文件位置：{}（可能已部分删除，不保证可恢复）",
        destination.display()
    ))
}

#[cfg(test)]
#[test]
fn second_directory_failure_restores_the_pair_catalog_and_folder_bytes() {
    use feathrise_editor_scene_model::{
        browser::{
            constants::SCENE_FOLDER_ASSET_PATH,
            types::{SceneFolderDocument, SceneFolderRecord},
        },
        io::{
            NewSceneTerrainMode,
            creation_input::{
                DEFAULT_BASE_HEIGHT, DEFAULT_HEIGHT_SCALE, validated_creation_request,
            },
        },
    };
    use feathrise_scene_content::{
        SparseHeightSpec, default_collision_lods_for_resolution, default_display_lods_for_spec,
        sparse_height_manifest_asset_path,
    };
    use std::fs;

    struct Fixture(PathBuf);
    impl Drop for Fixture {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }
    let time = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    let root = std::env::temp_dir().join(format!(
        "feathrise-clipmap-delete-{}-{time}",
        std::process::id()
    ));
    fs::create_dir(&root).unwrap();
    let _fixture = Fixture(root.clone());
    fs::create_dir(root.join("scenes")).unwrap();
    let catalog = root.join(SCENE_CATALOG_ASSET_PATH);
    atomic_write_json(
        &catalog,
        &SceneCatalogAsset {
            schema_version: SCENE_SCHEMA_VERSION,
            scenes: vec![],
        },
    )
    .unwrap();
    // 通过正式创建入口得到命名目录与 SDK 高度目录。归类和目录都必须回滚至原字节。
    let mut creation = validated_creation_request(
        "双目录事务",
        "1024",
        "1024",
        "1",
        NewSceneTerrainMode::SparseClipmap,
    )
    .unwrap();
    let spec = SparseHeightSpec::new(
        [-512.0; 2],
        [512.0; 2],
        1.0,
        DEFAULT_BASE_HEIGHT,
        DEFAULT_HEIGHT_SCALE,
    )
    .unwrap();
    creation.collision_lods = default_collision_lods_for_resolution([1025; 2]);
    creation.display_lods = Some(default_display_lods_for_spec(&spec).unwrap());
    let created = (crate::SCENE_IO.create)(&root, creation).unwrap();
    let before = fs::read(&catalog).unwrap();
    let entry = &decode_scene_catalog(&catalog, &before).unwrap().scenes[0];
    let request = scene_deletion_request(entry).unwrap();
    let folders = root.join(SCENE_FOLDER_ASSET_PATH);
    atomic_write_json(
        &folders,
        &SceneFolderDocument {
            folders: vec![SceneFolderRecord {
                id: "FOLDER-1".into(),
                display_name: "归属".into(),
                parent_id: None,
            }],
            scene_folders: [(created.scene_id.to_string(), "FOLDER-1".into())].into(),
            ..Default::default()
        },
    )
    .unwrap();
    let category = fs::read(&folders).unwrap();
    let manifest = root.join(entry.manifest_path());
    let heights = root.join(sparse_height_manifest_asset_path(&created.scene_id));
    let originals = [manifest, heights].map(|path| {
        let bytes = fs::read(&path).unwrap();
        (path, bytes)
    });
    let mut moves = 0;
    let error = delete_scene_transaction(
        &root,
        &request,
        SceneDeletionMode::Permanent,
        |_| panic!("未完整隔离不得永久清理"),
        |from, to| {
            moves += 1;
            if moves == 2 {
                return Err(std::io::Error::other("模拟第二个目录占用"));
            }
            fs::rename(from, to)
        },
    )
    .unwrap_err();
    assert!(error.contains("模拟第二个目录占用"), "{error}");
    assert_eq!(moves, 3, "两次尝试，一次反向恢复");
    for (path, bytes) in originals {
        assert_eq!(fs::read(path).unwrap(), bytes);
    }
    assert_eq!(fs::read(catalog).unwrap(), before);
    assert_eq!(fs::read(folders).unwrap(), category);
    assert_eq!(fs::read_dir(root.join("scenes/.trash")).unwrap().count(), 0);
}
