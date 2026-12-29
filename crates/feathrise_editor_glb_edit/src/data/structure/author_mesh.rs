//! 场景、引用和独立文件共用的作者节点识别与只读展开。

use super::{AnimationDocument, GlbStructure};
use feathrise_scene_content::ScenePlacementRecord;
use feathrise_scene_glb::read_scene_author_mesh_node;

impl AnimationDocument {
    /// 后台读取已受检结构快照。表面转换和撤销都能合法改变网格类型，磁盘身份另由文件事务核对。
    pub fn scene_author_mesh_node(&self, node: usize) -> Result<Option<ScenePlacementRecord>, String> {
        if self.source.structure.node_extra(node, "feathrise_builtin")?.is_none()
            || !self.source.structure.has_scene_marker()? { return Ok(None); }
        let source = read_scene_author_mesh_node(&self.source.bytes, node)?;
        if !self.has_deferred_geometry() && std::sync::Arc::ptr_eq(&self.structure_snapshot()?, &self.source.structure) {
            return Ok(source);
        }
        let current = read_scene_author_mesh_node(&self.encode()?, node)?;
        match (source, current) {
            (Some(source), Some(current)) if source.id == current.id => Ok(Some(current)),
            (None, None) => Ok(None),
            _ => Err("场景作者节点的来源和草稿身份不一致".into()),
        }
    }

    /// 选点、UV 和手势从相同的面角映射开始。只读打开不改变创建参数或历史。
    pub fn inspect_editable_mesh<T>(&self, node: usize, inspect: impl FnOnce(&GlbStructure) -> Result<T, String>)
        -> Result<T, String> {
        let Some(record) = self.scene_author_mesh_node(node)? else { return self.inspect_structure(inspect); };
        let mut prepared = self.structure_snapshot()?.as_ref().clone();
        prepared.expand_author_mesh(node, &record)?;
        inspect(&prepared)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::resources::Edit;
    use feathrise_scene_content::{SCENE_SCHEMA_VERSION, ScenePlacementsAsset};
    use feathrise_scene_glb::write_scene_placements_glb;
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
        assert!(document.edit_surface_if_changed(1, |_| Ok(false)).unwrap().is_none());
        assert!(document.scene_author_mesh_node(1).unwrap().is_some());
        let next = document.edit_mesh_structure_if_changed(1, |draft| {
            let mesh = draft.node(1)?.mesh.unwrap();
            let (positions, indices) = draft.primitive_geometry(1, 0)?;
            let moved: Vec<_> = positions.iter().map(|&p| p + bevy::math::Vec3::X * 0.000125).collect();
            draft.replace_mesh_positions(1, mesh, &[crate::data::PrimitivePositionEdit {
                primitive: 0, expected_positions: &positions, expected_indices: &indices, positions: &moved,
            }])
        }).unwrap().unwrap();
        assert_eq!(next.clips[0].name, "未保存动作");
        assert_eq!(next.disk_bytes().as_ref(), bytes);
        assert!(Arc::ptr_eq(&next.source_identity, &document.source_identity));
        let encoded = next.encode().unwrap();
        assert!(encoded.ends_with(b"EXT1abcd"));
        assert!(read_scene_author_mesh_node(&encoded, 1).unwrap().is_none());
        assert_eq!(read_scene_author_mesh_node(&encoded, 2).unwrap().unwrap().asset_target, *expected);
        let positions = |doc: &AnimationDocument| doc.inspect_structure(|draft| draft.primitive_geometry(1, 0)).unwrap().0;
        for (a,b) in positions(&document).iter().zip(positions(&next)) {
            assert_eq!(a.x + 0.000125, b.x);
        }
    }
}
