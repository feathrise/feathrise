//! 文件工作区中对场景作者节点的受检网格事务。

use super::AnimationDocument;
use feathrise_scene_content::{ScenePlacementAssetTarget, ScenePlacementRecord, read_scene_author_mesh_node, replace_scene_author_mesh};

impl AnimationDocument {
    /// 后台读取已受检结构快照。表面转换和撤销都能合法改变网格类型，磁盘身份另由文件事务核对。
    pub fn scene_author_mesh_node(&self, node: usize) -> Result<Option<ScenePlacementRecord>, String> {
        if !self.source.structure.has_scene_marker()?
            || self.source.structure.node_extra(node, "feathrise_builtin")?.is_none() { return Ok(None); }
        let source = read_scene_author_mesh_node(&self.source.bytes, node)?;
        let current = read_scene_author_mesh_node(&self.encode()?, node)?;
        match (source, current) {
            (Some(source), Some(current)) if source.id == current.id => Ok(Some(current)),
            (None, None) => Ok(None),
            _ => Err("场景作者节点的来源和草稿身份不一致".into()),
        }
    }

    /// 合并未保存的动画草稿后，仅以正式作者补丁更换目标网格，并保留原磁盘基线。
    pub fn edit_author_mesh_if_changed(
        &self, node: usize, id: &str, before: &ScenePlacementAssetTarget, after: &ScenePlacementAssetTarget,
    ) -> Result<Option<Self>, String> {
        // 与当前受检的结构快照逐节点核对，先编辑动画不能绕过作者身份。
        if !self.source.structure.has_scene_marker()? { return Err("来源中的场景作者节点已变化".into()); }
        let source = read_scene_author_mesh_node(&self.source.bytes, node)?
            .ok_or("来源中的场景作者节点已变化")?;
        if source.id != id { return Err("来源中的场景作者节点身份已变化".into()); }
        let previous = self.encode()?;
        let current = read_scene_author_mesh_node(&previous, node)?
            .ok_or("场景作者网格草稿已变化")?;
        if current.id != id || &current.asset_target != before {
            return Err("场景作者网格来源已变化，请重新进入编辑".into());
        }
        let Some(updated) = replace_scene_author_mesh(&previous, node, id, before, after)? else {
            return Ok(None);
        };
        self.rebase_structure(updated)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::resources::Edit;
    use feathrise_scene_content::{SCENE_SCHEMA_VERSION, ScenePlacementsAsset, write_scene_placements_glb};
    use serde_json::json;
    use std::{path::Path, sync::Arc};

    #[test]
    fn author_mesh_transaction_keeps_unsaved_animation_unknown_chunks_and_disk_identity() {
        let placements = ["a", "b"].into_iter().map(|id| json!({
            "id": id, "asset_target": {"kind":"cuboid", "size_mm":[1000,1000,1000],
                "color_srgb":[100,120,140], "roughness_milli":500, "collision":true},
            "translation":[0,0,0], "yaw_degrees":0, "scale":[1,1,1]
        })).collect::<Vec<_>>();
        let scene: ScenePlacementsAsset = serde_json::from_value(json!({
            "schema_version": SCENE_SCHEMA_VERSION, "scene_id": "SCENE-author-file",
            "placements": placements
        })).unwrap();
        let mut bytes = write_scene_placements_glb(&scene, "scene.glb", None).unwrap();
        bytes.extend_from_slice(&4_u32.to_le_bytes());
        bytes.extend_from_slice(b"EXT1abcd");
        let length = bytes.len() as u32;
        bytes[8..12].copy_from_slice(&length.to_le_bytes());
        let mut document = AnimationDocument::from_glb_bytes(Path::new("scene.glb"), bytes.clone()).unwrap();
        let creation = Edit::AppendClip(Arc::new(document.create_clip().unwrap()));
        creation.apply(&mut document, true).unwrap();
        document.clips[0].name = "未保存动作".into();
        let expected = &scene.placements[0].asset_target;
        let geometry = expected.editable_geometry().unwrap();
        let vertices = geometry.vertices().iter().map(|point| [point[0] + 200, point[1], point[2]]).collect();
        let changed = expected.with_editable_geometry(geometry.with_vertices(vertices).unwrap()).unwrap();
        let next = document.edit_author_mesh_if_changed(1, "a", expected, &changed).unwrap().unwrap();
        assert_eq!(next.clips[0].name, "未保存动作");
        assert_eq!(next.disk_bytes().as_ref(), bytes);
        assert!(Arc::ptr_eq(&next.source_identity, &document.source_identity));
        let encoded = next.encode().unwrap();
        assert!(encoded.ends_with(b"EXT1abcd"));
        assert_eq!(read_scene_author_mesh_node(&encoded, 1).unwrap().unwrap().asset_target, changed);
        assert_eq!(read_scene_author_mesh_node(&encoded, 2).unwrap().unwrap().asset_target, *expected);
        assert!(next.edit_author_mesh_if_changed(1, "a", &changed, &changed).unwrap().is_none());
        assert!(next.edit_author_mesh_if_changed(1, "a", expected, &changed).is_err());
        assert!(document.edit_author_mesh_if_changed(1, "b", expected, &changed).is_err());
        assert!(document.edit_author_mesh_if_changed(2, "a", expected, &changed).is_err());
    }
}
