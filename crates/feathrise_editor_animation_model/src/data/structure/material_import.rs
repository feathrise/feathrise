//! 跨文件导入复用公共资源映射，仅在当前实例的指定图元写入。

use super::{GlbDependencies, GlbStructure, HashSet, Value, index_value, json, list, object_at, publish_node_mesh, push, visit_material_textures};
use crate::data::{ContentItem, ContentKind, MaterialSlot, TextureSlot};
use std::{path::Path, sync::atomic::{AtomicBool, Ordering}};

impl TextureSlot {
    /// 目标材质留在原文件，仅核对写入的槽。未知私有字段由依赖检查触发副本，原值照留。
    fn info<'a>(self, material: &'a mut Value, json: &Value) -> Result<&'a mut Value, String> {
        let invalid = "所选图元的纹理槽格式无效";
        let key = match self {
            Self::BaseColor => "baseColorTexture",
            Self::MetallicRoughness => "metallicRoughnessTexture",
            Self::Normal => "normalTexture",
            Self::Occlusion => "occlusionTexture",
            Self::Emissive => "emissiveTexture",
        };
        let mut fields = material.as_object_mut().ok_or(invalid)?;
        if matches!(self, Self::BaseColor | Self::MetallicRoughness) {
            fields = fields.entry("pbrMetallicRoughness").or_insert_with(|| json!({}))
                .as_object_mut().ok_or(invalid)?;
        }
        if let Some(info) = fields.get(key) {
            let index = index_value(info.get("index").ok_or(invalid)?)?;
            object_at(json, "textures", index)?;
        }
        Ok(fields.entry(key).or_insert_with(|| json!({})))
    }

    /// 节点烘焙固定输出基础色，maps 依次是粗糙度、金属度、发光。保留未受影响的配方和其他 extras。
    fn detach_baked_output(self, material: &mut Value) -> bool {
        let Some(extras) = material.get_mut("extras").and_then(Value::as_object_mut) else { return false };
        let Some(graph) = extras.get("feathriseMaterialNodes") else { return false };
        let maps = &graph["maps"];
        let replaced = match self {
            Self::BaseColor => true,
            Self::MetallicRoughness => maps[0].is_u64() || maps[1].is_u64(),
            Self::Emissive => maps[2].is_u64(),
            Self::Normal | Self::Occlusion => false,
        };
        if replaced { extras.remove("feathriseMaterialNodes"); }
        replaced
    }
}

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
        self.import_slot(slot, asset_root, cancel, |target, primitive, _, _| {
            let material = object_at(&source.json, "materials", item.id)?;
            // 共享同一张贴图的槽也能声明不同的坐标集，按真实 textureInfo 逐一检查。
            let required = target.requires_texture_transform()? || source.requires_texture_transform()?;
            let mut checked = HashSet::new();
            visit_material_textures(material, |field, _| {
                let info = material.pointer(field.strip_suffix("/index").unwrap_or(field))
                    .ok_or("材质纹理引用无效")?;
                target.check_texture_uv(primitive, info, required, &mut checked, cancel)
            })?;
            target.copy_resource_from(source, item, asset_root, cancel)
        })
    }

    /// 与整套材质共用一次文档编辑。只改 TextureInfo.index，不能通过画笔写回重置颜色因子。
    pub fn import_texture_slot(
        &mut self,
        source: &Self,
        item: ContentItem,
        slot: MaterialSlot,
        channel: TextureSlot,
        asset_root: &Path,
        cancel: &AtomicBool,
    ) -> Result<(), String> {
        if item.kind != ContentKind::Texture {
            return Err("请只拖入一项纹理".into());
        }
        self.import_slot(slot, asset_root, cancel, |target, primitive, shared, deps| {
            let old = primitive.get("material").map(index_value).transpose()?;
            let mut material = match old {
                Some(id) => object_at(&target.json, "materials", id)?.clone(),
                None => json!({}),
            };
            let detached = channel.detach_baked_output(&mut material);
            let info = channel.info(&mut material, &target.json)?;
            // 单槽只带入纹理，坐标、变换和必需扩展均沿用目标材质所在文档。
            target.check_texture_uv(primitive, info, target.requires_texture_transform()?, &mut HashSet::new(), cancel)?;

            let exclusive = if let Some(id) = old {
                target.can_edit_material(id, shared || detached, deps)?
            } else { false };
            info["index"] = Value::from(target.copy_resource_from(source, item, asset_root, cancel)?);
            if let Some(id) = old.filter(|_| exclusive) {
                target.json["materials"][id] = material;
                Ok(id)
            } else {
                let id = list(&target.json, "materials")?.len();
                push(&mut target.json, "materials", material);
                Ok(id)
            }
        })
    }

    /// 变体、未挂接网格和私有引用都可能要求隔离。动画指针随材质号驱动属性，
    /// 不是另一份几何使用者。独占时保留编号，必须分离时不能把动画静默留在旧材质上。
    fn can_edit_material(&self, id: usize, must_copy: bool, deps: &GlbDependencies) -> Result<bool, String> {
        let users = &deps.get("materials", id).ok_or("材质纹理引用无效")?.users;
        let bindings = users.iter().filter(|u| u.owner.kind != "animations").count();
        let exclusive = !must_copy && bindings == 1 && self.check_resource_root().is_ok()
            && deps.issues.iter().all(|issue| issue.missing.is_some());
        if !exclusive && bindings < users.len() {
            return Err(format!("materials[{id}] 由动画指针驱动，无法保留动画并分离材质，已取消纹理替换"));
        }
        Ok(exclusive)
    }

    /// 两个文件的序号相同也必须先重映射。仅在后台私有候选上同时发布资源、图元与实例引用。
    fn import_slot(
        &mut self,
        slot: MaterialSlot,
        asset_root: &Path,
        cancel: &AtomicBool,
        import: impl FnOnce(&mut Self, &Value, bool, &GlbDependencies) -> Result<usize, String>,
    ) -> Result<(), String> {
        if cancel.load(Ordering::Relaxed) {
            return Err("已取消材质导入".into());
        }
        let index = self.node(slot.node)?.mesh.ok_or("所选对象没有网格")?;
        let mut mesh = object_at(&self.json, "meshes", index)?.clone();
        let primitive = object_at(&mesh, "primitives", slot.primitive)?;
        let shared = self.mesh_is_shared(index)?;
        // 只收集一次原引用。整材质、空槽和单槽副本都可能补齐旧文件中的缺号。
        let deps = self.resource_dependencies_in(Some(asset_root), cancel)?;
        let imported = import(self, primitive, shared, &deps)?;
        if cancel.load(Ordering::Relaxed) {
            return Err("已取消材质导入".into());
        }
        slot.write(&mut mesh, Some(imported))?;
        publish_node_mesh(&mut self.json, slot.node, index, mesh, shared)?;
        for issue in &deps.issues {
            if cancel.load(Ordering::Relaxed) { return Err("已取消材质导入".into()); }
            if let Some(id) = issue.missing && id.index < list(&self.json, id.kind)?.len() {
                return Err(format!("导入会使原来的越界引用生效，已取消。{}", issue.reason));
            }
        }
        Ok(())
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
