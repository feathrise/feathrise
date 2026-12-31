//! 仅在发布独立模型时复用已腾空的位置区间。编辑历史和冻结的 BIN 始终只读。

use super::{GlbStructure, index_field, index_value, list, same_layout};
use crate::data::{reader::{BIN_CHUNK, JSON_CHUNK}, structure::extensions, writer::encode_parts};
use serde_json::json;
use std::sync::atomic::AtomicBool;

impl GlbStructure {
    /// 连续重开并挪动顶点不应每次都多存一份 POSITION。无法证明独占时保留正常追加结果。
    pub fn encode_position_update(&self, cancel: &AtomicBool) -> Result<Vec<u8>, String> {
        match self.compact_positions(cancel)? {
            Some(bytes) => Ok(bytes),
            None => self.encode_checked(Some(cancel)),
        }
    }

    fn compact_positions(&self, cancel: &AtomicBool) -> Result<Option<Vec<u8>>, String> {
        let Some(start) = self.geometry.first().map(|block| &block.slot) else { return Ok(None); };
        let first = start.accessor;
        let count = self.geometry.len();
        if list(&self.json, "accessors")?.len() != first + count
            || list(&self.json, "bufferViews")?.len() != start.view + count
            || self.chunks.len() != 2 || self.chunks[0].kind != JSON_CHUNK || self.chunks[1].kind != BIN_CHUNK
            || self.json.get("extensionsUsed").is_some() || self.json.get("extensionsRequired").is_some()
            || extensions::check_cleanup_fields(&self.json, |kind, value| {
                // 外部扩展、场景摘要或不透明的附加字段可能依赖旧编号或字节，不能猜测。
                if value.get("extensions").is_some() || value.get("extras").is_some_and(|extra|
                    kind != Some("meshes") || !extra.as_object().is_some_and(|fields|
                        fields.keys().all(|key| matches!(key.as_str(), "feathriseTopology" | "targetNames"))))
                { return Err("保留原始位置区间".into()); }
                Ok(())
            }).is_err()
        {
            return Ok(None);
        }
        let mut slots = Vec::with_capacity(count);
        let mut patches = Vec::with_capacity(count);
        let mut draft = self.json.clone();
        for (i, block) in self.geometry.iter().enumerate() {
            let slot = &block.slot;
            let Some(old) = slot.previous.filter(|&old| old < first) else { return Ok(None); };
            let before = &self.json["accessors"][old];
            let Some(view) = before["bufferView"].as_u64().and_then(|v| usize::try_from(v).ok()) else { return Ok(None); };
            let layout = &self.json["bufferViews"][view];
            let mut after = self.json["accessors"][slot.accessor].clone();
            after["bufferView"] = json!(view);
            if slot.accessor != first + i || slot.view != start.view + i || view >= start.view
                || before["componentType"] != 5126 || before["type"] != "VEC3" || !same_layout(before, &after)
                || layout["buffer"] != 0 || layout.get("byteStride").is_some()
                || index_field(layout, "byteLength")? != block.bytes.len()
                || index_field(before, "count")?.checked_mul(12) != Some(block.bytes.len())
            {
                return Ok(None);
            }
            let offset = layout.get("byteOffset").map(index_value).transpose()?.unwrap_or(0);
            if offset.checked_add(block.bytes.len()).is_none_or(|end| end > self.binary.len()) { return Ok(None); }
            slots.push((old, view));
            patches.push((offset, block.bytes.as_ref()));
            draft["accessors"][old] = after;
        }
        if !self.detached_position_views(&slots, first, cancel)? { return Ok(None); }
        // 只收回本批新建的 POSITION 尾项，不移动其他任何资源的下标。
        let mut seen = vec![false; count];
        for mesh in draft["meshes"].as_array_mut().ok_or("缺少网格")? {
            for part in mesh["primitives"].as_array_mut().ok_or("缺少图元")? {
                let Some(position) = part["attributes"].get_mut("POSITION") else { continue; };
                if let Some(i) = index_value(position)?.checked_sub(first) {
                    let Some(&(old, _)) = slots.get(i) else { return Ok(None); };
                    *position = json!(old);
                    seen[i] = true;
                }
            }
        }
        if seen.contains(&false) { return Ok(None); }
        draft["accessors"].as_array_mut().unwrap().truncate(first);
        draft["bufferViews"].as_array_mut().unwrap().truncate(start.view);
        draft["buffers"][0]["byteLength"] = json!(self.binary.len());
        // 直接交给统一写出器拼接，避免为贴图和动画再复制一整份 BIN。
        patches.sort_unstable_by_key(|&(offset, _)| offset);
        let mut parts = Vec::with_capacity(2 * count + 1);
        let mut cursor = 0;
        for (offset, bytes) in patches {
            parts.extend([&self.binary[cursor..offset], bytes]);
            cursor = offset + bytes.len();
        }
        parts.push(&self.binary[cursor..]);
        encode_parts(&self.chunks, &draft, parts.into_iter(), Some(cancel)).map(Some)
    }
}
