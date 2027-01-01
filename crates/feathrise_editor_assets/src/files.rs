//! 作者文件受检读取与安全写入辅助函数。

use std::collections::BTreeSet;
use std::io::{self, Read, Seek, Write};
use std::path::{Component, Path, PathBuf}; // 资产根约束与同目录原子替换。
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};

use feathrise_scene_content::{
    SCENE_CATALOG_ASSET_PATH, SceneCatalogAsset, SceneCatalogEntry, SceneManifestAsset,
    SceneTerrainObject, authoring_io::read_json_file,
};

pub mod identity;
pub mod gltf_uri;

static TEMP_FILE_COUNTER: AtomicU64 = AtomicU64::new(0); // 只用于临时文件唯一后缀。

/// 原始数值和 PNG 文件在 IO 任务读取，业务名称与路径随错误一起返回。
pub fn read_source_bytes(path: &Path, label: &str) -> Result<Vec<u8>, String> {
    std::fs::read(path).map_err(|error| format!("读取{label}{}失败：{error}", path.display()))
}

/// 地表、植被、静水、积水和独立地形文档共享原始数值源的字节校验。
pub fn read_exact_bytes(path: &Path, expected: usize, label: &str) -> Result<Vec<u8>, String> {
    let bytes = read_source_bytes(path, label)?;
    if bytes.len() != expected {
        return Err(format!(
            "{label}{}为{}字节，期望{}字节",
            path.display(),
            bytes.len(),
            expected
        ));
    }
    Ok(bytes)
}

/// 外链整文件和 GLB 目录都按块复核冻结字节。调用方限定读取范围，按需包裹 CancelRead。
pub fn reader_matches_bytes(mut reader: impl Read, expected: &[u8]) -> io::Result<bool> {
    let mut remaining = expected;
    let mut buffer = [0_u8; 64 * 1024];
    loop {
        let read = reader.read(&mut buffer)?;
        if read == 0 { return Ok(remaining.is_empty()); }
        if remaining.get(..read) != Some(&buffer[..read]) { return Ok(false); }
        remaining = &remaining[read..];
    }
}

/// GLB 目录、贴图文件和内存解码共用。放在 BufReader 内侧，按读取批次响应取消。
pub struct CancelRead<'a, R> {
    pub inner: R,
    pub cancelled: Option<&'a AtomicBool>,
}

impl<R: Read> Read for CancelRead<'_, R> {
    fn read(&mut self, buffer: &mut [u8]) -> io::Result<usize> {
        if self.cancelled.is_some_and(|flag| flag.load(Ordering::Relaxed)) {
            return Err(io::Error::other("资源读取已取消"));
        }
        // read_to_end 会按剩余容量扩大请求。沿用目录读取的块大小，文件总长度不受限制。
        let count = buffer.len().min(64 * 1024);
        self.inner.read(&mut buffer[..count])
    }
}

impl<R: Seek> Seek for CancelRead<'_, R> {
    fn seek(&mut self, position: io::SeekFrom) -> io::Result<u64> {
        self.inner.seek(position)
    }
}

/// glTF URI 使用百分号编码。缩略图依赖与组合导出共享同一解码，磁盘边界由调用方核对。
pub fn decode_gltf_uri(uri: &str) -> Result<String, String> {
    let mut bytes = uri.bytes();
    let mut decoded = Vec::with_capacity(uri.len());
    while let Some(b) = bytes.next() {
        if b == b'%' {
            let mut digit = || bytes.next().and_then(|v| (v as char).to_digit(16)).ok_or("模型依赖路径编码无效");
            decoded.push((digit()? * 16 + digit()?) as u8);
        } else { decoded.push(b); }
    }
    String::from_utf8(decoded).map_err(|_| "模型依赖路径编码无效".into())
}

/// 返回当前作者工程assets绝对路径；一体入口未绑定工程时沿用SDK工作区。
pub fn workspace_asset_root() -> PathBuf {
    feathrise_editor_core::workspace_asset_root()
}

/// 返回当前工作区场景作者目录。
pub fn workspace_scenes_root() -> PathBuf {
    workspace_asset_root().join("scenes")
}

/// 将正斜杠相对作者路径约束在assets根内；不接受绝对路径或父级跳转。
pub fn safe_asset_path(root: &Path, relative: &str) -> Result<PathBuf, String> {
    let path = Path::new(relative);
    if path.is_absolute()
        || relative.contains('\\')
        || relative.contains('\0')
        || relative.split('/').any(|component| {
            component.is_empty()
                || component == "."
                || component == ".."
                || component.contains(':')
                || component.ends_with('.')
                || component.ends_with(' ')
        })
        || path.components().any(|part| {
            matches!(
                part,
                Component::CurDir
                    | Component::ParentDir
                    | Component::RootDir
                    | Component::Prefix(_)
            )
        })
    {
        return Err(format!("场景作者路径必须位于assets内：{relative}"));
    }
    Ok(root.join(path))
}

/// 只有同目录存在场景清单的 scene.glb 归场景保存器管理。文件另存和源编辑均在 IO 线程检查。
pub fn check_standalone_glb(path: &Path) -> Result<(), String> {
    if path.file_name().is_some_and(|name| name.eq_ignore_ascii_case(feathrise_scene_content::SCENE_PLACEMENTS_GLB_FILE_NAME))
        && let Some(parent) = path.parent()
    {
        // 无权限或暂时无法访问时不能证明这是普通同名文件。
        match std::fs::metadata(parent.join(feathrise_scene_content::SCENE_MANIFEST_FILE_NAME)) {
            Ok(metadata) if metadata.is_file() => return Err("主场景 GLB 由场景草稿保存，请使用主场景节点的编辑入口".into()),
            Err(error) if error.kind() != io::ErrorKind::NotFound => return Err(format!("无法核对主场景清单：{error}")),
            _ => {}
        }
    }
    Ok(())
}

/// 保存零写入预检使用的跨Windows/Linux词法路径键；输入必须先通过`safe_asset_path`。
pub fn asset_path_collision_key(path: &Path) -> String {
    path.to_string_lossy().replace('\\', "/").to_lowercase() // Windows默认大小写不敏感，不能让大小写别名绕过覆盖检查。
}

/// 约束水域作者源和派生纹理只能写入当前目录条目的私有`water/`子目录。
pub fn safe_water_asset_path(
    root: &Path,
    scene_folder: &str,
    relative: &str,
) -> Result<PathBuf, String> {
    let path = safe_asset_path(root, relative)?; // 先拒绝绝对路径、父级跳转与词法别名。
    let folder = scene_folder.trim_end_matches('/');
    let expected_prefix = format!("{folder}/water/").to_lowercase();
    if folder.is_empty() || !relative.to_lowercase().starts_with(&expected_prefix) {
        return Err(format!(
            "水域作者路径必须位于当前场景私有目录{folder}/water/：{relative}"
        )); // 防止旧文件或手工JSON把场景A的保存事务指向场景B。
    }
    Ok(path)
}

/// 约束目录中可自定义文件名的权威JSON仍属于当前场景私有目录。
pub fn safe_scene_private_asset_path(
    root: &Path,
    scene_folder: &str,
    relative: &str,
) -> Result<PathBuf, String> {
    let path = safe_asset_path(root, relative)?;
    let folder = scene_folder.trim_end_matches('/');
    let expected_prefix = format!("{folder}/").to_lowercase();
    if folder.is_empty() || !relative.to_lowercase().starts_with(&expected_prefix) {
        return Err(format!(
            "场景权威路径必须位于当前私有目录{folder}/：{relative}"
        ));
    }
    Ok(path)
}

/// 从写入事务冻结的原字节解码场景目录，SDK 的场景类型统一校验格式版本。
pub fn decode_scene_catalog(path: &Path, bytes: &[u8]) -> Result<SceneCatalogAsset, String> {
    parse_json_bytes(bytes)
        .map_err(|error| format!("解析场景目录{}失败：{error}", path.display()))
}

/// 只读引用检查沿用 SDK 的文件读取，接受外部工具写入的 UTF-8 BOM。
pub fn read_scene_catalog(root: &Path) -> Result<SceneCatalogAsset, String> {
    let path = safe_asset_path(root, SCENE_CATALOG_ASSET_PATH)?;
    read_json_file(&path)
}

/// 按目录登记读取正式场景清单。身份或运行类型存疑时，无法证明不存在引用。
pub fn read_scene_manifest_for_reference_check(
    root: &Path,
    entry: &SceneCatalogEntry,
) -> Result<SceneManifestAsset, String> {
    let path = safe_asset_path(root, &entry.manifest_path())?;
    let manifest: SceneManifestAsset = read_json_file(&path)
        .map_err(|error| format!("场景{}清单不可用：{error}", entry.id))?;
    if manifest.id != entry.id || !manifest.is_data_driven() {
        return Err(format!(
            "场景{}清单身份或场景类型不受支持，无法核对引用",
            entry.id
        ));
    }
    Ok(manifest)
}

/// 旧主地形由目录登记，独立地形由清单登记。停用对象依然持有作者文件引用。
pub fn scene_terrain_document_paths<'a>(
    root_path: Option<&'a str>,
    manifest: &'a SceneManifestAsset,
    private_path: impl Fn(&'a SceneTerrainObject) -> Option<&'a str>,
) -> BTreeSet<&'a str> {
    root_path.into_iter()
        .chain(manifest.terrains.iter().flat_map(|objects| objects.iter()).filter_map(private_path))
        .collect()
}

/// 写入同目录临时文件并原子替换目标，避免AssetServer读到半份JSON或GLB。
pub fn atomic_write(path: &Path, bytes: &[u8]) -> Result<(), String> {
    write_staged(path, bytes, true, || Ok(()))
}

/// 作者另存使用独占发布；并发创建同名输出时保留先到达的文件。
pub fn atomic_create(path: &Path, bytes: &[u8], before_publish: impl FnOnce() -> Result<(), String>) -> Result<(), String> {
    write_staged(path, bytes, false, before_publish)
}

pub use feathrise_scene_content::{
    authoring_io::{bytes_hash, edit_json_bytes, file_hash as destination_hash, parse_json_bytes},
    authoring_transaction::encode_json_bytes,
};

/// 后台编辑使用同一份原件做类型校验、扩展保留和发布前复核。仅确切缺失可走新建分支。
pub fn read_json_for_edit<T: serde::de::DeserializeOwned>(
    path: &Path, kind: &str,
) -> Result<Option<(T, Vec<u8>)>, String> {
    let bytes = match std::fs::read(path) {
        Ok(bytes) => bytes,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(None),
        Err(error) => return Err(format!("读取{kind}{}失败：{error}", path.display())),
    };
    let value = parse_json_bytes(&bytes).map_err(|error| format!("解析{kind}{}失败：{error}", path.display()))?;
    Ok(Some((value, bytes)))
}

/// 单份目录编辑沿用 SDK 原子事务，首建也要拒绝期间出现的同名文件。
pub fn publish_json_edit<T: serde::Serialize + serde::de::DeserializeOwned>(
    path: &Path, original: Option<&[u8]>, next: &T,
) -> Result<(), String> {
    let (bytes, baseline) = match original {
        Some(old) => (edit_json_bytes(path, old, next)?, bytes_hash(old)),
        None => (encode_json_bytes(path, next)?, "missing".to_owned()),
    };
    replace_confirmed(path, &bytes, &baseline, || Ok(()))
}

/// 同路径同字节的工程副本也不能互换票据。规范位置和摘要都从磁盘捕获。
#[derive(Clone, PartialEq, Eq)]
pub struct AssetFileSnapshot {
    relative: String,
    canonical: PathBuf,
    digest: String,
}

impl AssetFileSnapshot {
    pub fn capture(root: &Path, relative: String) -> Result<Self, String> {
        let path = safe_asset_path(root, &relative)?;
        let canonical = path.canonicalize().map_err(|error| format!("无法打开源文件 {relative}：{error}"))?;
        let digest = destination_hash(&canonical)?;
        if digest == "missing" { return Err(format!("源文件已不存在：{relative}")); }
        // 大文件流式读取期间，工程根或中间目录可能已经改指另一份文件。
        if path.canonicalize().ok().as_ref() != Some(&canonical) {
            return Err(format!("读取期间源文件路径已变化：{relative}"));
        }
        Ok(Self { relative, canonical, digest })
    }

    pub fn relative(&self) -> &str { &self.relative }
    pub fn heap_bytes(&self) -> usize { self.relative.capacity() + self.canonical.capacity() + self.digest.capacity() }
}

/// 副本由作者确认覆盖时，在正式事务最终发布前再次核验作者看到的磁盘版本。
pub fn replace_confirmed(path: &Path, bytes: &[u8], baseline: &str, before_publish: impl Fn() -> Result<(), String>) -> Result<(), String> {
    replace_confirmed_with_source(path, bytes, baseline, || Ok(()), before_publish)
}

/// 原件和外链只比对一次。路径与发布许可必须是可重复的只读检查，核对目标内容的前后都要有效。
pub fn replace_confirmed_with_source(
    path: &Path, bytes: &[u8], baseline: &str,
    source_unchanged: impl Fn() -> Result<(), String>, before_publish: impl Fn() -> Result<(), String>,
) -> Result<(), String> {
    use feathrise_scene_save::authoring_transaction::{PreparedWrite, commit_prepared_writes_checked};
    commit_prepared_writes_checked(vec![PreparedWrite::borrowed(path.to_owned(), bytes)], |_, _| {
        source_unchanged()?;
        check_confirmed_target(path, baseline, &before_publish)
    }).map_err(|error| error.message().to_string())
}

/// 单文件覆盖及多文件事务共用最终检查。每次原子替换尝试均须按最初读取的版本复核。
pub fn check_confirmed_target(
    path: &Path, baseline: &str, before_publish: impl Fn() -> Result<(), String>,
) -> Result<(), String> {
    const CHANGED: &str = "目标文件已经改变，请重新确认覆盖";
    let before = identity::version(path)?;
    // 外部工具可在核准路径期间原位等长写回并恢复时间。许可返回后再读一次完整内容摘要。
    before_publish()?;
    if before.is_none() != (baseline == "missing") || destination_hash(path)? != baseline {
        return Err(CHANGED.into());
    }
    // 读大文件期间仍可撤销授权或出现主场景清单。最后只查许可与身份，不再遍历来源或目标。
    before_publish()?;
    if before != identity::version(path)? { return Err(CHANGED.into()); }
    Ok(())
}

fn write_staged(path: &Path, bytes: &[u8], replace: bool, before_publish: impl FnOnce() -> Result<(), String>) -> Result<(), String> {
    let parent = path
        .parent()
        .ok_or_else(|| format!("作者文件没有父目录：{}", path.display()))?;
    std::fs::create_dir_all(parent)
        .map_err(|error| format!("创建作者目录{}失败：{error}", parent.display()))?;
    let counter = TEMP_FILE_COUNTER.fetch_add(1, Ordering::Relaxed);
    let file_name = path
        .file_name()
        .and_then(|value| value.to_str())
        .ok_or_else(|| format!("作者文件名不是有效Unicode：{}", path.display()))?;
    let temporary = parent.join(format!(".{file_name}.tmp-{}-{counter}", std::process::id()));
    let mut file = std::fs::OpenOptions::new().write(true).create_new(true).open(&temporary)
        .map_err(|error| format!("创建临时作者文件{}失败：{error}", temporary.display()))?;
    let write_result = (|| {
        file.write_all(bytes)
            .map_err(|error| format!("写入临时作者文件{}失败：{error}", temporary.display()))?;
        file.sync_all()
            .map_err(|error| format!("刷新临时作者文件{}失败：{error}", temporary.display()))?;
        drop(file);
        before_publish()?; // 完整暂存就绪后才检查授权，取消不发布同名目标。
        publish_staged_file(&temporary, path, replace).map_err(|error| format!("发布{}失败：{error}", path.display()))
    })();
    // Unix 独占发布使用硬链接，成功后也要释放由本次 create_new 确认归属的暂存目录项。
    let _ = std::fs::remove_file(&temporary);
    write_result
}

/// 以UTF-8漂亮格式写JSON并补终止换行。
pub fn atomic_write_json<T: serde::Serialize>(path: &Path, value: &T) -> Result<(), String> {
    atomic_write(path, &encode_json_bytes(path, value)?)
}

#[cfg(windows)]
pub fn publish_staged_file(source: &Path, destination: &Path, replace: bool) -> std::io::Result<()> {
    use std::os::windows::ffi::OsStrExt; // Windows API要求NUL结尾UTF-16路径。
    use windows_sys::Win32::Storage::FileSystem::{
        MOVEFILE_REPLACE_EXISTING, MOVEFILE_WRITE_THROUGH, MoveFileExW,
    };

    let source_wide = source
        .as_os_str()
        .encode_wide()
        .chain(std::iter::once(0))
        .collect::<Vec<_>>();
    let destination_wide = destination
        .as_os_str()
        .encode_wide()
        .chain(std::iter::once(0))
        .collect::<Vec<_>>();
    let result = unsafe {
        MoveFileExW(
            source_wide.as_ptr(),
            destination_wide.as_ptr(),
            (if replace { MOVEFILE_REPLACE_EXISTING } else { 0 }) | MOVEFILE_WRITE_THROUGH,
        )
    };
    (result != 0).then_some(()).ok_or_else(std::io::Error::last_os_error)
}

#[cfg(not(windows))]
pub fn publish_staged_file(source: &Path, destination: &Path, replace: bool) -> std::io::Result<()> {
    if replace { std::fs::rename(source, destination) } else { std::fs::hard_link(source, destination) }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{fs, time::Duration};

    fn with_target(check: impl FnOnce(&Path)) {
        let id = TEMP_FILE_COUNTER.fetch_add(1, Ordering::Relaxed);
        let root = std::env::temp_dir().join(format!("feathrise-overwrite-{}-{id}", std::process::id()));
        fs::create_dir(&root).unwrap();
        let path = root.join("out.glb");
        check(&path);
        assert_eq!(fs::read_dir(&root).unwrap().count(), 1, "不得遗留暂存或备份文件");
        fs::remove_file(path).unwrap();
        fs::remove_dir(root).unwrap();
    }

    #[test]
    fn raw_sources_require_the_exact_length_and_report_the_file() {
        with_target(|path| {
            let missing = read_exact_bytes(path, 3, "地表权重").unwrap_err();
            assert!(missing.starts_with(&format!("读取地表权重{}失败：", path.display())));
            fs::write(path, [0, 127, 255]).unwrap();
            assert_eq!(read_exact_bytes(path, 3, "地表权重").unwrap(), [0, 127, 255]);
            for expected in [2, 4] {
                assert_eq!(
                    read_exact_bytes(path, expected, "地表权重").unwrap_err(),
                    format!("地表权重{}为3字节，期望{expected}字节", path.display()),
                );
            }
        });
    }

    #[test]
    fn overwrite_rejects_an_atomic_replacement_with_the_same_length_and_mtime() {
        with_target(|path| {
            fs::write(path, b"first").unwrap();
            let modified = fs::metadata(path).unwrap().modified().unwrap();
            let baseline = destination_hash(path).unwrap();
            let result = replace_confirmed_with_source(path, b"ours", &baseline, || Ok(()), || {
                // 真正替换目录项，并还原原时间，单看长度和时间的检查必须在这个场景标红。
                atomic_write(path, b"other").unwrap();
                fs::OpenOptions::new().write(true).open(path).unwrap().set_modified(modified).unwrap();
                let current = fs::metadata(path).unwrap();
                assert_eq!((current.len(), current.modified().unwrap()), (5, modified));
                Ok(())
            });
            assert_eq!(fs::read(path).unwrap(), b"other");
            assert!(result.unwrap_err().contains("重新确认覆盖"));
        });
    }

    #[test]
    fn overwrite_rechecks_in_place_changes_during_the_permit() {
        // 原地等长写入也能恢复修改时间。三种情况都必须保留外部版本。
        for (next, keep_time) in [(b"longer".as_slice(), true), (b"new", false), (b"new", true)] {
            with_target(|path| {
                fs::write(path, b"old").unwrap();
                let stamp = fs::metadata(path).unwrap().modified().unwrap();
                let result = replace_confirmed(path, b"ours", &destination_hash(path).unwrap(), || {
                    fs::write(path, next).unwrap();
                    let modified = if keep_time { stamp } else { stamp - Duration::from_secs(10) };
                    fs::OpenOptions::new().write(true).open(path).unwrap().set_modified(modified).unwrap();
                    Ok(())
                });
                assert_eq!(fs::read(path).unwrap(), next);
                assert!(result.unwrap_err().contains("重新确认覆盖"));
            });
        }
    }

    #[test]
    fn overwrite_rejects_permission_revoked_during_the_digest() {
        with_target(|path| {
            fs::write(path, b"old").unwrap();
            let granted = std::cell::Cell::new(true);
            let result = replace_confirmed(path, b"ours", &destination_hash(path).unwrap(), || {
                granted.replace(false).then_some(()).ok_or_else(|| "已取消".into())
            });
            assert!(result.unwrap_err().contains("已取消"));
            assert_eq!(fs::read(path).unwrap(), b"old");
        });
    }

    #[test]
    fn overwrite_preserves_missing_cancellation_and_regular_publication() {
        with_target(|path| {
            let missing = destination_hash(path).unwrap();
            let result = replace_confirmed(path, b"ours", &missing, || atomic_write(path, b"other"));
            assert_eq!(fs::read(path).unwrap(), b"other");
            assert!(result.unwrap_err().contains("重新确认覆盖"));
            fs::remove_file(path).unwrap();
            replace_confirmed(path, b"first", &missing, || Ok(())).unwrap();
            let baseline = destination_hash(path).unwrap();
            let result = replace_confirmed(path, b"ours", &baseline, || Err("已取消".into()));
            assert!(result.unwrap_err().contains("已取消"));
            assert_eq!(fs::read(path).unwrap(), b"first");
            replace_confirmed(path, b"ours", &baseline, || Ok(())).unwrap();
            assert_eq!(fs::read(path).unwrap(), b"ours");
        });
    }
}
