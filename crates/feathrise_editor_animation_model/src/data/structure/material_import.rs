//! 跨文件导入复用公共资源映射，仅在当前实例的指定图元写入。

use super::{GlbStructure, HashSet, Value, index_value, list, object_at, publish_node_mesh, visit_material_textures};
use crate::data::{ContentItem, ContentKind, MaterialSlot};
use std::{path::Path, sync::atomic::{AtomicBool, Ordering}};

impl GlbStructure {
    /// 只在 edit_structure 的私有候选中调用。资源和槽同时成功后才能发布这份文档。
    pub fn import_material_slot(
        &mut self,
        source: &Self,
        item: ContentItem,
        slot: MaterialSlot,
        asset_root: &Path,
        cancel: &AtomicBool,
    ) -> Result<(), String> {
        if item.kind != ContentKind::Material {
            return Err("请只拖入一种材质".into());
        }
        if cancel.load(Ordering::Relaxed) {
            return Err("已取消材质导入".into());
        }
        let index = self.node(slot.node)?.mesh.ok_or("所选对象没有网格")?;
        let mut mesh = object_at(&self.json, "meshes", index)?.clone();
        let primitive = object_at(&mesh, "primitives", slot.primitive)?;
        let material = object_at(&source.json, "materials", item.id)?;
        // 共享同一张贴图的槽也能声明不同的坐标集，按真实 textureInfo 逐一检查。
        let required = self.requires_texture_transform()? || source.requires_texture_transform()?;
        let mut checked = HashSet::new();
        visit_material_textures(material, |field, _| {
            let info = material.pointer(field.strip_suffix("/index").unwrap_or(field))
                .ok_or("材质纹理引用无效")?;
            self.check_texture_uv(primitive, info, required, &mut checked, cancel)
        })?;
        let shared = self.mesh_is_shared(index)?;

        // 两个文件都用序号 0 并不代表同一材质。以复制后的真实索引写入，绝不覆盖目标材质表。
        let imported = self.copy_resource_from(source, item, asset_root, cancel)?;
        if cancel.load(Ordering::Relaxed) {
            return Err("已取消材质导入".into());
        }
        slot.write(&mut mesh, Some(imported))?;
        publish_node_mesh(&mut self.json, slot.node, index, mesh, shared)
    }

    fn requires_texture_transform(&self) -> Result<bool, String> {
        Ok(list(&self.json, "extensionsRequired")?.iter().any(|name| name == "KHR_texture_transform"))
    }

    fn check_texture_uv(
        &self, primitive: &Value, info: &Value, required: bool, checked: &mut HashSet<usize>, cancel: &AtomicBool,
    ) -> Result<(), String> {
        let attributes = &primitive["attributes"];
        let mut check = |set: usize| {
            let key = format!("TEXCOORD_{set}");
            let id = index_value(&attributes[&key]).map_err(|_| format!("目标图元缺少有效的 UV 坐标 {key}"))?;
            // 仍逐槽核对坐标声明，同一访问器的稀疏索引和压缩回退只验证一次。
            if !checked.insert(id) { return Ok(()); }
            let uv = object_at(&self.json, "accessors", id).map_err(|e| format!("目标图元的 UV 访问器 {key} 无效，{e}"))?;
            // 标准 UV 支持浮点和归一化无符号整数，量化扩展另允许有符号和未归一化的字节或短整数。
            let compatible = match uv["componentType"].as_u64() {
                Some(5126) => true,
                Some(5121 | 5123) if uv["normalized"] == true => true,
                Some(5120..=5123) => list(&self.json, "extensionsUsed")?.iter().any(|name| name == "KHR_mesh_quantization"),
                _ => false,
            };
            if uv["type"] != "VEC2" || !compatible {
                return Err(format!("目标图元的 UV 坐标 {key} 需要有效的 VEC2 属性"));
            }
            if let Some(position) = attributes.get("POSITION")
                && uv["count"] != object_at(&self.json, "accessors", index_value(position)?)?["count"]
            {
                return Err(format!("目标图元的 UV 坐标 {key} 数量与顶点不符"));
            }
            self.validate_vertex_accessor_cancellable(id, cancel).map_err(|e| format!("目标图元的 UV 数据 {key} 无效，{e}"))
        };
        let fallback = info.get("texCoord").map(index_value).transpose()?;
        if let Some(value) = info.pointer("/extensions/KHR_texture_transform/texCoord") {
            let set = index_value(value)?;
            check(set)?;
            // 必需扩展允许省略回退。显式基础通道仍由 Bevy 读取，Khronos 也会核对它。
            if fallback == Some(set) || required && fallback.is_none() { return Ok(()); }
        }
        check(fallback.unwrap_or(0))
    }
}
