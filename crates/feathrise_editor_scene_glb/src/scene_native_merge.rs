//! 主场景原生网格候选与摆放草稿按稳定对象身份合并。

use feathrise_editor_scene_model::source_glbs::{SourceGlbEdits, SourceGlbVersion};
use feathrise_scene_content::{ScenePlacementAssetTarget, ScenePlacementsAsset};
use feathrise_scene_glb::read_scene_placements;
use std::collections::HashMap;

/// 后台生成工程 3D 的完整内存覆盖。主场景写时复制可能改变网格编号，
/// 按保存时的对象身份合并到这份摆放快照，不修改作者文档或磁盘。
pub fn encode_scene_preview(
    edits: &SourceGlbEdits,
    placements: &mut ScenePlacementsAsset,
    mut insert: impl FnMut(&str, std::sync::Arc<Vec<u8>>) -> Result<(), String>,
) -> Result<(), String> {
    for (path, version) in edits.versions() {
        let bytes = version.preview_bytes().map_err(|error| format!("工程 3D 无法编码 {path}：{error}"))?;
        if edits.scene_version(path).is_some() {
            // 场景原版来自编辑开始时冻结的字节，生成预览时不再读取磁盘。
            let original = read_scene_placements(version.original_bytes(), path)?;
            let staged = read_scene_placements(&bytes, path)?;
            *placements = merge(&original, &staged, placements, Some(version))?;
        }
        insert(path, bytes)?;
    }
    Ok(())
}

/// 几何写时复制会改变目标 mesh 索引；其他摆放编辑继续以场景草稿为准。
pub fn merge(
    original: &ScenePlacementsAsset,
    staged: &ScenePlacementsAsset,
    desired: &ScenePlacementsAsset,
    source: Option<&SourceGlbVersion>,
) -> Result<ScenePlacementsAsset, String> {
    if original.scene_id != staged.scene_id || original.scene_id != desired.scene_id
        || original.schema_version != staged.schema_version || original.schema_version != desired.schema_version
        || original.placements.len() > staged.placements.len()
    {
        return Err("主场景网格候选的场景或节点身份已变化".into());
    }
    let mut merged = desired.clone(); // 完整复制发生在已有保存后台任务，不阻塞帧线程。
    let indices: HashMap<_, _> = merged.placements.iter().enumerate()
        .map(|(index, record)| (record.id.clone(), index)).collect();
    if indices.len() != merged.placements.len() { return Err("场景对象身份重复".into()); }
    // 仅允许事务已登记的新建内置对象进入原文件。其他身份仍逐一核对，不能因重新排序误认节点。
    let old: HashMap<_, _> = original.placements.iter().map(|r| (&r.id, r)).collect();
    if old.len() != original.placements.len() { return Err("主场景原对象身份重复".into()); }
    let mut remaining = old;
    for after in &staged.placements {
        let changed = source.and_then(|v| v.surface.as_deref()).is_some_and(|s| s.nodes.contains_key(&after.id));
        let remap = source.and_then(|v| v.material_changes.get(&after.id));
        if let Some((from, to)) = remap && let Some(&index) = indices.get(&after.id) {
            let record = &mut merged.placements[index];
            if record.asset_path == after.asset_path {
                remap_materials(&mut record.asset_target, from, to);
            }
        }
        let before = remaining.remove(&after.id);
        if let Some(before) = before {
            let mut unchanged = after.clone();
            unchanged.asset_target = before.asset_target.clone();
            if changed { unchanged.asset_path = before.asset_path.clone(); }
            if unchanged != *before { return Err("主场景网格候选改变了其他摆放信息".into()); }
        }
        if changed {
            // 表面变化已经进入场景历史；后续几何写时复制只更新网格号，不覆盖摆放和碰撞。
            if let Some(&index) = indices.get(&after.id) {
                let desired = &mut merged.placements[index];
                if desired.asset_path == after.asset_path {
                    match (&mut desired.asset_target, &after.asset_target) {
                        (ScenePlacementAssetTarget::Mesh { mesh, materials, .. },
                         ScenePlacementAssetTarget::Mesh { mesh: new, materials: check, .. }) if materials == check => *mesh = *new,
                        (ScenePlacementAssetTarget::Primitive { mesh, material, primitive, .. },
                         ScenePlacementAssetTarget::Primitive { mesh: new, material: m, primitive: p, .. })
                            if material == m && primitive == p => *mesh = *new,
                        _ => return Err("主场景表面候选的材质或图元已变化".into()),
                    }
                }
            }
            continue;
        }
        let before = before.ok_or("主场景候选新增了未登记的对象")?;
        let mut original_target = std::borrow::Cow::Borrowed(&before.asset_target);
        if let Some((from, to)) = remap { remap_materials(original_target.to_mut(), from, to); }
        if *original_target == after.asset_target { continue; }
        match (original_target.as_ref(), &after.asset_target) {
            (ScenePlacementAssetTarget::Primitive { primitive: a, material: b, collision: c, .. },
             ScenePlacementAssetTarget::Primitive { primitive: x, material: y, collision: z, .. })
                if a == x && b == y && c == z => {}
            // 写时复制只允许换网格编号；多图元的材质顺序和碰撞必须完整保持。
            (ScenePlacementAssetTarget::Mesh { materials: a, collision: b, .. },
             ScenePlacementAssetTarget::Mesh { materials: x, collision: y, .. })
                if a == x && b == y => {}
            _ => return Err("主场景网格候选改变了对象的资产类型或材质".into()),
        }
        if let Some(&index) = indices.get(&before.id) {
            let target = &mut merged.placements[index];
            if target.asset_path == before.asset_path && target.asset_target == *original_target {
                target.asset_target = after.asset_target.clone();
            } // 删除或替换后的对象以场景草稿为准，不重新绑定旧网格。
        }
    }
    if !remaining.is_empty() { return Err("主场景候选丢失了对象".into()); }
    Ok(merged)
}

/// 只重映射已核对的原材质，保留另行编辑的碰撞和网格身份。
fn remap_materials(target: &mut ScenePlacementAssetTarget, from: &ScenePlacementAssetTarget, to: &ScenePlacementAssetTarget) {
    use ScenePlacementAssetTarget::{Mesh, Primitive};
    match (target, from, to) {
        (Primitive { material, .. }, Primitive { material: old, .. }, Primitive { material: new, .. })
            if material == old => *material = *new,
        (Mesh { materials, .. }, Mesh { materials: old, .. }, Mesh { materials: new, .. })
            if materials == old => *materials = new.clone(),
        _ => {}
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use feathrise_scene_content::{SceneMeshMaterials, ScenePlacementRecord};
    use serde_json::json;

    fn copied_mesh() -> (ScenePlacementsAsset, ScenePlacementsAsset) {
        let record: ScenePlacementRecord = serde_json::from_value(json!({
            "id": "mesh", "asset_path": "scene.glb",
            "asset_target": {"kind": "mesh", "mesh": 1, "materials": [2, null, 4], "collision": true},
            "translation": [0, 0, 0], "yaw_degrees": 0, "scale": [1, 1, 1]
        })).unwrap();
        let mut original = ScenePlacementsAsset::default();
        original.placements.push(record);
        let mut staged = original.clone();
        let ScenePlacementAssetTarget::Mesh { mesh, .. } = &mut staged.placements[0].asset_target else { unreachable!() };
        *mesh = 7;
        (original, staged)
    }

    #[test]
    fn deleted_or_replaced_placements_do_not_rebind_the_copied_mesh() {
        let (original, staged) = copied_mesh();
        let mut desired = original.clone();
        desired.placements[0].asset_path = "other.glb".into();
        let replaced = merge(&original, &staged, &desired, None).unwrap();
        assert_eq!(replaced.placements, desired.placements);

        desired.placements.clear();
        let deleted = merge(&original, &staged, &desired, None).unwrap();
        assert!(deleted.placements.is_empty());
    }

    #[test]
    fn multi_primitive_copy_preserves_materials_and_other_scene_edits() {
        let (original, mut staged) = copied_mesh();
        let mut desired = original.clone();
        desired.placements[0].translation = [3.0, 0.0, 0.0];
        let merged = merge(&original, &staged, &desired, None).unwrap();
        assert_eq!(merged.placements[0].asset_target, staged.placements[0].asset_target);
        assert_eq!(merged.placements[0].translation, desired.placements[0].translation);

        let ScenePlacementAssetTarget::Mesh { materials, .. } = &mut staged.placements[0].asset_target else { unreachable!() };
        *materials = SceneMeshMaterials::from(vec![Some(2), Some(3), Some(4)]);
        assert!(merge(&original, &staged, &desired, None).is_err());
    }
}
