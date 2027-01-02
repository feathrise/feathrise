//! 场景移动、标签复制、服装和所选另存共用一次来源索引映射。只在完整候选上改编号和追加缓冲。

use super::super::{reader::read_accessor, writer::append_accessor_cancellable};
use super::*;
use crate::data::{ContentItem, ContentKind};
use std::{
    collections::{BTreeSet, HashMap},
    path::Path,
    sync::atomic::{AtomicBool, Ordering},
};

mod cleanup;
mod dependencies;
mod garment;
mod nodes;
mod references;
mod selection;
pub use cleanup::{GlbCleanupItem, GlbCleanupPreview};
pub use dependencies::{GlbDependencies, GlbDependency, GlbDependencyIssue, GlbResourceId, GlbResourceUse};
pub use references::{visit_material_textures, visit_texture_images};
pub(in crate::data) use references::check_transfer_metadata;
pub(super) use references::{animation_pointer, transfer_rule};
pub(super) use nodes::collect_subtrees;
use references::References;

pub(super) fn active(cancel: &AtomicBool) -> Result<(), String> {
    if cancel.load(Ordering::Acquire) { Err("GLB 资源操作已取消".into()) } else { Ok(()) }
}

/// 清理资源和蒙皮重分片共用根 extras 的引用检查。场景外层目录仅按名称关联，
/// 不含 GLB 序号。只接受约定的两种字符串结构，不能按字段前缀放行私有引用。
pub(super) fn check_root_extra(json: &Value, key: &str, value: &Value) -> Result<(), String> {
    match key {
        crate::data::bone_collections::KEY => GlbStructure::check_bone_collection_indices(json)?,
        "feathriseRig" => { crate::data::RigDefinition::decode(json)?; }
        "feathrise_object_folders" if value.as_array().is_some_and(|v| v.iter().all(Value::is_string)) => {}
        "feathrise_object_folder_parents" if value.as_object().is_some_and(|v| v.values().all(Value::is_string)) => {}
        _ => return Err(format!("无法核对 GLB 根 /extras/{key} 的资源引用")),
    }
    Ok(())
}

impl GlbStructure {
    fn private_chunks(&self) -> impl Iterator<Item = (usize, &Chunk)> {
        self.chunks.iter().enumerate().filter(|(_, c)| !matches!(c.kind, JSON_CHUNK | BIN_CHUNK))
    }

    fn check_transfer_chunks(&self) -> Result<(), String> {
        if self.private_chunks().next().is_some() {
            return Err("该 GLB 含有未支持的私有数据块，无法安全重排所选资源".into());
        }
        Ok(())
    }

    /// 只解析所选资源的依赖。槽位替换在调用方同一笔文档编辑里完成，失败时丢弃整份草稿。
    pub fn copy_resource_from(
        &mut self, source: &Self, item: ContentItem, asset_root: &Path, cancel: &AtomicBool,
    ) -> Result<usize, String> {
        if !matches!(item.kind, ContentKind::Material | ContentKind::Texture) {
            return Err("请选择一项材质或纹理".into());
        }
        source.check_transfer_chunks()?;
        self.append_from(source, Some(asset_root), cancel, |copier, _| copier.copy(item.kind.key(), item.id))
    }

    fn append_from<T>(
        &mut self, source: &Self, root: Option<&Path>, cancel: &AtomicBool,
        edit: impl FnOnce(&mut Copier<'_>, &Self) -> Result<T, String>,
    ) -> Result<T, String> {
        active(cancel)?;
        let mut draft = self.json.clone();
        let mut output = AppendBuffer::from_structure(self, &draft, Some(cancel))?;
        let mut copier = Copier::new(source, &mut draft, &mut output.bytes, root, cancel);
        let result = edit(&mut copier, self)?;
        copier.publish_extensions()?;
        active(cancel)?;
        self.adopt_output(draft, output)?;
        Ok(result)
    }

    /// 外链只信任打开文件时冻结的规范路径和字节。检查图片、BIN 和动画补偿读取使用同一规则。
    fn checked_external(&self, uri: &str, root: Option<&Path>) -> Result<&[u8], String> {
        let (bytes, path) = crate::data::external::frozen_resource(&self.external, uri)
            .map_err(|e| format!("{e}，请先把资源嵌入来源 GLB"))?;
        // 无工程上下文的旧内存移动只消费已冻结的快照；工程入口和选择导出均传入受检根。
        if let Some(root) = root && !path.starts_with(root) && !root.canonicalize().is_ok_and(|root| path.starts_with(root)) {
            return Err(format!("外部资源超出当前工程资产根：{uri}"));
        }
        Ok(bytes)
    }

    /// 反查时由 buffers 自身核对外链。大量视图可以共享同一 BIN，范围检查只读已有快照。
    fn view_bytes(&self, view: &Value) -> Result<(usize, &[u8]), String> {
        let index = index_field(view, "buffer")?;
        let buffer = object_at(&self.json, "buffers", index)?;
        let offset = view.get("byteOffset").map(index_value).transpose()?.unwrap_or(0);
        let length = index_field(view, "byteLength")?;
        let end = offset.checked_add(length).ok_or("GLB BufferView 大小溢出")?;
        if length == 0 || end > index_field(buffer, "byteLength")? {
            return Err(format!("范围 {offset}..{end} 超出 buffers[{index}] 的有效字节"));
        }
        Ok((offset, self.buffer_range(index, offset..end)?))
    }
}

struct Copier<'a> {
    source: &'a GlbStructure,
    draft: &'a mut Value,
    output: &'a mut Vec<u8>,
    indices: HashMap<GlbResourceId, usize>,
    extensions: BTreeSet<String>,
    external_root: Option<&'a Path>,
    cancel: &'a AtomicBool,
    animation_buffers: Option<Vec<Arc<[u8]>>>,
    checked_buffers: HashSet<usize>,
}

impl<'a> Copier<'a> {
    fn new(source: &'a GlbStructure, draft: &'a mut Value, output: &'a mut Vec<u8>,
        external_root: Option<&'a Path>, cancel: &'a AtomicBool) -> Self {
        Self { source, draft, output, indices: HashMap::new(), extensions: BTreeSet::new(),
            external_root, cancel, animation_buffers: None, checked_buffers: HashSet::new() }
    }

    fn checked_view(&mut self, view: &Value) -> Result<(usize, &'a [u8]), String> {
        references::plain(view)?;
        let index = index_field(view, "buffer")?;
        if self.checked_buffers.insert(index) {
            let buffer = object_at(&self.source.json, "buffers", index)?;
            references::plain(buffer).map_err(|e| format!("buffers[{index}] {e}"))?;
            if let Some(uri) = buffer.get("uri") {
                let uri = uri.as_str().ok_or("缓冲 URI 无效")?;
                if !uri.starts_with("data:") { self.source.checked_external(uri, self.external_root)?; }
            }
        }
        self.source.view_bytes(view)
    }

    fn copy(&mut self, kind: &'static str, index: usize) -> Result<usize, String> {
        active(self.cancel)?;
        let id = GlbResourceId { kind, index };
        if let Some(&copied) = self.indices.get(&id) { return Ok(copied); }
        let mut value = object_at(&self.source.json, kind, index)?.clone();
        self.remap_asset(kind, &mut value).map_err(|e| format!("{kind}[{index}] {e}"))?;
        if kind == "accessors" {
            self.source.validate_transfer_accessor(index, self.cancel).map_err(|e| format!("accessors[{index}] {e}"))?;
        }
        let next = list(self.draft, kind)?.len();
        push(self.draft, kind, value);
        self.indices.insert(id, next);
        Ok(next)
    }

    fn remap_asset(&mut self, kind: &'static str, value: &mut Value) -> Result<(), String> {
        if kind == "meshes" {
            if declares(&self.source.json, "extensionsUsed", "KHR_mesh_quantization")? {
                self.extensions.insert("KHR_mesh_quantization".into());
            }
            // 显示基础网格时可舍弃求值缓存；隐藏的基础网格必须和可见图元一起重排。
            if let Some(recipe) = value.get_mut("extras").and_then(|v| v.get_mut(mesh::modifiers::KEY)) {
                let recipe = recipe.as_object_mut().ok_or("修改器配方无效")?;
                if !recipe.contains_key("base") && recipe.remove("result").is_some() {
                    recipe.remove("hash");
                    recipe.remove("weights");
                }
            }
        }
        let refs = References::read(kind, value, None, self.cancel)?;
        if let Some(error) = refs.issues.into_iter().next() { return Err(error); }
        self.extensions.extend(refs.extensions);
        if kind == "bufferViews" {
            let (offset, bytes) = self.checked_view(value)?;
            // 保留原四字节余数，交错访问器相对偏移在追加后仍对齐。
            let start = self.append_bytes(bytes, offset % 4)?;
            value["buffer"] = json!(0);
            value["byteOffset"] = json!(start);
        } else {
            for (field, id) in refs.fields {
                let mapped = self.copy(id.kind, id.index).map_err(|e| format!("{field} → {e}"))?;
                *value.pointer_mut(&field).ok_or_else(|| format!("引用位置 {field} 已变化"))? = json!(mapped);
            }
        }
        if kind == "images" && let Some(uri) = value.get("uri").and_then(Value::as_str)
            && !uri.starts_with("data:") {
            let bytes = self.source.checked_external(uri, self.external_root)?;
            let mime = value.get("mimeType").map(|mime| mime.as_str().filter(|m| m.starts_with("image/"))
                .ok_or("图片媒体类型无效")).transpose()?
                .or_else(|| crate::data::external::image_mime(uri, bytes)).ok_or("无法识别外部图片类型")?.to_owned();
            let start = self.append_bytes(bytes, 0)?;
            let view = list(self.draft, "bufferViews")?.len();
            push(self.draft, "bufferViews", json!({"buffer":0,"byteOffset":start,"byteLength":bytes.len()}));
            value.as_object_mut().ok_or("图像定义无效")?.remove("uri");
            value["bufferView"] = json!(view);
            value["mimeType"] = json!(mime);
        }
        Ok(())
    }

    fn append_bytes(&mut self, bytes: &[u8], remainder: usize) -> Result<usize, String> {
        let padding = (remainder + 4 - self.output.len() % 4) % 4;
        let start = self.output.len().checked_add(padding).ok_or("GLB 缓冲偏移溢出")?;
        start.checked_add(bytes.len()).and_then(|n| u32::try_from(n).ok()).ok_or("追加资源后 GLB 缓冲超过 4 GiB")?;
        self.output.try_reserve(padding + bytes.len()).map_err(|_| "无法为跨 GLB 资源分配缓冲")?;
        self.output.resize(start, 0);
        for chunk in bytes.chunks(1024 * 1024) {
            active(self.cancel)?;
            self.output.extend_from_slice(chunk);
        }
        Ok(start)
    }

    fn remap_field(&mut self, value: &mut Value, field: &str, kind: &'static str) -> Result<(), String> {
        if let Some(slot) = value.get_mut(field) {
            let index = index_value(slot).map_err(|e| format!("{field} {e}"))?;
            *slot = json!(self.copy(kind, index).map_err(|e| format!("{field} → {e}"))?);
        }
        Ok(())
    }

    fn publish_extensions(&mut self) -> Result<(), String> {
        for name in &self.extensions {
            if !declares(self.draft, "extensionsUsed", name)? {
                push(self.draft, "extensionsUsed", json!(name));
            }
            if declares(&self.source.json, "extensionsRequired", name)?
                && !declares(self.draft, "extensionsRequired", name)?
            {
                push(self.draft, "extensionsRequired", json!(name));
            }
        }
        Ok(())
    }
}

fn declares(json: &Value, field: &str, name: &str) -> Result<bool, String> {
    Ok(list(json, field)?
        .iter()
        .any(|entry| entry.as_str() == Some(name)))
}
