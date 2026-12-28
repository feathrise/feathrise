//! 作者文件受检读取与安全写入辅助函数。

use std::collections::BTreeSet;
use std::io::{self, Read, Seek, Write};
use std::path::{Component, Path, PathBuf}; // 资产根约束与同目录原子替换。
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};

use feathrise_scene_content::{
    SCENE_CATALOG_ASSET_PATH, SceneCatalogAsset, SceneCatalogEntry, SceneManifestAsset,
    SceneTerrainObject, authoring_io::read_json_file,
};

static TEMP_FILE_COUNTER: AtomicU64 = AtomicU64::new(0); // 只用于临时文件唯一后缀。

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
    serde_json::from_slice(bytes)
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

pub use feathrise_scene_content::authoring_io::{bytes_hash, file_hash as destination_hash};

/// 副本由作者确认覆盖时，在正式事务最终发布前再次核验作者看到的磁盘版本。
pub fn replace_confirmed(path: &Path, bytes: &[u8], baseline: &str, before_publish: impl Fn() -> Result<(), String>) -> Result<(), String> {
    replace_confirmed_with_source(path, bytes, baseline, || Ok(()), before_publish)
}

/// GLB 的原件和外链比对可能耗时。先检查这些输入，最后再核对被覆盖文件的摘要及当前发布许可。
pub fn replace_confirmed_with_source(
    path: &Path, bytes: &[u8], baseline: &str,
    source_unchanged: impl Fn() -> Result<(), String>, before_publish: impl Fn() -> Result<(), String>,
) -> Result<(), String> {
    use feathrise_scene_content::authoring_transaction::{PreparedWrite, commit_prepared_writes_checked};
    commit_prepared_writes_checked(vec![PreparedWrite::borrowed(path.to_owned(), bytes)], |_, _| {
        source_unchanged()?;
        if destination_hash(path)? != baseline { return Err("目标文件已经改变，请重新确认覆盖".into()); }
        before_publish()
    }).map_err(|error| error.message().to_string())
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
    let mut bytes = serde_json::to_vec_pretty(value)
        .map_err(|error| format!("序列化{}失败：{error}", path.display()))?;
    bytes.push(b'\n');
    atomic_write(path, &bytes)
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
