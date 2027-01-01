//! 冻结外部缓冲和图片，校验规范路径、原始字节与版本摘要。草稿换代不回读磁盘。

use crate::{ExternalCapture, ExternalInput, FrozenExternal};
use sha2::{Digest, Sha256};
use std::{
    io,
    path::{Component, Path, PathBuf},
    sync::Arc,
};

/// 在后台按块复核已冻结字节；路径归属和目标身份由对应文件的调用方校验。
pub fn file_matches_bytes(path: &Path, expected: &[u8]) -> io::Result<bool> {
    feathrise_editor_assets::files::reader_matches_bytes(std::fs::File::open(path)?, expected)
}

impl ExternalInput {
    pub fn read(source: &Path, uri: &str) -> Result<Self, String> {
        let path = resolve(source, uri)?;
        let bytes = std::fs::read(&path).map_err(|error| format!("读取外部资源 {uri} 失败：{error}"))?.into();
        Ok(Self { uri: uri.to_owned(), path, bytes })
    }

    pub fn freeze(self) -> FrozenExternal {
        let digest = Sha256::digest(self.bytes.as_ref()).into();
        FrozenExternal { uri: self.uri, path: self.path, digest, bytes: self.bytes }
    }
}

pub fn frozen_resource<'a>(entries: &'a [FrozenExternal], uri: &str) -> Result<(&'a [u8], &'a Path), String> {
    let entry = FrozenExternal::find(entries, uri)?;
    Ok((&entry.bytes, entry.path()))
}

pub fn snapshot_digest(entries: &[FrozenExternal]) -> String {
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
    digest_hex(&digest.finalize())
}

fn digest_hex(bytes: &[u8]) -> String {
    let mut hex = String::with_capacity(64);
    for byte in bytes {
        use std::fmt::Write;
        write!(&mut hex, "{byte:02x}").expect("写入字符串不会失败");
    }
    hex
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
            FrozenExternal::find(inherited, uri)
                .map_err(|_| format!("草稿引用了尚未冻结的外部资源：{uri}"))?.clone()
        } else {
            let entry = ExternalInput::read(self.source, uri)?.freeze();
            // 读取完成后重查路径和摘要，防止加载时取得跨文件替换的混合版本。
            entry.check_capture(self.source)?;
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
    pub fn find<'a>(entries: &'a [Self], uri: &str) -> Result<&'a Self, String> {
        entries.iter().find(|entry| entry.uri == uri).ok_or_else(|| format!("资源尚未冻结：{uri}"))
    }

    /// 恢复来源沿用冻结时的摘要。再次访问磁盘时仍须重新检查内容。
    pub fn digest_hex(&self) -> String { digest_hex(&self.digest) }

    pub fn path(&self) -> &Path {
        &self.path
    }

    /// 同步打开和异步分池读取都必须在冻结后复核，以免采用跨文件替换的混合版本。
    pub fn check_capture(&self, source: &Path) -> Result<(), String> {
        if !self.matches_disk(source)? {
            return Err(format!("读取外部资源时文件发生变化：{}", self.uri));
        }
        Ok(())
    }

    fn matches_disk(&self, source: &Path) -> Result<bool, String> {
        let path = match resolve(source, &self.uri) {
            Ok(path) => path,
            Err(_) => return Ok(false),
        };
        if path != self.path {
            return Ok(false);
        }
        // 快照已有完整字节，流式比较即可检测内容变更，无需在 I/O 池重复计算摘要。
        let matches = match file_matches_bytes(&path, &self.bytes) {
            Ok(matches) => matches,
            Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(false),
            Err(error) => return Err(format!("校验外部资源 {} 失败：{error}", self.uri)),
        };
        #[cfg(test)]
        if let Some(inject) = crate::tests::DURING_EXTERNAL_CHECK.take() {
            inject(source);
        }
        Ok(matches && resolve(source, &self.uri).ok().as_ref() == Some(&self.path))
    }
}

/// 场景候选交接和独立文档写入调用相同的外链校验。
pub fn check_external(source: &Path, entries: &[FrozenExternal]) -> Result<(), String> {
    check_external_version(source, entries, &mut crate::GlbWrite::Failed)
}

pub(crate) fn check_external_version(
    source: &Path, entries: &[FrozenExternal], outcome: &mut crate::GlbWrite,
) -> Result<(), String> {
    if !unchanged(source, entries)? {
        *outcome = crate::GlbWrite::Conflict;
        return Err("GLB 的外部资源已被修改，保存已停止；原草稿已保留".into());
    }
    Ok(())
}

pub(crate) fn unchanged(source: &Path, entries: &[FrozenExternal]) -> Result<bool, String> {
    for entry in entries {
        if !entry.matches_disk(source)? {
            return Ok(false);
        }
    }
    Ok(true)
}

/// 保存后的重新加载必须仍属于相同的外部资源版本。
pub fn same_external(left: &[FrozenExternal], right: &[FrozenExternal]) -> bool {
    left.len() == right.len()
        && left
            .iter()
            .zip(right)
            .all(|(left, right)| left.uri == right.uri && left.path == right.path && left.digest == right.digest)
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
    if relative.is_absolute()
        || relative.components().any(|part| matches!(part, Component::Prefix(_) | Component::RootDir))
    {
        return Err("外部资源需要本地相对 URI".into());
    }
    source
        .parent()
        .unwrap_or(Path::new("."))
        .join(relative)
        .canonicalize()
        .map_err(|error| format!("无法定位外部资源 {uri}：{error}"))
}

/// 外部 URI 与内嵌二进制 data URI 共用转义解析，二进制载荷无需转换成 UTF-8。
pub fn decode_buffer_uri(uri: &str) -> Result<Vec<u8>, String> {
    let mut decoded = Vec::new();
    let mut bytes = uri.bytes();
    while let Some(byte) = bytes.next() {
        if byte == b'%' {
            let high = bytes.next().and_then(|byte| (byte as char).to_digit(16)).ok_or("buffer URI 转义无效")?;
            let low = bytes.next().and_then(|byte| (byte as char).to_digit(16)).ok_or("buffer URI 转义无效")?;
            decoded.push((high * 16 + low) as u8);
        } else {
            decoded.push(byte);
        }
    }
    Ok(decoded)
}
