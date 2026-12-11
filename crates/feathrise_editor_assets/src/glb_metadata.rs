//! 资产目录与作者工具共享的有界 GLB 首块读取，只读取头和 JSON。

use serde_json::Value;
use std::{
    fs::{self, File, Metadata},
    io::{BufReader, Read},
    path::Path,
};

mod summary;
pub use summary::{GlbSummary, read_summary};

pub const MAX_MODEL_BYTES: u64 = 256 * 1024 * 1024;

pub fn ordinary(path: &Path) -> Result<Metadata, String> {
    let metadata = fs::symlink_metadata(path)
        .map_err(|error| format!("读取 {} 失败：{error}", path.display()))?;
    #[cfg(windows)]
    let linked = {
        use std::os::windows::fs::MetadataExt;
        metadata.file_attributes() & 0x400 != 0
    };
    #[cfg(not(windows))]
    let linked = metadata.file_type().is_symlink();
    if linked {
        return Err(format!("绑骨资产路径不能经过链接：{}", path.display()));
    }
    Ok(metadata)
}

pub fn open_glb(path: &Path, max_bytes: u64) -> Result<File, String> {
    let metadata = ordinary(path)?;
    if !metadata.is_file() || !(20..=max_bytes).contains(&metadata.len()) {
        let limit = if max_bytes == MAX_MODEL_BYTES {
            "256 MiB 内的"
        } else {
            "GLB v2 长度范围内的"
        };
        return Err(format!("GLB 必须是{limit}有效普通文件：{}", path.display()));
    }
    File::open(path).map_err(|error| format!("打开 GLB {} 失败：{error}", path.display()))
}

pub fn read_directory(path: &Path) -> Result<Value, String> {
    // 目录只读头和 JSON，BIN 块不需要沿用绑骨的整文件处理预算。
    read_json(path, u64::from(u32::MAX))
}

pub fn read_json(path: &Path, max_bytes: u64) -> Result<Value, String> {
    let (file, size, _) = json_chunk(path, max_bytes, None)?;
    // 大骨架的目录不能因 JSON 大小被截断；流式解析也无需同时保留一份原始 JSON。
    serde_json::from_reader(BufReader::new(file.take(size as u64)))
        .map_err(|error| format!("解析 GLB 目录失败：{error}"))
}

fn json_chunk(path: &Path, max_bytes: u64, json_budget: Option<usize>) -> Result<(File, usize, u64), String> {
    let mut file = open_glb(path, max_bytes)?;
    let length = file.metadata().map_err(|error| error.to_string())?.len();
    let mut header = [0; 20];
    file.read_exact(&mut header)
        .map_err(|error| error.to_string())?;
    let field = |offset| u32::from_le_bytes(header[offset..offset + 4].try_into().unwrap());
    let size = field(12) as usize;
    if &header[..4] != b"glTF"
        || field(4) != 2
        || u64::from(field(8)) != length
        || length > max_bytes
        || &header[16..] != b"JSON"
        || size == 0
        || json_budget.is_some_and(|limit| size > limit)
        || 20 + size as u64 > length
    {
        return Err(format!("无效或超出元数据预算的 GLB：{}", path.display()));
    }
    Ok((file, size, length - 20 - size as u64))
}

/// 浏览器摘要顺序读取 JSON，不把骨架规模转成额外的元数据大小上限。
/// 读取器限制在 JSON 块之内，二进制块不会被反序列化器预读。
pub fn json_reader(path: &Path) -> Result<impl Read, String> {
    let (file, size, _) = json_chunk(path, u64::from(u32::MAX), None)?;
    Ok(BufReader::new(file.take(size as u64)))
}

/// 修改 Feathrise 摆放元数据时只持有 JSON；后续二进制、动画及未知块可从同一文件句柄原样流式复制。
pub fn json_prefix(path: &Path, max_bytes: u64, json_budget: Option<usize>) -> Result<(Vec<u8>, File, u64), String> {
    let (mut file, size, tail) = json_chunk(path, max_bytes, json_budget)?;
    // 动作目录只读第一个 JSON chunk，网格、权重和纹理二进制不进入 Rust 内存。
    let mut bytes = vec![0; size];
    file.read_exact(&mut bytes)
        .map_err(|error| error.to_string())?;
    Ok((bytes, file, tail))
}
