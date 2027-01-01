//! 场景创建、复制、删除和拖动复用归类文件的乐观并发校验与回滚。
use std::{io::ErrorKind, path::{Path, PathBuf}};
use feathrise_editor_assets::files::{
    atomic_create, bytes_hash, check_confirmed_target, destination_hash, replace_confirmed,
};
use feathrise_editor_scene_model::browser::{
    constants::SCENE_FOLDER_ASSET_PATH,
    folders::{assign_scene_to_folder, decode_folder_document, encode_folder_document},
    types::{SceneFolderDocument, SceneFolderFileSnapshot, SceneFolderWriteFailure},
};
use feathrise_scene_content::SceneId;

/// 返回编辑器归类文件的绝对作者路径。
pub fn folder_file_path(asset_root: &Path) -> PathBuf {
    asset_root.join(SCENE_FOLDER_ASSET_PATH) // 常量保持正斜杠，Path负责当前平台组合。
}

/// 读取可选文件；缺失是合法空分类基线，其他错误保留诊断。
fn read_optional(path: &Path) -> Result<Option<Vec<u8>>, String> {
    match std::fs::read(path) {
        Ok(bytes) => Ok(Some(bytes)), // 精确磁盘字节用于乐观并发比较。
        Err(error) if error.kind() == ErrorKind::NotFound => Ok(None), // 首次使用无需预建文件。
        Err(error) => Err(format!("读取场景归类文件{}失败：{error}", path.display())), // 权限和设备错误不能冒充缺失。
    }
}

/// 仅当磁盘仍等于操作开始时的精确字节时原子写入新文档。
#[cfg(test)]
fn write_document_if_unchanged(
    asset_root: &Path,               // 冻结的项目assets根。
    expected_bytes: Option<Vec<u8>>, // 操作前有效源字节或合法缺失。
    document: SceneFolderDocument,     // 已乐观应用的完整目标文档。
) -> Result<SceneFolderFileSnapshot, SceneFolderWriteFailure> {
    let source_bytes = encode_folder_document(&document).map_err(SceneFolderWriteFailure::Io)?;
    write_snapshot_if_unchanged(
        asset_root,
        expected_bytes,
        SceneFolderFileSnapshot {
            document,
            source_bytes,
        },
    )
}

/// 单项与批量共用同一磁盘并发门；批量已在准备任务内完成完整编码校验。
pub fn write_snapshot_if_unchanged(
    asset_root: &Path,
    expected_bytes: Option<Vec<u8>>,
    snapshot: SceneFolderFileSnapshot,
) -> Result<SceneFolderFileSnapshot, SceneFolderWriteFailure> {
    write_folder(
        &folder_file_path(asset_root), expected_bytes.as_deref(), &snapshot.source_bytes, || Ok(()),
    )?;
    Ok(snapshot) // 成功后采用确切已写文档；失败时整批仍保留操作前内存和磁盘。
}

/// 拖动、场景事务和恢复旧版共用发布门。原件存在时每次替换前复核，缺失时独占创建。
fn write_folder(
    path: &Path,
    expected: Option<&[u8]>,
    next: &[u8],
    before_publish: impl Fn() -> Result<(), String>,
) -> Result<(), SceneFolderWriteFailure> {
    let baseline = expected.map(bytes_hash);
    let result = match &baseline {
        Some(digest) => replace_confirmed(path, next, digest, before_publish),
        None => atomic_create(path, next, before_publish),
    };
    // 仅失败时流式复核，按实盘区分外改与普通 IO，不能依赖平台错误文案决定是否重新载入。
    result.map_err(|error| match destination_hash(path) {
        Ok(current) if current != baseline.as_deref().unwrap_or("missing") => {
            SceneFolderWriteFailure::ConcurrentChange("磁盘字节已不同于操作开始时的有效归类文件".into())
        }
        _ => SceneFolderWriteFailure::Io(error),
    })
}

/// 一个可嵌入场景创建或删除事务的归类文件改写。
#[derive(Debug)]
pub struct SceneFolderFileMutation {
    path: PathBuf,                        // 唯一归类文件绝对路径。
    original_bytes: Option<Vec<u8>>,      // 发布前必须仍与这份基线一致。
    next_snapshot: SceneFolderFileSnapshot, // 完整目标文档和已编码字节。
}

/// 新建、复制和删除都先准备整份目录字节，再发布编辑器归类，最后才改变运行时可见的目录。
/// 即使外部写入发生在归类发布之后或系统重试期间，也必须用最初读到的目录版本校验。
pub fn publish_catalog_edit(
    path: &Path,
    original: &[u8],
    next: &[u8],
    folder: Option<&SceneFolderFileMutation>,
) -> Result<(), String> {
    let baseline = bytes_hash(original);
    if let Some(folder) = folder {
        folder.publish_checked()?;
    }
    if let Err(error) = replace_confirmed(path, next, &baseline, || Ok(())) {
        if let Some(folder) = folder && let Err(rollback) = folder.rollback() {
            return Err(format!("发布场景目录失败：{error}；恢复原归类也失败：{rollback}"));
        }
        return Err(format!("发布场景目录失败：{error}"));
    }
    Ok(())
}

impl SceneFolderFileMutation {
    /// 在场景目录发布之前写入归类文件，并拒绝覆盖并发外部修改。
    pub fn publish_checked(&self) -> Result<(), String> {
        write_folder(&self.path, self.original_bytes.as_deref(), &self.next_snapshot.source_bytes, || Ok(()))
            .map_err(|error| match error {
                SceneFolderWriteFailure::ConcurrentChange(_) => "场景归类文件已被外部修改，事务已取消".into(),
                SceneFolderWriteFailure::Io(message) => message,
            })
    }

    /// 仅在磁盘仍是本事务写入值时恢复操作前字节。
    pub fn rollback(&self) -> Result<(), String> {
        let published = &self.next_snapshot.source_bytes;
        if let Some(original) = &self.original_bytes {
            return write_folder(&self.path, Some(published), original, || Ok(()))
                .map_err(|error| match error {
                    SceneFolderWriteFailure::ConcurrentChange(_) => "场景归类文件在回滚前再次变化，已保留当前磁盘文件".into(),
                    SceneFolderWriteFailure::Io(message) => message,
                });
        }
        // 原来不存在，只有本次写出的归类仍匹配时才允许移除。
        check_confirmed_target(&self.path, &bytes_hash(published), || Ok(()))?;
        std::fs::remove_file(&self.path).map_err(|error| {
            format!("移除事务新建的场景归类文件{}失败：{error}", self.path.display())
        })
    }

    /// 返回成功发布后供主世界同步采用的完整归类快照。
    pub fn snapshot(&self) -> SceneFolderFileSnapshot {
        self.next_snapshot.clone() // 小型编辑器结构在事务完成帧复制一次。
    }
}

/// 为新场景准备归属改写；实际写入延迟到场景文件准备完成且catalog发布之前。
pub fn prepare_scene_assignment_mutation(
    asset_root: &Path,               // 创建任务冻结的项目assets根。
    original_bytes: Option<Vec<u8>>, // 点击“创建”时冻结的归类文件基线。
    scene_id: &SceneId,                  // 创建任务最终生成的稳定场景身份。
    folder_id: Option<&str>,         // 点击时冻结的当前虚拟文件夹。
) -> Result<Option<SceneFolderFileMutation>, String> {
    let mut document = match original_bytes.as_deref() {
        Some(bytes) => decode_folder_document(bytes)?, // 只基于点击时已验证字节构造目标。
        None => SceneFolderDocument::default(),          // 缺失文件等价于空分类。
    };
    let old_assignment = document.scene_folders.get(scene_id.as_str()).cloned(); // 防御性支持测试中的已有键。
    assign_scene_to_folder(&mut document, scene_id, folder_id)?; // 目标文件夹必须仍存在于冻结文档。
    let new_assignment = document.scene_folders.get(scene_id.as_str()).cloned(); // 根目录以无键表示。
    if old_assignment == new_assignment {
        return Ok(None); // 根目录新场景无需制造一份空归类文件。
    }
    let source_bytes = encode_folder_document(&document)?; // 发布前冻结唯一目标字节。
    Ok(Some(SceneFolderFileMutation {
        path: folder_file_path(asset_root), // 归类事务只写编辑器专用文件。
        original_bytes,                     // publish_checked最后检查外部并发变化。
        next_snapshot: SceneFolderFileSnapshot {
            document,     // 完整归类树保持不变，只增加本场景键。
            source_bytes, // 原子写入内容。
        },
    }))
}

/// 为场景回收准备归属移除；文件缺失或场景本来在根目录时无需写入。
pub fn prepare_scene_assignment_removal(
    asset_root: &Path, // 删除任务后台读取真实作者根。
    scene_id: &SceneId,    // 已完成全部保护校验的删除目标。
) -> Result<Option<SceneFolderFileMutation>, String> {
    let path = folder_file_path(asset_root); // 只读编辑器专用归类文件。
    let original_bytes = read_optional(&path)?; // 删除事务在后台冻结最新磁盘基线。
    let Some(bytes) = original_bytes.as_deref() else {
        return Ok(None); // 从未建立分类时没有同步工作。
    };
    let mut document = decode_folder_document(bytes)?; // 损坏文件阻止删除，不能留下失效归属或覆盖原件。
    if document.scene_folders.remove(scene_id.as_str()).is_none() {
        return Ok(None); // 根目录场景不在映射中，避免无意义重写。
    }
    let source_bytes = encode_folder_document(&document)?; // 移除后仍需通过全部结构预算。
    Ok(Some(SceneFolderFileMutation {
        path,           // 使用刚读取的精确目标路径。
        original_bytes, // 目录移动前再次比较防止竞态。
        next_snapshot: SceneFolderFileSnapshot {
            document,     // 删除目标的归属键已移除。
            source_bytes, // 成功后成为新编辑器基线。
        },
    }))
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeMap; // 构造最小归属文档。

    use super::*; // 直接验证磁盘并发门与跨事务回滚。
    use feathrise_editor_scene_model::browser::{folders::move_folder, types::SceneFolderRecord};

    /// 在独立临时assets根创建归类事务测试目录。
    fn temporary_asset_root(label: &str) -> PathBuf {
        std::env::temp_dir().join(format!(
            "bevy-learn5-map-folders-{label}-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .expect("测试时钟应晚于Unix纪元")
                .as_nanos(),
        )) // 唯一后缀避免并行测试互相覆盖。
    }

    /// 构造一层合法文件夹文档。
    fn folder_document() -> SceneFolderDocument {
        SceneFolderDocument {
            folders: vec![SceneFolderRecord {
                id: "FOLDER-1".to_owned(),           // 稳定测试身份。
                display_name: "河南区域".to_owned(), // 作者可读名称。
                parent_id: None,                     // 根目录直接子项。
            }],
            scene_folders: BTreeMap::new(), // 初始没有场景归属。
            ..SceneFolderDocument::default()
        }
    }

    #[test]
    fn moved_folder_subtree_round_trips_through_the_original_checked_writer() {
        let root = temporary_asset_root("folder-subtree");
        let path = folder_file_path(&root);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        let mut document = folder_document();
        document.folders.extend([
            SceneFolderRecord {
                id: "FOLDER-2".into(),
                display_name: "子目录".into(),
                parent_id: Some("FOLDER-1".into()),
            },
            SceneFolderRecord {
                id: "FOLDER-3".into(),
                display_name: "目标目录".into(),
                parent_id: None,
            },
        ]);
        document
            .scene_folders
            .insert("MAP-1".into(), "FOLDER-2".into());
        let original = encode_folder_document(&document).unwrap();
        std::fs::write(&path, &original).unwrap();
        assert!(
            move_folder(&mut document, "FOLDER-1", Some("FOLDER-3"))
                .unwrap()
        );
        let saved = write_document_if_unchanged(&root, Some(original), document.clone()).unwrap();
        assert_eq!(
            decode_folder_document(&std::fs::read(&path).unwrap()).unwrap(),
            document
        );
        assert_eq!(
            saved.document.scene_folders.get("MAP-1").map(String::as_str),
            Some("FOLDER-2")
        );
        assert_eq!(
            saved.document.folders[1].parent_id.as_deref(),
            Some("FOLDER-1")
        );
        assert!(root.starts_with(std::env::temp_dir())); // 只清理本用例生成的独立临时资产根。
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn checked_write_rejects_external_change_without_overwriting_it() {
        let root = temporary_asset_root("concurrent"); // 本用例独立作者根。
        let path = folder_file_path(&root); // 精确归类文件目标。
        std::fs::create_dir_all(path.parent().expect("测试路径有父目录")).expect("应创建测试目录");
        let original = encode_folder_document(&folder_document()).expect("测试文档合法");
        std::fs::write(&path, &original).expect("应写入原始文件");
        let external = b"external-change".to_vec(); // 模拟另一编辑器修改文件。
        std::fs::write(&path, &external).expect("应写入外部变化");
        let result = write_document_if_unchanged(&root, Some(original), folder_document());
        assert!(matches!(
            result,
            Err(SceneFolderWriteFailure::ConcurrentChange(_))
        )); // 精确字节不符必须拒绝。
        assert_eq!(std::fs::read(&path).expect("外部文件应保留"), external); // 绝不覆盖损坏或并发内容。
        std::fs::remove_dir_all(&root).expect("应清理测试目录"); // 仅删除本测试唯一目录。
    }

    #[test]
    fn staged_folder_write_distinguishes_late_creation_edit_deletion_and_io() {
        let root = temporary_asset_root("late-conflict");
        let path = folder_file_path(&root);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        // 在暂存完成后才由另一作者首建、等长改写或删除，不能把迟来的冲突报告成普通 IO。
        let first = write_folder(&path, None, b"our", || {
            std::fs::write(&path, b"old").unwrap();
            Ok(())
        });
        assert!(matches!(first, Err(SceneFolderWriteFailure::ConcurrentChange(_))));
        assert_eq!(std::fs::read(&path).unwrap(), b"old");
        let changed = write_folder(&path, Some(b"old"), b"our", || {
            std::fs::write(&path, b"ext").unwrap();
            Ok(())
        });
        assert!(matches!(changed, Err(SceneFolderWriteFailure::ConcurrentChange(_))));
        assert_eq!(std::fs::read(&path).unwrap(), b"ext");
        let aborted = write_folder(&path, Some(b"ext"), b"our", || Err("拒绝发布".into()));
        assert!(matches!(aborted, Err(SceneFolderWriteFailure::Io(_))));
        assert_eq!(std::fs::read(&path).unwrap(), b"ext");
        let deleted = write_folder(&path, Some(b"ext"), b"our", || {
            std::fs::remove_file(&path).unwrap();
            Ok(())
        });
        assert!(matches!(deleted, Err(SceneFolderWriteFailure::ConcurrentChange(_))));
        assert_eq!(std::fs::read_dir(path.parent().unwrap()).unwrap().count(), 0);
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn rollback_removes_only_the_unchanged_folder_created_by_this_publish() {
        let root = temporary_asset_root("new-rollback");
        let path = folder_file_path(&root);
        let document = folder_document();
        let mutation = SceneFolderFileMutation {
            path: path.clone(),
            original_bytes: None,
            next_snapshot: SceneFolderFileSnapshot {
                source_bytes: encode_folder_document(&document).unwrap(),
                document,
            },
        };
        mutation.publish_checked().unwrap();
        mutation.rollback().unwrap();
        assert!(!path.exists());
        mutation.publish_checked().unwrap();
        std::fs::write(&path, b"external").unwrap();
        assert!(mutation.rollback().is_err());
        assert_eq!(std::fs::read(&path).unwrap(), b"external");
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn scene_assignment_mutation_can_publish_and_restore_original_bytes() {
        let root = temporary_asset_root("rollback"); // 本用例独立作者根。
        let path = folder_file_path(&root); // 精确归类文件目标。
        std::fs::create_dir_all(path.parent().expect("测试路径有父目录")).expect("应创建测试目录");
        let mut original = b"\xef\xbb\xbf".to_vec();
        original.extend(encode_folder_document(&folder_document()).expect("测试文档合法"));
        std::fs::write(&path, &original).expect("应写入原始文件");
        let scene_id = SceneId::parse("HN-01").expect("测试SceneId合法");
        let mutation = prepare_scene_assignment_mutation(
            &root,
            Some(original.clone()),
            &scene_id,
            Some("FOLDER-1"),
        )
        .expect("应准备归类改写")
        .expect("归属变化应产生事务");
        mutation.publish_checked().expect("基线一致时应发布");
        assert_ne!(std::fs::read(&path).expect("新文件存在"), original); // 发布确实写入场景归属。
        mutation.rollback().expect("后续场景事务失败时应恢复");
        assert_eq!(std::fs::read(&path).expect("旧文件恢复"), original); // 回滚恢复精确原字节。
        let catalog = root.join("scenes/catalog.json");
        std::fs::create_dir_all(catalog.parent().unwrap()).unwrap();
        std::fs::write(&catalog, b"external").unwrap();
        // 分类已发布后，目录等长外改仍须拒绝，并只回退自己刚写的分类。
        assert!(publish_catalog_edit(&catalog, b"original", b"next", Some(&mutation)).is_err());
        assert_eq!(std::fs::read(&catalog).unwrap(), b"external");
        assert_eq!(std::fs::read(&path).unwrap(), original);
        std::fs::remove_dir_all(&root).expect("应清理测试目录"); // 仅删除本测试唯一目录。
    }

    #[test]
    fn assignment_removal_preserves_a_later_external_write_on_rollback() {
        let root = temporary_asset_root("remove-rollback");
        let path = folder_file_path(&root);
        let scene = SceneId::parse("HN-01").unwrap();
        assert!(prepare_scene_assignment_removal(&root, &scene).unwrap().is_none());
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        let mut document = folder_document();
        assign_scene_to_folder(&mut document, &scene, Some("FOLDER-1")).unwrap();
        std::fs::write(&path, encode_folder_document(&document).unwrap()).unwrap();

        let mutation = prepare_scene_assignment_removal(&root, &scene).unwrap().unwrap();
        mutation.publish_checked().unwrap();
        let mut external = std::fs::read(&path).unwrap();
        assert!(!decode_folder_document(&external).unwrap().scene_folders.contains_key(scene.as_str()));
        // 同一份合法文档只改空白，回滚也必须保留后来者的精确字节。
        external.push(b'\n');
        std::fs::write(&path, &external).unwrap();
        assert!(mutation.rollback().is_err());
        assert_eq!(std::fs::read(&path).unwrap(), external);
        std::fs::remove_dir_all(root).unwrap();
    }
}
