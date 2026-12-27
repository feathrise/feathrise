//! 主动整理材质表。按与依赖检查一致的引用位置收集一次，再在独立候选中按原序重排。

use super::{GlbStructure, Value, list, transfer::{animation_pointer, primitive_materials}};

/// 记录精确写入位置，避免收集和改写各自遍历图元、变体与动画指针而产生口径差异。
fn material_slots(json: &Value) -> Result<Vec<(String, usize)>, String> {
    let mut slots = Vec::new();
    for (mesh, value) in list(json, "meshes")?.iter().enumerate() {
        for (index, primitive) in list(value, "primitives")?.iter().enumerate() {
            let prefix = format!("/meshes/{mesh}/primitives/{index}");
            primitive_materials(primitive, &prefix, |field, old| { slots.push((field, old)); Ok(()) })?;
        }
    }
    for (clip, value) in list(json, "animations")?.iter().enumerate() {
        for (index, channel) in list(value, "channels")?.iter().enumerate() {
            if let Some(id) = animation_pointer(channel)? && id.kind == "materials" {
                slots.push((format!("/animations/{clip}/channels/{index}/target/extensions/KHR_animation_pointer/pointer"), id.index));
            }
        }
    }
    Ok(slots)
}

impl GlbStructure {
    /// 只清理未被使用的材质，纹理、图片、几何与原始 BIN 均保留。无变化时不创建结构历史。
    pub fn clean_unused_materials(&mut self) -> Result<usize, String> {
        let count = list(&self.json, "materials")?.len();
        if count == 0 { return Ok(0); }
        super::extensions::check_cleanup_extensions(&self.json)?;
        let mut remap = vec![None; count];
        let slots = material_slots(&self.json)?;
        for (field, index) in &slots {
            *remap.get_mut(*index).ok_or_else(|| format!("{field} 引用了不存在的 materials[{index}]"))? = Some(*index);
        }
        let mut kept = 0;
        for index in remap.iter_mut().flatten() {
            *index = kept;
            kept += 1;
        }
        if kept == count { return Ok(0); }

        let mut next = self.clone();
        for (field, previous) in slots {
            let index = remap[previous].ok_or("材质映射缺失")?;
            if index == previous { continue; }
            let value = next.json.pointer_mut(&field).ok_or("材质引用位置已变化")?;
            *value = if let Some(pointer) = value.as_str() {
                let suffix = pointer.strip_prefix(&format!("/materials/{previous}")).ok_or("动画指针类型已变化")?;
                Value::String(format!("/materials/{index}{suffix}"))
            } else { Value::from(index) };
        }
        let materials = next.json.as_object_mut().and_then(|root| root.remove("materials"))
            .ok_or("GLB 缺少材质表")?;
        let Value::Array(materials) = materials else { return Err("GLB 材质表无效".into()); };
        if kept != 0 {
            next.json["materials"] = Value::Array(materials.into_iter().zip(remap)
                .filter_map(|(material, to)| to.map(|_| material)).collect());
        }
        // 只有原摘要仍可信时才能更新配方。不能用清理操作重新认领外部改过的网格。
        if let Some(marker) = self.scene_marker()? {
            let key = "feathrise_geometry_hash";
            if self.trusted_geometry(marker)? {
                let hash = next.geometry_hash();
                next.set_node_extra(marker, key, Some(Value::String(hash)))?;
            }
            feathrise_scene_content::verify_scene_author_geometry_preserved(&self.encode()?, &next.encode()?)?;
        }
        *self = next;
        Ok(count - kept)
    }
}
