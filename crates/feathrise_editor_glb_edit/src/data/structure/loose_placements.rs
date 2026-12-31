//! 主场景的外部摆放从层级移除后可能仍是动画目标。仅回收已脱离所有层级的空摆放。

use super::{GlbStructure, Hierarchy, Value, index_value, indices, json, list};
use std::collections::HashSet;

/// 共用节点指针的解析。清理要保护整个节点，建轨、删片和蒙皮分片还需区分具体属性。
pub(in crate::data) fn pointer_node(channel: &Value) -> Result<Option<(usize, &str)>, &'static str> {
    let Some(pointer) = channel.pointer("/target/extensions/KHR_animation_pointer") else { return Ok(None); };
    let path = pointer["pointer"].as_str().filter(|path| path.starts_with('/'))
        .ok_or("动画指针无效，已取消清理")?;
    let Some(rest) = path.strip_prefix("/nodes/") else { return Ok(None); };
    let (node, property) = rest.split_once('/').unwrap_or((rest, ""));
    Ok(Some((node.parse().map_err(|_| "动画指向的节点无效，已取消清理")?, property)))
}

/// 脱离空挂点、文件夹和回收摆放都不能让动画失去目标。材质等非节点指针不受节点脱离影响。
pub(super) fn animation_targets(json: &Value) -> Result<HashSet<usize>, String> {
    let mut used = HashSet::new();
    for clip in list(json, "animations")? {
        for channel in list(clip, "channels")? {
            let target = &channel["target"];
            used.extend(target.get("node").map(index_value).transpose()?);
            if let Some((node, _)) = pointer_node(channel)? { used.insert(node); }
        }
    }
    Ok(used)
}

impl GlbStructure {
    /// 中间空位保留编号，避免改变作者网格、动画和编辑历史中仍然有效的节点地址。
    pub const EMPTY_PLACEMENT_SLOT: &'static str = "feathrise_empty_placement_slot";

    pub fn clean_loose_placements(&mut self) -> Result<usize, String> {
        self.clean_loose_placements_matching(|_| true)
    }

    /// 手动清理检查全文件。联合保存只回收本次移除的摆放，不能按名称或来源路径清理同名实例。
    pub fn clean_loose_placements_matching(&mut self, removed: impl Fn(&str) -> bool) -> Result<usize, String> {
        let hierarchy = Hierarchy::read(&self.json)?;
        let mut used = animation_targets(&self.json)?;
        for skin in list(&self.json, "skins")? {
            used.extend(indices(skin, "joints")?);
            used.extend(skin.get("skeleton").map(index_value).transpose()?);
        }
        // 恢复顺序按摆放 ID 引用尚未挂回层级的空节点；恢复锚点则是原节点索引。
        // 即使当前没有任何可见网格，仍须保留这两类引用。
        let mut ordered = HashSet::new();
        for scene in list(&self.json, "scenes")? {
            if let Some(order) = scene["extras"].get("feathrise_detached_order") {
                ordered.extend(order["slots"].as_object().ok_or("摆放恢复顺序无效，无法安全清理")?.keys().map(String::as_str));
            }
        }
        for (index, node) in list(&self.json, "nodes")?.iter().enumerate() {
            if node["extras"]["feathrise_id"].as_str().is_some_and(|id| ordered.contains(id)) { used.insert(index); }
            if let Some(anchor) = node["extras"].get("feathrise_detached_anchor") {
                used.insert(index_value(anchor)?);
            }
        }
        super::extensions::check_cleanup_extensions(&self.json)?;
        let Some(nodes) = self.json["nodes"].as_array_mut() else { return Ok(0); };
        let empty = json!({"extras":{(Self::EMPTY_PLACEMENT_SLOT):true}});
        let mut count = 0;
        for (index, node) in nodes.iter_mut().enumerate().rev() {
            if hierarchy.parents[index].is_some() || !hierarchy.roots[index].is_empty() || used.contains(&index) {
                continue;
            }
            if is_placement_stub(node, &removed) {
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

fn is_placement_stub(node: &Value, removed: &impl Fn(&str) -> bool) -> bool {
    let Some(fields) = node.as_object() else { return false; };
    let Some(extras) = node["extras"].as_object() else { return false; };
    // 避免把自行创建的脱离节点、网格、灯光、含有其他作者数据的对象当成摆放残留。
    fields.keys().all(|key| matches!(key.as_str(), "name" | "extras" | "translation" | "rotation" | "scale" | "matrix"))
        && extras.len() == 2 && node["extras"]["feathrise_id"].as_str().is_some_and(|id| !id.is_empty() && removed(id))
        && node["extras"]["feathrise_placement"].as_str()
            .and_then(|text| serde_json::from_str::<Value>(text).ok())
            .is_some_and(|placement| placement["asset_path"].as_str().is_some_and(|path| !path.is_empty()))
}
