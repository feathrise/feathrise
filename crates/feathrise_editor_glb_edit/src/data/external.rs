//! 外链是文档版本的一部分。任务分池读取与校验，草稿和预览只消费已冻结版本。

use super::{reader::{array, read_chunk_ranges, JSON_CHUNK}, types::AnimationDocument};
use bevy::tasks::{AsyncComputeTaskPool, IoTaskPool, TaskPool};
use feathrise_editor_glb_save::{ExternalInput, check_external, snapshot_digest};
use std::{collections::BTreeSet, path::{Path, PathBuf}, sync::Arc};

pub use feathrise_editor_glb_save::file_matches_bytes;
pub(super) use feathrise_editor_glb_save::{ExternalCapture, FrozenExternal, frozen_resource};
#[cfg(test)]
pub(super) use feathrise_editor_glb_save::same_external as same;

/// 一个 GLB 草稿的外链版本；场景与独立文档共用，克隆不会复制外链字节。
#[derive(Clone, Debug)]
pub struct GlbExternalSnapshot {
    path: PathBuf,
    entries: Arc<[FrozenExternal]>,
    digest: String,
}

/// 只在同一次原件校验中借给调用方，防止把可编辑草稿和另一版本的外链拼在一起。
pub struct CapturedGlb {
    document: AnimationDocument,
    external: GlbExternalSnapshot,
}

impl CapturedGlb {
    pub fn document(&self) -> &AnimationDocument { &self.document }
    pub fn external(&self) -> &GlbExternalSnapshot { &self.external }
}

impl GlbExternalSnapshot {
    /// 计算池识别引用并校验文档，IO 池只读取外链；调用方另核对主文件身份。
    pub async fn capture_async(path: &Path, bytes: Arc<Vec<u8>>) -> Result<Self, String> {
        Self::capture_with_document(path, bytes, |_| Ok(())).await.map(|(external, ())| external)
    }

    async fn freeze_inputs(path: &Path, input: Arc<Vec<u8>>) -> Result<Self, String> {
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
        IoTaskPool::get_or_init(TaskPool::new).spawn(async move {
            for entry in snapshot.entries.iter() {
                entry.check_capture(&snapshot.path)?;
            }
            Ok(snapshot)
        }).await
    }

    /// 在校验原件的同一个计算任务中读取场景，避免再次复制并解码整份 GLB。
    pub async fn capture_with_document<T: Send + 'static>(
        path: &Path, bytes: Arc<Vec<u8>>,
        read: impl FnOnce(&CapturedGlb) -> Result<T, String> + Send + 'static,
    ) -> Result<(Self, T), String> {
        let snapshot = Self::freeze_inputs(path, bytes.clone()).await?;
        AsyncComputeTaskPool::get_or_init(TaskPool::new).spawn(async move {
            let document = snapshot.open_document(bytes.as_ref().clone())?;
            if !document.source.external_complete {
                return Err("GLB 外部资源未完整冻结，不能建立保存事务".into());
            }
            let source = CapturedGlb { document, external: snapshot };
            let result = read(&source)?;
            Ok((source.external, result))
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
        check_external(&self.path, &self.entries)
    }

    /// 草稿换代必须重用已冻结外链，不会在操作中静默采用磁盘上的新版本。
    pub fn open_document(&self, bytes: Vec<u8>) -> Result<AnimationDocument, String> {
        if !bytes.starts_with(b"glTF") { return Err("来源不是 GLB 文件".into()); }
        AnimationDocument::from_bytes_with_external(&self.path, bytes, Some(&self.entries))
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
    /// 后台从原版及冻结外链生成恢复清单。不能从当前磁盘取摘要，否则会把外改误认成草稿的基线。
    pub fn recovery_sources(&self) -> Result<Vec<(PathBuf, Option<String>)>, String> {
        let (primary, external) = self.disk_identity.as_ref().ok_or("GLB 缺少原件版本")?;
        if self.read_only || !self.source.external_complete || *external != snapshot_digest(&self.source.external) {
            return Err("GLB 来源不完整或外链版本已变化".into());
        }
        let mut sources = vec![(self.source.path.clone(), Some(primary.clone()))];
        if self.has_external_files() {
            let mut seen = BTreeSet::new();
            for uri in external_uris(self.disk_bytes())? {
                let entry = FrozenExternal::find(&self.source.external, &uri)?;
                if seen.insert(entry.path()) {
                    sources.push((entry.path().to_owned(), Some(entry.digest_hex())));
                }
            }
        }
        Ok(sources)
    }

    /// 只允许候选引用原件已冻结的外链。草稿可完整重读，但下次保存仍须核对恢复前的磁盘原件。
    pub fn recovery_draft(&self, bytes: Vec<u8>) -> Result<Self, String> {
        let mut draft = self.from_frozen_bytes(bytes)?;
        if draft.read_only || !draft.source.external_complete
            || self.disk_identity.as_ref().is_none_or(|(_, external)| *external != snapshot_digest(&draft.source.external))
        {
            return Err("GLB 草稿与原件外链不符或不可写".into());
        }
        draft.follow_structure_disk(self);
        Ok(draft)
    }

    /// 用于核对后台解码后才打开的文件，不扫描字节，也不接受两份未知版本。
    pub fn same_disk_version(&self, other: &Self) -> bool {
        self.source.path == other.source.path && self.disk_identity.is_some()
            && self.disk_identity == other.disk_identity
    }

    /// 预览监听只按已冻结的工程文件身份认领外链变更，不在帧内重读或遍历所有 URI。
    pub fn references_external(&self, path: &Path) -> bool {
        self.source.external.binary_search_by(|entry| entry.path().cmp(path)).is_ok()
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
