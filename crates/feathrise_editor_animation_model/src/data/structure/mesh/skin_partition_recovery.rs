//! 按可证明独立的作者分组核验来源；无法确定归属时保留整份关联供恢复。

#[cfg(test)]
#[path = "skin_partition_recovery_tests.rs"]
mod tests;

use super::{GlbSkinParts, GlbStructure, active, index_field, list, metadata};
use serde_json::Value;
use std::{collections::{BTreeMap, BTreeSet}, sync::atomic::AtomicBool};

pub(super) fn evaluate<'a>(source: &'a GlbStructure, cancel: &AtomicBool) -> Result<GlbSkinParts<'a>, String> {
    active(cancel)?;
    let entries = metadata::entries(&source.json)?;
    let mut roots = BTreeSet::new();
    let mut owners = BTreeMap::new();
    for entry in entries {
        active(cancel)?;
        let root = index_field(entry, "node")?;
        if !roots.insert(root) { return Err("作者分组重复声明同一节点，无法安全恢复".into()); }
        let parts = list(entry, "parts")?;
        if parts.is_empty() { return Err("作者分组缺少实际绘制片，无法安全恢复".into()); }
        for (ordinal, part) in parts.iter().enumerate() {
            if ordinal % 256 == 0 { active(cancel)?; }
            let node = index_field(part, "node")?;
            if (ordinal == 0 && node != root) || owners.insert(node, root).is_some() {
                return Err("作者分组的绘制节点归属冲突，无法安全恢复".into());
            }
        }
    }
    if roots.iter().any(|root| owners.get(root).is_some_and(|owner| owner != root)) {
        return Err("作者节点同时属于另一组分片，无法安全恢复".into());
    }
    let mut result = GlbSkinParts::default();
    for entry in entries {
        active(cancel)?;
        let root = index_field(entry, "node")?;
        let expected = entry.get("fingerprint").and_then(Value::as_str)
            .filter(|digest| digest.len() == 64 && digest.bytes().all(|byte| byte.is_ascii_hexdigit()))
            .ok_or("作者分组缺少有效摘要，无法安全恢复")?;
        let actual = metadata::fingerprint(source, entry, cancel)?;
        if !expected.eq_ignore_ascii_case(&actual) {
            // 指纹明确变化的组回退为标准 glTF；其他组仍需独立完成完整校验。
            result.fallback_reason.get_or_insert_with(||
                format!("作者节点 {root} 的分片来源已改变，按标准节点保留"));
            continue;
        }
        let mut generated = BTreeSet::new();
        let author = source.checked_author_skin(entry, &mut generated, cancel)
            .map_err(|error| format!("作者节点 {root} 无法安全验证：{error}"))?;
        result.generated_nodes.extend(generated);
        result.nodes.insert(root, author);
    }
    if !entries.is_empty() {
        metadata::check_node_references(&source.json, &result, cancel)?;
    }
    Ok(result)
}

/// 只移除已证明来源变化的条目，保留其余来源；不能判定的情况不修改结构。
pub(super) fn retain_verified(source: &mut GlbStructure, cancel: &AtomicBool) -> Result<(), String> {
    let result = evaluate(source, cancel)?;
    if result.fallback_reason.is_none() { return Ok(()); }
    let keep = result.nodes.keys().copied().collect::<BTreeSet<_>>();
    drop(result);
    let entries = metadata::entries(&source.json)?;
    let mut retained = Vec::new();
    retained.try_reserve_exact(keep.len()).map_err(|_| "无法分配作者分组恢复空间")?;
    for entry in entries {
        active(cancel)?;
        if keep.contains(&index_field(entry, "node")?) { retained.push(entry.clone()); }
    }
    active(cancel)?;
    if retained.is_empty() {
        if list(&source.json, "extensionsRequired")?.iter().any(|name| name.as_str() == Some(metadata::EXTENSION)) {
            return Err("蒙皮作者关联被声明为必需扩展，无法自动清除；草稿已保留".into());
        }
        source.forget_skin_partition_metadata();
    } else {
        source.json["extensions"][metadata::EXTENSION]["nodes"] = Value::Array(retained);
    }
    Ok(())
}
