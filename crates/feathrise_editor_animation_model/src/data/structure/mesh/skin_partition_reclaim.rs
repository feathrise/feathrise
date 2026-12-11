//! 保存事务只截去已取得独占证明的派生后缀，其他数据及表下标保留。

use super::{active, index_field, json, list};
use serde_json::Value;
use sha2::{Digest, Sha256};
use std::sync::atomic::AtomicBool;

const TABLES: [&str; 5] = ["nodes", "meshes", "skins", "accessors", "bufferViews"];

pub(super) struct AllocationStart {
    tables: [usize; 5],
    bytes: usize,
    prefix: String,
}

impl AllocationStart {
    pub(super) fn capture(draft: &Value, bytes: usize, cancel: &AtomicBool) -> Result<Option<Self>, String> {
        if draft.pointer("/buffers/0/uri").is_some() {
            return Ok(None);
        }
        let tables = lengths(draft)?;
        let prefix = prefix_digest(draft, tables, bytes, cancel)?;
        Ok(Some(Self { tables, bytes, prefix }))
    }

    pub(super) fn end(self, draft: &Value, bytes: usize) -> Result<Value, String> {
        Ok(json!({
            "tableStart": self.tables, "tableEnd": lengths(draft)?,
            "byteStart": self.bytes, "byteEnd": bytes, "prefix": self.prefix,
        }))
    }
}

fn lengths(json: &Value) -> Result<[usize; 5], String> {
    let mut lengths = [0; 5];
    for (length, table) in lengths.iter_mut().zip(TABLES) {
        *length = list(json, table)?.len();
    }
    Ok(lengths)
}

fn read_lengths(allocation: &Value, key: &str) -> Result<[usize; 5], String> {
    let values = list(allocation, key)?;
    let mut lengths = [0; 5];
    if values.len() != lengths.len() {
        return Err("派生资源表范围无效".into());
    }
    for (length, value) in lengths.iter_mut().zip(values) {
        *length = super::index_value(value)?;
    }
    Ok(lengths)
}

pub(super) fn reclaim(
    draft: &mut Value,
    allocations: &mut Vec<Value>,
    bytes: usize,
    cancel: &AtomicBool,
) -> Result<usize, String> {
    let mut output_end = bytes;
    loop {
        let counts = lengths(draft)?;
        let mut reclaimed = None;
        for (index, saved) in allocations.iter().enumerate() {
            active(cancel)?;
            let start = index_field(saved, "byteStart")?;
            let end = index_field(saved, "byteEnd")?;
            let before = read_lengths(saved, "tableStart")?;
            if read_lengths(saved, "tableEnd")? != counts || end != output_end
                || start > end || before.iter().zip(counts).any(|(&start, end)| start > end)
            {
                continue;
            }
            let actual = prefix_digest(draft, before, start, cancel)?;
            if saved.get("prefix").and_then(Value::as_str) == Some(actual.as_str()) {
                reclaimed = Some((index, before, start));
                break;
            }
        }
        let Some((index, before, start)) = reclaimed else { return Ok(output_end); };
        for (table, count) in TABLES.into_iter().zip(before) {
            if let Some(values) = draft.get_mut(table).and_then(Value::as_array_mut) {
                values.truncate(count);
            }
        }
        allocations.swap_remove(index);
        output_end = start;
    }
}

fn prefix_digest(
    json: &Value,
    tables: [usize; 5],
    bytes: usize,
    cancel: &AtomicBool,
) -> Result<String, String> {
    let mut hash = Sha256::new();
    let root = json.as_object().ok_or("GLB 根结构无效")?;
    for (name, value) in root {
        active(cancel)?;
        if let Some(table) = TABLES.iter().position(|table| *table == name) {
            let prefix = value.as_array().and_then(|items| items.get(..tables[table])).ok_or("派生资源表已被改变")?;
            if !prefix.is_empty() {
                hash_json(&mut hash, name, serde_json::to_vec(prefix))?;
            }
        } else if name == "extensions" {
            let mut extensions = value.clone();
            if let Some(extensions) = extensions.as_object_mut() {
                extensions.remove(super::metadata::EXTENSION);
                if extensions.is_empty() { continue; }
            }
            hash_json(&mut hash, name, serde_json::to_vec(&extensions))?;
        } else if name == "extensionsUsed" {
            let declarations = value.as_array().ok_or("GLB 扩展列表无效")?;
            let retained = declarations.iter().filter(|item| item.as_str() != Some(super::metadata::EXTENSION)).collect::<Vec<_>>();
            if !retained.is_empty() {
                hash_json(&mut hash, name, serde_json::to_vec(&retained))?;
            }
        } else if name == "buffers" {
            let buffers = value.as_array().ok_or("GLB 缓冲表无效")?;
            let (first, others) = buffers.split_first().ok_or("GLB 缺少内嵌缓冲")?;
            let mut first = first.clone();
            first["byteLength"] = json!(bytes);
            hash_json(&mut hash, name, serde_json::to_vec(&first))?;
            hash_json(&mut hash, name, serde_json::to_vec(others))?;
        } else {
            hash_json(&mut hash, name, serde_json::to_vec(value))?;
        }
    }
    Ok(hex(hash.finalize().into()))
}

fn hash_json(hash: &mut Sha256, key: &str, bytes: Result<Vec<u8>, serde_json::Error>) -> Result<(), String> {
    let bytes = bytes.map_err(|error| format!("无法核验派生资源前缀：{error}"))?;
    hash.update((key.len() as u64).to_le_bytes());
    hash.update(key.as_bytes());
    hash.update((bytes.len() as u64).to_le_bytes());
    hash.update(&bytes);
    Ok(())
}

pub(super) fn hex(bytes: [u8; 32]) -> String {
    bytes.iter().map(|byte| format!("{byte:02x}")).collect()
}
