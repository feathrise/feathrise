//! 主场景的外部摆放从层级移除后可能仍是动画目标。仅回收已脱离所有层级的空摆放。

use super::{GlbStructure, Hierarchy, Value, index_value, indices, json, list};
use std::collections::HashSet;

impl GlbStructure {
    /// 中间空位保留编号，避免改变作者网格、动画和编辑历史中仍然有效的节点地址。
    pub const EMPTY_PLACEMENT_SLOT: &'static str = "feathrise_empty_placement_slot";

    pub fn clean_loose_placements(&mut self) -> Result<usize, String> {
        let hierarchy = Hierarchy::read(&self.json)?;
        let mut used = HashSet::new();
        for skin in list(&self.json, "skins")? {
            used.extend(indices(skin, "joints")?);
            used.extend(skin.get("skeleton").map(index_value).transpose()?);
        }
        for clip in list(&self.json, "animations")? {
            for channel in list(clip, "channels")? {
                let target = &channel["target"];
                used.extend(target.get("node").map(index_value).transpose()?);
                if let Some(pointer) = target.pointer("/extensions/KHR_animation_pointer/pointer") {
                    let path = pointer.as_str().ok_or("动画指针无效，已取消清理")?;
                    if let Some(rest) = path.strip_prefix("/nodes/") {
                        used.insert(rest.split('/').next().unwrap_or_default().parse::<usize>()
                            .map_err(|_| "动画指向的节点无效，已取消清理")?);
                    }
                }
            }
        }
        // 未知扩展可能从其他对象引用节点，不能仅凭标准层级判定可清理。
        for extension in list(&self.json, "extensionsUsed")? {
            let name = extension.as_str().ok_or("GLB 扩展名无效")?;
            if !matches!(name, "KHR_animation_pointer" | "KHR_lights_punctual" | "KHR_texture_transform"
                | "KHR_mesh_quantization" | "EXT_meshopt_compression" | "KHR_draco_mesh_compression"
                | "EXT_mesh_gpu_instancing" | "KHR_texture_basisu" | "EXT_texture_webp")
                && !name.starts_with("KHR_materials_")
            {
                return Err(format!("无法核对扩展 {name} 的节点引用，已取消清理"));
            }
        }
        let Some(nodes) = self.json["nodes"].as_array_mut() else { return Ok(0); };
        let empty = json!({"extras":{(Self::EMPTY_PLACEMENT_SLOT):true}});
        let mut count = 0;
        for (index, node) in nodes.iter_mut().enumerate().rev() {
            if hierarchy.parents[index].is_some() || !hierarchy.roots[index].is_empty() || used.contains(&index) {
                continue;
            }
            if is_placement_stub(node) {
                *node = empty.clone();
                count += 1;
            }
        }
        // 尾部可直接缩短。即便外部工具重用了旧空位，也不能移除被重新引用的编号。
        while count > 0 && nodes.last() == Some(&empty) {
            let index = nodes.len() - 1;
            if hierarchy.parents[index].is_some() || !hierarchy.roots[index].is_empty() || used.contains(&index) { break; }
            nodes.pop();
        }
        Ok(count)
    }
}

fn is_placement_stub(node: &Value) -> bool {
    let Some(fields) = node.as_object() else { return false; };
    let Some(extras) = node["extras"].as_object() else { return false; };
    // 避免把自行创建的脱离节点、网格、灯光、含有其他作者数据的对象当成摆放残留。
    fields.keys().all(|key| matches!(key.as_str(), "name" | "extras" | "translation" | "rotation" | "scale" | "matrix"))
        && extras.len() == 2 && node["extras"]["feathrise_id"].as_str().is_some_and(|id| !id.is_empty())
        && node["extras"]["feathrise_placement"].as_str()
            .and_then(|text| serde_json::from_str::<Value>(text).ok())
            .is_some_and(|placement| placement["asset_path"].as_str().is_some_and(|path| !path.is_empty()))
}
