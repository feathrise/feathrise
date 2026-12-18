//! 外链是文档版本的一部分：草稿复用已冻结字节，保存前校验路径与内容。

use super::{reader::{array, decode_buffer_uri, read_chunk_ranges, JSON_CHUNK}, types::AnimationDocument};
use bevy::tasks::{AsyncComputeTaskPool, IoTaskPool, TaskPool};
use sha2::{Digest, Sha256};
use std::{collections::BTreeSet, io::{self, Read}, path::{Component, Path, PathBuf}, sync::Arc};

/// 在后台按块复核已冻结字节；路径归属和目标身份由对应文件的调用方校验。
pub fn file_matches_bytes(path: &Path, expected: &[u8]) -> io::Result<bool> {
    let mut file = std::fs::File::open(path)?;
    let mut remaining = expected;
    let mut buffer = [0_u8; 64 * 1024];
    loop {
        let read = file.read(&mut buffer)?;
        if read == 0 { return Ok(remaining.is_empty()); }
        if remaining.get(..read) != Some(&buffer[..read]) { return Ok(false); }
        remaining = &remaining[read..];
    }
}

struct ExternalInput {
    uri: String,
    path: PathBuf,
    bytes: Arc<[u8]>,
}

impl ExternalInput {
    fn read(source: &Path, uri: &str) -> Result<Self, String> {
        let path = resolve(source, uri)?;
        let bytes = std::fs::read(&path).map_err(|error| format!("读取外部资源 {uri} 失败：{error}"))?.into();
        Ok(Self { uri: uri.to_owned(), path, bytes })
    }

    fn freeze(self) -> FrozenExternal {
        let digest = Sha256::digest(self.bytes.as_ref()).into();
        FrozenExternal { uri: self.uri, path: self.path, digest, bytes: self.bytes }
    }
}

#[derive(Clone, Debug)]
pub(super) struct FrozenExternal {
    uri: String,
    path: PathBuf,
    digest: [u8; 32],
    bytes: Arc<[u8]>,
}

/// 一个 GLB 草稿的外链版本；场景与独立文档共用，克隆不会复制外链字节。
#[derive(Clone, Debug)]
pub struct GlbExternalSnapshot {
    path: PathBuf,
    entries: Arc<[FrozenExternal]>,
    digest: String,
}

impl GlbExternalSnapshot {
    /// 计算池识别引用并校验文档，IO 池只读取外链；调用方另核对主文件身份。
    pub async fn capture_async(path: &Path, bytes: Arc<Vec<u8>>) -> Result<Self, String> {
        let input = bytes.clone();
        let uris = AsyncComputeTaskPool::get_or_init(TaskPool::new)
            .spawn(async move { external_uris(&input) }).await?;
        let path = path.to_owned();
        let io_path = path.clone();
        let inputs = IoTaskPool::get_or_init(TaskPool::new).spawn(async move {
            uris.iter().map(|uri| ExternalInput::read(&io_path, uri)).collect::<Result<Vec<_>, _>>()
        }).await?;
        let snapshot = AsyncComputeTaskPool::get_or_init(TaskPool::new).spawn(async move {
            let entries: Arc<[_]> = inputs.into_iter().map(ExternalInput::freeze).collect::<Vec<_>>().into();
            let digest = snapshot_digest(&entries);
            Self { path, entries, digest }
        }).await;
        let check = snapshot.clone();
        IoTaskPool::get_or_init(TaskPool::new).spawn(async move {
            for entry in check.entries.iter() {
                if !entry.matches_disk(&check.path)? {
                    return Err(format!("读取外部资源时文件发生变化：{}", entry.uri));
                }
            }
            Ok::<_, String>(())
        }).await?;
        // 使用同一冻结版本在计算池检查完整文档，避免 I/O worker 解码动画曲线。
        AsyncComputeTaskPool::get_or_init(TaskPool::new).spawn(async move {
            let document = snapshot.open_document(bytes.as_ref().clone())?;
            if !document.source.external_complete {
                return Err("GLB 外部资源未完整冻结，不能建立保存事务".into());
            }
            Ok(snapshot)
        }).await
    }

    #[cfg(test)]
    pub(super) fn capture(path: &Path, bytes: &[u8]) -> Result<Self, String> {
        bevy::tasks::block_on(Self::capture_async(path, Arc::new(bytes.to_vec())))
    }

    /// 固定版本摘要可与 GLB 自身哈希组成交互票据；无外链也有稳定的摘要。
    pub fn version_digest(&self) -> &str { &self.digest }

    /// 没有外链的旧场景可继续使用原来的 GLB 文件哈希作为交互票据。
    pub fn is_empty(&self) -> bool { self.entries.is_empty() }

    /// 在后台复核全部外链原路径和内容，用于候选交接及原子写入前的冲突检查。
    pub fn check_disk(&self) -> Result<(), String> {
        if !unchanged(&self.path, &self.entries)? {
            return Err("GLB 的外部资源已被修改，保存已停止；原草稿已保留".into());
        }
        Ok(())
    }

    /// 草稿换代必须重用已冻结外链，不会在操作中静默采用磁盘上的新版本。
    pub fn open_document(&self, bytes: Vec<u8>) -> Result<AnimationDocument, String> {
        if !bytes.starts_with(b"glTF") { return Err("来源不是 GLB 文件".into()); }
        AnimationDocument::from_bytes_with_external(&self.path, bytes, Some(&self.entries))
    }

    /// 已验证的场景几何可直接作为 UV、材质等只读入口的文档来源，禁止混用其他版本的外链。
    pub fn open_draft_document(&self, base: &[u8], structure: Arc<super::GlbStructure>) -> Result<AnimationDocument, String> {
        if !base.starts_with(b"glTF") || structure.chunks.is_empty() || snapshot_digest(&structure.external) != self.digest {
            return Err("网格草稿与冻结的 GLB 或外链不一致".into());
        }
        AnimationDocument::from_frozen_geometry(&self.path, base.into(), structure)
    }

    /// 结构和网格读取共享同一冻结版本；外链修改不会改变已打开的草稿。
    pub fn open_structure(&self, bytes: &[u8]) -> Result<super::GlbStructure, String> {
        let document = self.open_document(bytes.to_vec())?;
        super::GlbStructure::from_document(&document)
    }

    /// 临时显示副本携带精确冻结的缓冲及图片，不依赖候选文件的存放目录。
    pub fn preview_bytes(&self, bytes: &[u8]) -> Result<Vec<u8>, String> {
        let mut structure = self.open_structure(bytes)?;
        structure.embed_external_preview(self)?;
        structure.encode()
    }

    pub(super) fn resource(&self, uri: &str) -> Result<&[u8], String> {
        frozen_resource(&self.entries, uri).map(|(bytes, _)| bytes)
    }
}

/// 只提取需要读盘的 URI；完整格式与缓冲校验仍由原文档解析器负责。
fn external_uris(bytes: &[u8]) -> Result<Vec<String>, String> {
    if !bytes.starts_with(b"glTF") { return Err("来源不是 GLB 文件".into()); }
    let chunks = read_chunk_ranges(bytes)?;
    let (_, json) = chunks.into_iter().find(|(kind, _)| *kind == JSON_CHUNK)
        .ok_or("GLB 缺少 JSON 数据块")?;
    let json: serde_json::Value = serde_json::from_slice(&bytes[json])
        .map_err(|error| format!("动画 JSON 无效：{error}"))?;
    let mut uris = Vec::new();
    let mut seen = BTreeSet::new();
    for key in ["buffers", "images"] {
        for item in array(&json, key) {
            if let Some(uri) = item.get("uri") {
                let uri = uri.as_str().ok_or("GLB 外部资源 URI 无效")?;
                if !uri.starts_with("data:") && seen.insert(uri) { uris.push(uri.to_owned()); }
            }
        }
    }
    Ok(uris)
}

pub(super) fn frozen_resource<'a>(entries: &'a [FrozenExternal], uri: &str) -> Result<(&'a [u8], &'a Path), String> {
    entries.iter().find(|entry| entry.uri == uri).map(|entry| (entry.bytes.as_ref(), entry.path.as_path()))
        .ok_or_else(|| format!("资源尚未冻结：{uri}"))
}

pub(super) fn image_mime(uri: &str, bytes: &[u8]) -> Option<&'static str> {
    if bytes.starts_with(b"\x89PNG\r\n\x1a\n") { return Some("image/png"); }
    if bytes.starts_with(&[0xff, 0xd8, 0xff]) { return Some("image/jpeg"); }
    if bytes.starts_with(b"\xabKTX 20\xbb\r\n\x1a\n") { return Some("image/ktx2"); }
    if bytes.starts_with(b"RIFF") && bytes.get(8..12) == Some(&b"WEBP"[..]) { return Some("image/webp"); }
    // glTF 可按扩展名确定媒体类型；保留引擎支持的常见格式。
    let extension = uri.rsplit_once('.')?.1.to_ascii_lowercase();
    match extension.as_str() {
        "png" => Some("image/png"), "jpg" | "jpeg" => Some("image/jpeg"),
        "webp" => Some("image/webp"), "ktx2" => Some("image/ktx2"),
        "gif" => Some("image/gif"), "bmp" => Some("image/bmp"),
        "dds" => Some("image/vnd-ms.dds"), "avif" => Some("image/avif"), _ => None,
    }
}

impl super::GlbStructure {
    /// 显示副本必须嵌入外链，也必须正规化 Bevy 无法直接解转义的二进制 data URI。
    pub fn requires_self_contained_preview(&self) -> bool {
        !self.external.is_empty() || ["buffers", "images"].iter().any(|key| {
            array(&self.json, key).iter().any(|item| {
                item.get("uri").and_then(serde_json::Value::as_str)
                    .is_some_and(|uri| uri.starts_with("data:") && uri.contains('%'))
            })
        })
    }
}

impl AnimationDocument {
    /// 预览监听只按已冻结的工程文件身份认领外链变更，不在帧内重读或遍历所有 URI。
    pub fn references_external(&self, path: &Path) -> bool {
        self.source.external.binary_search_by(|entry| entry.path.as_path().cmp(path)).is_ok()
    }

    pub fn has_external_files(&self) -> bool { !self.source.external.is_empty() }

    /// 判断显示副本是否需要改写 URI；可在后台冻结文档时复用，避免每次手势重解析普通 GLB。
    pub fn requires_self_contained_preview(&self) -> bool {
        self.source.structure.requires_self_contained_preview()
    }

    /// 独立 GLB 的未保存草稿也使用打开时冻结的资源，预览不访问已变化的磁盘文件。
    pub fn encode_self_contained_preview(&self) -> Result<Vec<u8>, String> {
        let bytes = self.encode()?;
        if !self.requires_self_contained_preview() { return Ok(bytes); }
        let entries = self.source.external.clone();
        let snapshot = GlbExternalSnapshot {
            path: self.source.path.clone(),
            digest: snapshot_digest(&entries),
            entries,
        };
        snapshot.preview_bytes(&bytes)
    }
}

fn snapshot_digest(entries: &[FrozenExternal]) -> String {
    let mut ordered: Vec<_> = entries.iter().collect();
    ordered.sort_unstable_by(|left, right| left.uri.cmp(&right.uri));
    let mut digest = Sha256::new();
    digest.update(b"feathrise-glb-external-v1");
    for entry in ordered {
        // 长度前缀避免不同 URI 和本机路径拼接后出现歧义；路径保留系统原始编码。
        for part in [entry.uri.as_bytes(), entry.path.as_os_str().as_encoded_bytes(), &entry.digest] {
            digest.update((part.len() as u64).to_le_bytes());
            digest.update(part);
        }
    }
    let mut hex = String::with_capacity(64);
    for byte in digest.finalize() {
        use std::fmt::Write;
        write!(&mut hex, "{byte:02x}").expect("写入字符串不会失败");
    }
    hex
}

/// 只在后台打开或重新解析文档。重复 URI 共用同一份内存和磁盘身份。
pub(super) struct ExternalCapture<'a> {
    source: &'a Path,
    inherited: Option<&'a [FrozenExternal]>,
    entries: Vec<FrozenExternal>,
}

impl<'a> ExternalCapture<'a> {
    pub fn new(source: &'a Path, inherited: Option<&'a [FrozenExternal]>) -> Self {
        Self { source, inherited, entries: Vec::new() }
    }

    pub fn capture(&mut self, uri: &str) -> Result<Arc<[u8]>, String> {
        if let Some(entry) = self.entries.iter().find(|entry| entry.uri == uri) {
            return Ok(entry.bytes.clone());
        }
        let entry = if let Some(inherited) = self.inherited {
            inherited.iter().find(|entry| entry.uri == uri).cloned()
                .ok_or_else(|| format!("草稿引用了尚未冻结的外部资源：{uri}"))?
        } else {
            let entry = ExternalInput::read(self.source, uri)?.freeze();
            // 读取完成后重查路径和摘要，防止加载时取得跨文件替换的混合版本。
            if !entry.matches_disk(self.source)? {
                return Err(format!("读取外部资源时文件发生变化：{uri}"));
            }
            entry
        };
        let bytes = entry.bytes.clone();
        self.entries.push(entry);
        Ok(bytes)
    }

    pub fn finish(mut self) -> Arc<[FrozenExternal]> {
        // URI 查找不依赖顺序。后台以真实路径排序，让外链图片事件可直接二分查询。
        self.entries.sort_by(|a, b| a.path.cmp(&b.path));
        self.entries.into()
    }
}

impl FrozenExternal {
    fn matches_disk(&self, source: &Path) -> Result<bool, String> {
        let path = match resolve(source, &self.uri) {
            Ok(path) => path,
            Err(_) => return Ok(false),
        };
        if path != self.path { return Ok(false); }
        // 快照已有完整字节，流式比较即可检测内容变更，无需在 I/O 池重复计算摘要。
        let matches = match file_matches_bytes(&path, &self.bytes) {
            Ok(matches) => matches,
            Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(false),
            Err(error) => return Err(format!("校验外部资源 {} 失败：{error}", self.uri)),
        };
        Ok(matches && resolve(source, &self.uri).ok().as_ref() == Some(&self.path))
    }
}

pub(super) fn unchanged(source: &Path, entries: &[FrozenExternal]) -> Result<bool, String> {
    for entry in entries {
        if !entry.matches_disk(source)? { return Ok(false); }
    }
    Ok(true)
}

/// 保存后的重新加载必须仍属于相同的外部资源版本。
pub(super) fn same(left: &[FrozenExternal], right: &[FrozenExternal]) -> bool {
    left.len() == right.len() && left.iter().zip(right).all(|(left, right)| {
        left.uri == right.uri && left.path == right.path && left.digest == right.digest
    })
}

fn resolve(source: &Path, uri: &str) -> Result<PathBuf, String> {
    if uri.contains([':', '?', '#', '\\']) {
        return Err("外部资源需要本地相对 URI".into());
    }
    let decoded = decode_buffer_uri(uri)?;
    let relative = std::str::from_utf8(&decoded).map_err(|_| "外部资源 URI 不是 UTF-8")?;
    if relative.contains([':', '\\', '\0']) {
        return Err("外部资源需要本地相对 URI".into());
    }
    let relative = Path::new(relative);
    if relative.is_absolute() || relative.components().any(|part| matches!(part, Component::Prefix(_) | Component::RootDir)) {
        return Err("外部资源需要本地相对 URI".into());
    }
    source.parent().unwrap_or(Path::new(".")).join(relative).canonicalize()
        .map_err(|error| format!("无法定位外部资源 {uri}：{error}"))
}
