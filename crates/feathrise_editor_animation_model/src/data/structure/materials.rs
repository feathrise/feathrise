//! 全文件材质清理。图元、变体和动画指针共用同一份稳定序号映射。

use super::{GlbStructure, Value, index_value, list};

fn items<'a>(value: &'a mut Value, key: &str) -> Result<&'a mut [Value], String> {
    let Some(items) = value.get_mut(key) else { return Ok(&mut []); };
    items.as_array_mut().map(Vec::as_mut_slice).ok_or_else(|| format!("GLB {key} 不是数组"))
}

/// 首次只标记使用中的材质，第二次按原序重排。两遍必须覆盖完全相同的引用位置。
fn map_slots(json: &mut Value, mut map: impl FnMut(usize) -> Result<usize, String>) -> Result<(), String> {
    let mut slot = |value: &mut Value| -> Result<(), String> {
        let old = index_value(value)?;
        let new = map(old)?;
        if old != new { *value = Value::from(new); }
        Ok(())
    };
    // 即使网格未被当前场景、默认场景或任何节点引用，也保留它实际使用的材质。
    for mesh in items(json, "meshes")? {
        for primitive in items(mesh, "primitives")? {
            if let Some(value) = primitive.get_mut("material") { slot(value)?; }
            if let Some(variants) = primitive.pointer_mut("/extensions/KHR_materials_variants") {
                if variants.get("mappings").is_none() { return Err("材质变体缺少映射".into()); }
                for mapping in items(variants, "mappings")? {
                    slot(mapping.get_mut("material").ok_or("材质变体缺少材质")?)?;
                }
            }
        }
    }
    // Feathrise 材质轨道绑定节点或摆放 ID，只有标准动画指针直接寻址材质表。
    for animation in items(json, "animations")? {
        for channel in items(animation, "channels")? {
            let Some(target) = channel.pointer_mut("/target/extensions/KHR_animation_pointer") else { continue; };
            let path = target["pointer"].as_str().filter(|s| s.starts_with('/') && *s != "/materials")
                .ok_or("动画指针无效，已取消材质清理")?;
            let Some(rest) = path.strip_prefix("/materials/") else { continue; };
            let index = rest.split('/').next().unwrap_or_default();
            let old = index.parse::<usize>().ok().filter(|i| i.to_string() == index)
                .ok_or("动画指向的材质序号无效")?;
            let new = map(old)?;
            if old != new {
                target["pointer"] = Value::String(format!("/materials/{new}{}", &rest[index.len()..]));
            }
        }
    }
    Ok(())
}

impl GlbStructure {
    /// 只清理未被使用的材质，纹理、图片、几何与原始 BIN 均保留。无变化时不创建结构历史。
    pub fn clean_unused_materials(&mut self) -> Result<usize, String> {
        let count = list(&self.json, "materials")?.len();
        if count == 0 { return Ok(0); }
        super::extensions::check_cleanup_extensions(&self.json)?;
        let mut remap = vec![None; count];
        map_slots(&mut self.json, |index| {
            *remap.get_mut(index).ok_or("GLB 引用了不存在的材质，已取消清理")? = Some(index);
            Ok(index)
        })?;
        let mut kept = 0;
        for index in remap.iter_mut().flatten() {
            *index = kept;
            kept += 1;
        }
        if kept == count { return Ok(0); }

        let mut next = self.clone();
        map_slots(&mut next.json, |index| remap[index].ok_or_else(|| "材质映射缺失".into()))?;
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
            if self.node_extra(marker, key)? == Some(&Value::String(Self::scene_geometry_hash(&self.json, &self.binary))) {
                let hash = Self::scene_geometry_hash(&next.json, &next.binary);
                next.set_node_extra(marker, key, Some(Value::String(hash)))?;
            }
            feathrise_scene_content::verify_scene_author_geometry_preserved(&self.encode()?, &next.encode()?)?;
        }
        *self = next;
        Ok(count - kept)
    }
}
