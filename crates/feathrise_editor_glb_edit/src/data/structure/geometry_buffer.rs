//! 内存几何沿用文件中的访问器和绝对偏移。每个新属性单独持有字节，历史共享未变的块。
//! 只在本进程分配的同一个槽上允许换值。磁盘读取没有这些凭据，不能覆盖来源数据。

#[path = "geometry_publish.rs"]
mod publish;

use super::{GlbStructure, index_field, index_value, list, mesh::modifiers};
use crate::data::writer::AppendBuffer;
use bevy::gltf::gltf;
use serde_json::{Value, json};
use std::{
    collections::HashMap,
    ops::Range,
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
};

#[derive(Clone, Debug)]
pub(super) struct GeometryBlock {
    slot: Arc<Slot>,
    bytes: Arc<[u8]>,
}

#[derive(Debug)]
struct Slot {
    node: usize,
    mesh: usize,
    accessor: usize,
    previous: Option<usize>,
    view: usize,
    offset: usize,
}

impl GlbStructure {
    fn geometry_bytes(&self) -> impl Iterator<Item = &[u8]> + Clone {
        // 原始 BIN 可能以未对齐的压缩流结束。首个浮点属性仍须 4 字节对齐。
        let padding = (4 - self.binary.len() % 4) % 4;
        (padding > 0 && !self.geometry.is_empty())
            .then_some(&[0u8; 3][..padding])
            .into_iter()
            .chain(self.geometry.iter().map(|block| block.bytes.as_ref()))
    }

    pub(in crate::data) fn binary_parts(&self) -> impl Iterator<Item = &[u8]> + Clone {
        std::iter::once(self.binary.as_ref()).chain(self.geometry_bytes())
    }

    pub(in crate::data) fn binary_len(&self) -> usize {
        self.geometry.last().map_or(self.binary.len(), |block| block.slot.offset + block.bytes.len())
    }

    pub(in crate::data) fn buffer_len(&self, index: usize) -> Result<usize, String> {
        if index == 0 && !self.geometry.is_empty() {
            return Ok(self.binary_len());
        }
        Ok(self.base_buffer(index)?.len())
    }

    pub(super) fn geometry_heap_bytes(&self) -> usize {
        if self.geometry.is_empty() {
            return self.binary.len();
        }
        self.binary_len() - self.binary.len() + self.geometry.len() * (size_of::<GeometryBlock>() + size_of::<Slot>())
    }

    pub(in crate::data) fn complete_binary(&self) -> Arc<[u8]> {
        if self.geometry.is_empty() {
            return self.binary.clone();
        }
        let mut bytes = Vec::with_capacity(self.binary_len());
        for part in self.binary_parts() {
            bytes.extend_from_slice(part);
        }
        bytes.into()
    }

    /// 一个 bufferView 始终完整地属于原缓冲或一个属性块，不允许跨块拼出损坏的视图。
    pub(super) fn buffer_range(&self, index: usize, range: Range<usize>) -> Result<&[u8], String> {
        if range.start > range.end {
            return Err("缓冲视图范围无效".into());
        }
        let data = if index == 0 && range.start >= self.binary.len() && !self.geometry.is_empty() {
            let end = self.geometry.partition_point(|block| block.slot.offset <= range.start);
            let block = end.checked_sub(1).map(|i| &self.geometry[i]).ok_or("缓冲视图引用了填充字节")?;
            block.bytes.get(range.start - block.slot.offset..range.end - block.slot.offset)
        } else {
            self.base_buffer(index)?.get(range)
        };
        data.ok_or_else(|| "缓冲视图超出冻结数据".into())
    }

    /// 调权和关节核对需要完整节点与蒙皮目录，不必为只读检查编码和解析整个 GLB。
    pub fn geometry_document(&self) -> Result<(gltf::Document, Vec<Arc<[u8]>>), String> {
        let root = serde_json::from_value(self.json.clone()).map_err(|error| format!("无效的 GLB 目录：{error}"))?;
        self.geometry_reader(root)
    }

    /// 完整目录和显示用的单网格目录共用同一读取器。只调整私有目录，保留原始文件的偏移。
    pub fn geometry_reader(&self, root: gltf::json::Root) -> Result<(gltf::Document, Vec<Arc<[u8]>>), String> {
        self.geometry_reader_with_views(root, Some)
    }

    /// 选区只投影引用的视图。未选草稿块没有对应编号，其余仍须核对原偏移和长度。
    pub(super) fn geometry_reader_with_views(&self, mut root: gltf::json::Root, view_index: impl Fn(usize) -> Option<usize>)
        -> Result<(gltf::Document, Vec<Arc<[u8]>>), String> {
        // gltf 1.4 的 POSITION 范围校验会直接下标访问，先排除损坏的引用。
        for primitive in root.meshes.iter().flat_map(|mesh| &mesh.primitives) {
            if primitive.attributes.values().any(|index| index.value() >= root.accessors.len()) {
                return Err("图元引用了不存在的访问器".into());
            }
        }
        let mut buffers = self.base_buffers()?;
        for block in &self.geometry {
            let Some(index) = view_index(block.slot.view) else { continue; };
            let view = root.buffer_views.get_mut(index).ok_or("缺少草稿缓冲视图")?;
            if view.buffer.value() != 0
                || view.byte_offset.map(|v| v.0).unwrap_or(0) != block.slot.offset as u64
                || view.byte_length.0 != block.bytes.len() as u64
            {
                return Err("网格草稿的缓冲视图已经变化".into());
            }
            view.buffer = gltf::json::Index::new(u32::try_from(buffers.len()).map_err(|_| "预览缓冲编号溢出")?);
            view.byte_offset = None;
            buffers.push(block.bytes.clone());
        }
        root.buffers = buffers
            .iter()
            .map(|data| gltf::json::Buffer {
                byte_length: data.len().into(),
                uri: None,
                extensions: None,
                name: None,
                extras: None,
            })
            .collect();
        let document = gltf::Document::from_json(root).map_err(|error| format!("图元引用无效：{error}"))?;
        Ok((document, buffers))
    }

    /// 拓扑、材质或动画事务可能把已有块并入连续前缀，按实际范围核对，不要求内存布局一致。
    pub(super) fn binary_preserved_by(&self, next: &Self) -> bool {
        (Arc::ptr_eq(&self.binary, &next.binary) || next.binary.starts_with(&self.binary))
            && self.geometry.iter().all(|block| {
                let start = block.slot.offset;
                next.buffer_range(0, start..start + block.bytes.len()).is_ok_and(|bytes| bytes == &*block.bytes)
            })
    }

    /// 换值只承认同一内存槽、同一节点的等长属性。其余访问器和文件原始前缀必须保持。
    pub(super) fn geometry_preserved_by(&self, next: &Self, node: usize) -> Result<bool, String> {
        let old = list(&self.json, "accessors")?;
        let new = list(&next.json, "accessors")?;
        if old.len() > new.len() {
            return Ok(false);
        }
        if self.geometry.is_empty() || next.geometry.is_empty() || !Arc::ptr_eq(&self.binary, &next.binary) {
            return Ok(new.starts_with(old) && self.binary_preserved_by(next));
        }
        let first = self.geometry[0].slot.accessor;
        if next.geometry.len() < self.geometry.len()
            || first.checked_add(self.geometry.len()) != Some(old.len())
            || new[..first] != old[..first]
        {
            return Ok(false);
        }
        let mesh = index_field(&next.json["nodes"][node], "mesh")?;
        for (i, (before, after)) in self.geometry.iter().zip(&next.geometry).enumerate() {
            let slot = &before.slot;
            if slot.accessor != first + i || !Arc::ptr_eq(slot, &after.slot) || before.bytes.len() != after.bytes.len()
            {
                return Ok(false);
            }
            let (a, b) = (&old[slot.accessor], &new[slot.accessor]);
            if Arc::ptr_eq(&before.bytes, &after.bytes) {
                if a != b {
                    return Ok(false);
                }
            } else if slot.node != node || slot.mesh != mesh || !same_layout(a, b) {
                return Ok(false);
            }
        }
        Ok(true)
    }

    /// 沿用统一的属性编码器。写完再解析本次新增的视图，验证通过后才整体发布。
    pub(super) fn adopt_positions(
        &mut self,
        mut draft: Value,
        output: AppendBuffer,
        node: usize,
        meshes: &[usize],
        cancel: Option<&AtomicBool>,
    ) -> Result<(), String> {
        if self.json.pointer("/buffers/0/uri").is_some() {
            // 首缓冲是外链时，继续把本次改动作为一个独立的 data URI，不能改写外部资源。
            return self.adopt_output(draft, output);
        }
        let first = list(&self.json, "accessors")?.len();
        let first_view = list(&self.json, "bufferViews")?.len();
        let accessors = draft["accessors"].as_array_mut().ok_or("缺少顶点访问器")?.split_off(first);
        let views = draft["bufferViews"].as_array_mut().ok_or("缺少顶点视图")?.split_off(first_view);
        if views.len() != accessors.len() {
            return Err("本次属性和缓冲视图数量不一致".into());
        }
        let mut blocks = self.geometry.clone();
        let mut offset = self.binary_len().next_multiple_of(4);
        let mut slots = Vec::with_capacity(accessors.len());
        let owners = replacements(&self.json, &draft, meshes, first, accessors.len())?;
        for (i, (mut accessor, mut view)) in accessors.into_iter().zip(views).enumerate() {
            if cancel.is_some_and(|flag| flag.load(Ordering::Acquire)) {
                return Err("网格候选已取消".into());
            }
            #[cfg(test)]
            crate::data::writer::cancel_during_geometry_write();
            let start = index_field(&view, "byteOffset")?;
            let size = index_field(&view, "byteLength")?;
            let bytes =
                output.bytes.get(start..start.checked_add(size).ok_or("属性偏移溢出")?).ok_or("属性超出临时缓冲")?;
            if index_field(&accessor, "bufferView")? != first_view + i
                || index_field(&view, "buffer")? != 0
                || !size.is_multiple_of(4)
                || size == 0
            {
                return Err("本次顶点属性布局无效".into());
            }
            let Owner { mesh, previous } = owners[i].ok_or("本次新增属性没有对应网格")?;
            if let Some(old) = previous
                && let Some(base) = self.geometry.first()
                && let Some(block) = old.checked_sub(base.slot.accessor).and_then(|slot| blocks.get_mut(slot))
                && block.slot.accessor == old
                && block.slot.mesh == mesh
                && block.slot.node == node
                && block.bytes.len() == size
            {
                accessor["bufferView"] = json!(block.slot.view);
                view["byteOffset"] = json!(block.slot.offset);
                if view == self.json["bufferViews"][block.slot.view]
                    && same_layout(&self.json["accessors"][old], &accessor)
                {
                    block.bytes = bytes.into();
                    draft["accessors"][old] = accessor;
                    slots.push(old);
                    continue;
                }
            }
            let id = list(&draft, "accessors")?.len();
            let view_id = list(&draft, "bufferViews")?.len();
            view["byteOffset"] = json!(offset);
            accessor["bufferView"] = json!(view_id);
            let slot = Arc::new(Slot { node, mesh, accessor: id, previous, view: view_id, offset });
            blocks.push(GeometryBlock { slot, bytes: bytes.into() });
            super::push(&mut draft, "bufferViews", view);
            super::push(&mut draft, "accessors", accessor);
            slots.push(id);
            offset =
                offset.checked_add(size).filter(|&value| u32::try_from(value).is_ok()).ok_or("GLB 缓冲超过 4 GiB")?;
        }
        if slots.iter().enumerate().any(|(i, &slot)| slot != first + i) {
            for &mesh in meshes {
                for primitive in draft["meshes"][mesh]["primitives"].as_array_mut().ok_or("缺少图元")? {
                    remap(&mut primitive["attributes"], first, &slots)?;
                    if let Some(targets) = primitive.get_mut("targets").and_then(Value::as_array_mut) {
                        for group in targets {
                            remap(group, first, &slots)?;
                        }
                    }
                }
            }
        }
        if cancel.is_some_and(|flag| flag.load(Ordering::Acquire)) {
            return Err("网格候选已取消".into());
        }
        draft["buffers"][0]["byteLength"] = json!(offset);
        self.geometry = blocks;
        self.json = draft;
        Ok(())
    }
}

#[derive(Clone, Copy)]
struct Owner {
    mesh: usize,
    previous: Option<usize>,
}

/// 同一访问器可能由多个图元共用，只有全部引用改为同一个新值才能复用。
fn replacements(
    before: &Value,
    after: &Value,
    meshes: &[usize],
    first: usize,
    count: usize,
) -> Result<Vec<Option<Owner>>, String> {
    let mut owners = vec![None; count];
    for &mesh in meshes {
        let previous = &before["meshes"][mesh];
        let mut changed = HashMap::new();
        for (part, primitive) in list(&after["meshes"][mesh], "primitives")?.iter().enumerate() {
            let old = &previous["primitives"][part];
            let groups = std::iter::once((&old["attributes"], &primitive["attributes"]))
                .chain(list(primitive, "targets")?.iter().enumerate().map(|(i, value)| (&old["targets"][i], value)));
            for (a, b) in groups {
                for (name, value) in b.as_object().ok_or("图元属性无效")? {
                    let destination = index_value(value)?;
                    if let Some(i) = destination.checked_sub(first) {
                        *owners.get_mut(i).ok_or("属性编号超出本次候选")? = Some(Owner { mesh, previous: None });
                    }
                    if let Some(source) = a.get(name).map(index_value).transpose()? {
                        changed
                            .entry(source)
                            .and_modify(|id| {
                                if *id != destination {
                                    *id = source;
                                }
                            })
                            .or_insert(destination);
                    }
                }
            }
        }
        // 隐藏的修改器基网格和求值缓存都可能持有旧访问器。
        if previous["extras"].get(modifiers::KEY).is_none() {
            for (old, new) in changed {
                if new >= first {
                    owners[new - first] = Some(Owner { mesh, previous: Some(old) });
                }
            }
        }
    }
    Ok(owners)
}

fn remap(group: &mut Value, first: usize, slots: &[usize]) -> Result<(), String> {
    for index in group.as_object_mut().ok_or("图元属性无效")?.values_mut() {
        if let Some(i) = index_value(index)?.checked_sub(first) {
            *index = json!(slots.get(i).ok_or("属性编号超出本次候选")?);
        }
    }
    Ok(())
}

fn same_layout(old: &Value, new: &Value) -> bool {
    let (Some(a), Some(b)) = (old.as_object(), new.as_object()) else {
        return false;
    };
    a.len() == b.len()
        && a.iter()
            .all(|(key, value)| b.get(key).is_some_and(|new| matches!(key.as_str(), "min" | "max") || new == value))
}
