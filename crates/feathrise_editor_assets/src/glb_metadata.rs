//! 资产目录与作者工具共用的 GLB 首块读写。目录不加载 BIN，写回保留其余块。

use serde_json::Value;
use std::{
    fs::{self, File, Metadata},
    io::{BufReader, Read, Write},
    path::Path,
};

mod summary;
pub use summary::{GlbSummary, read_summary};
pub use feathrise_editor_core::GLB_FIELDS_JSON;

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
    let size = json_length(&header, length)
        .filter(|&size| length <= max_bytes && json_budget.is_none_or(|limit| size <= limit))
        .ok_or_else(|| format!("无效或超出元数据预算的 GLB：{}", path.display()))?;
    Ok((file, size, length - 20 - size as u64))
}

/// 文件目录、草稿及场景副本以同一规则识别 GLB v2 的首块。
pub fn json_length(header: &[u8; 20], length: u64) -> Option<usize> {
    let field = |offset| u32::from_le_bytes(header[offset..offset + 4].try_into().unwrap());
    let size = field(12) as usize;
    (&header[..4] == b"glTF" && field(4) == 2 && u64::from(field(8)) == length
        && &header[16..] == b"JSON" && size != 0 && 20 + size as u64 <= length).then_some(size)
}

/// 只解码首块时按声明长度跳过后续块。BIN 可省略，扩展块的类型和顺序都由原文件决定。
pub fn split_json(bytes: &[u8]) -> Result<(&[u8], &[u8]), String> {
    let size = bytes.first_chunk().and_then(|header| json_length(header, bytes.len() as u64))
        .ok_or("GLB 2.0 文件头或 JSON 块长度无效")?;
    let (json, tail) = bytes[20..].split_at(size);
    let mut rest = tail;
    let mut has_bin = false;
    if size % 4 != 0 { return Err("GLB 数据块未按四字节对齐".into()); }
    while !rest.is_empty() {
        let (header, body) = rest.split_first_chunk::<8>().ok_or("GLB 块头不完整")?;
        let len = u32::from_le_bytes(header[..4].try_into().unwrap()) as usize;
        if len % 4 != 0 { return Err("GLB 数据块未按四字节对齐".into()); }
        let kind = &header[4..];
        if kind == b"JSON" || (has_bin && kind == b"BIN\0") {
            return Err("GLB 存在重复 JSON/BIN 数据块".into());
        }
        has_bin |= kind == b"BIN\0";
        rest = body.get(len..).ok_or("GLB 块长度越界")?;
    }
    Ok((json, tail))
}

/// 场景复制流式转存尾块，内存草稿直接借用原尾块。两种入口只重写同一段 JSON 前缀。
pub fn write_json_prefix(output: &mut impl Write, document: &Value, tail: u64) -> Result<(), String> {
    let json = serde_json::to_vec(document).map_err(|error| error.to_string())?;
    write_json_prefix_bytes(output, &json, tail)
}

/// 场景副本沿用已校验的 JSON 原文片段，避免再次转为 Value 时损失扩展字段的数字精度。
pub fn write_json_prefix_bytes(output: &mut impl Write, json: &[u8], tail: u64) -> Result<(), String> {
    let padded = json.len().next_multiple_of(4);
    let size = tail.checked_add(20 + padded as u64)
        .and_then(|n| u32::try_from(n).ok()).ok_or("超出 GLB v2 长度范围")?;
    let mut write = || -> std::io::Result<()> {
        output.write_all(b"glTF")?;
        output.write_all(&2u32.to_le_bytes())?;
        output.write_all(&size.to_le_bytes())?;
        output.write_all(&(padded as u32).to_le_bytes())?;
        output.write_all(b"JSON")?;
        output.write_all(json)?;
        output.write_all(&b"   "[..padded - json.len()])
    };
    write().map_err(|error| error.to_string())
}

#[cfg(test)]
#[test]
fn borrowed_prefix_rejects_invalid_chunks_without_interpreting_vendor_data() {
    let document = serde_json::json!({"asset": {"version": "2.0"}});
    let file = |tail: &[u8]| {
        let mut file = Vec::new();
        write_json_prefix(&mut file, &document, tail.len() as u64).unwrap();
        file.extend_from_slice(tail);
        file
    };
    let vendor = b"\x04\0\0\0VENDJSON";
    assert_eq!(split_json(&file(vendor)).unwrap().1, vendor);
    for bad in [
        &b"\0\0\0\0JSON"[..], b"\0\0\0\0BIN\0\0\0\0\0BIN\0",
        b"\x01\0\0\0VENDx", b"\x04\0\0\0VEND", b"\x04\0",
    ] {
        assert!(split_json(&file(bad)).is_err());
    }
    assert!(write_json_prefix(&mut Vec::new(), &document, u64::MAX).is_err());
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
