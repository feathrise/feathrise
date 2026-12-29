//! 场景作者配方与标准网格共存时，普通原生网格写入不能让整份配方静默失效。

use super::{AnimationDocument, GlbStructure};

/// 后台读取和几何事务共用。只有场景几何哈希仍有效且实际存在作者配方时才阻止普通写入。
pub fn verify_scene_mesh_edit(structure: &GlbStructure) -> Result<(), String> {
    if !structure.has_scene_marker()? { return Ok(()); }

    // 复用场景正式读回：它同时核验文件几何哈希、节点 mesh 身份和作者配方。
    // 这里若直接改任一图元会使文件级 hash 失效，连未选对象的多边面身份也会丢失。
    let bytes = structure.encode()?;
    let scene = feathrise_scene_glb::read_scene_placements(&bytes, "scene.glb")
        .map_err(|error| format!("无法校验场景作者网格，请在场景中编辑：{error}"))?;
    if scene.placements.iter().any(|record| record.asset_target.is_builtin_mesh()) {
        return Err("此 GLB 含有效场景作者网格，请在场景中编辑；文件内建模尚未接入作者配方保存".into());
    }
    Ok(())
}

/// 尚未保存的动画或材质可能改变 BIN，先核对磁盘基线，不能把暂时失效的配方误认为普通三角。
pub fn verify_scene_document_mesh_edit_base(document: &AnimationDocument) -> Result<(), String> {
    if !std::sync::Arc::ptr_eq(document.disk_bytes(), &document.source.bytes) {
        verify_scene_mesh_edit(&GlbStructure::from_bytes(document.disk_bytes())?)?;
    }
    verify_scene_mesh_edit(&document.source.structure)
}

/// 对直接操作结构的调用者，禁止跳过文档的创建参数转换和校验。
pub fn verify_scene_mesh_node_edit(structure: &GlbStructure, node: usize) -> Result<(), String> {
    if structure.node_extra(node, "feathrise_builtin")?.is_some() && structure.has_scene_marker()?
        && feathrise_scene_glb::scene_node_has_valid_author_recipe(&structure.encode()?, node)? {
        return Err("此节点使用场景作者网格，请保留作者配方进行编辑".into());
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use super::super::{Clip, Keyframe};
    use feathrise_scene_content::{ScenePlacementsAsset, SCENE_SCHEMA_VERSION};
    use feathrise_scene_glb::write_scene_placements_glb;
    use serde_json::json;

    #[test]
    fn active_scene_recipes_are_protected_but_stale_recipes_do_not_block_native_geometry() {
        let scene: ScenePlacementsAsset = serde_json::from_value(json!({
            "schema_version": SCENE_SCHEMA_VERSION, "scene_id": "SCENE-guard",
            "placements": [{"id":"box", "asset_target":{"kind":"cuboid", "size_mm":[1000,1000,1000],
                "color_srgb":[128,128,128], "roughness_milli":500, "collision":true},
                "translation":[0,0,0], "yaw_degrees":0, "scale":[1,1,1]},
                {"id":"other", "asset_target":{"kind":"cuboid", "size_mm":[1000,1000,1000],
                "color_srgb":[90,128,128], "roughness_milli":500, "collision":true},
                "translation":[2,0,0], "yaw_degrees":0, "scale":[1,1,1]}]
        })).unwrap();
        let bytes = write_scene_placements_glb(&scene, "scene.glb", None).unwrap();
        let mut modified = AnimationDocument::from_bytes(std::path::Path::new("scene.glb"), bytes.clone()).unwrap();
        let change = modified.plan_material(super::super::MaterialSlot { node: 1, primitive: 0 }, 1).unwrap();
        modified.apply_material(&change, true).unwrap();
        // 材质编码必须在破坏文件级 hash 之前停止，保留当前草稿和磁盘数据。
        assert!(modified.encode().unwrap_err().contains("作者网格"));
        assert!(verify_scene_document_mesh_edit_base(&modified).unwrap_err().contains("作者网格"));
        let mut structure = GlbStructure::from_bytes(&bytes).unwrap();
        assert!(verify_scene_mesh_edit(&structure).unwrap_err().contains("作者网格"));
        structure.set_node_extra(2, "feathrise_builtin", None).unwrap();
        assert!(verify_scene_mesh_node_edit(&structure, 1).unwrap_err().contains("作者网格"));
        assert!(verify_scene_mesh_node_edit(&structure, 2).is_ok(), "其他作者节点不应阻止普通网格");

        structure.set_node_extra(0, "feathrise_geometry_hash", Some(json!("outdated"))).unwrap();
        assert!(verify_scene_mesh_edit(&structure).is_ok());
        structure.set_node_extra(0, "feathrise_scene_id", None).unwrap();
        assert!(verify_scene_mesh_edit(&structure).is_ok());
    }

    #[test]
    fn animation_and_structure_transactions_preserve_the_scene_author_recipe() {
        let scene: ScenePlacementsAsset = serde_json::from_value(json!({
            "schema_version": SCENE_SCHEMA_VERSION, "scene_id": "SCENE-guard",
            "placements": [{"id":"box", "asset_target":{"kind":"cuboid", "size_mm":[1000,1000,1000],
                "color_srgb":[128,128,128], "roughness_milli":500, "collision":true},
                "translation":[0,0,0], "yaw_degrees":0, "scale":[1,1,1]}]
        })).unwrap();
        let original = write_scene_placements_glb(&scene, "scene.glb", None).unwrap();
        let mut document = AnimationDocument::from_glb_bytes(std::path::Path::new("scene.glb"), original.clone()).unwrap();
        let mut clip = Clip { name: "移动".into(), source_index: 0, channels: Vec::new(), events: Default::default() };
        clip.push_transform_channel(1, "box", "translation", [0.0, 1.0].into_iter().map(|time| Keyframe {
            time, value: vec![time, 0.0, 0.0], in_tangent: Vec::new(), out_tangent: Vec::new(),
        }).collect()).unwrap();
        document.clips.push(clip);

        // 源文件含未保存的动画。依赖检查合成快照时，在写入场景 BIN 的第一块取消，仍可重试保存。
        use super::super::{ContentItem, ContentKind, writer::cancel_on_geometry_write};
        use std::sync::{Arc, atomic::{AtomicBool, Ordering}};
        let cancel = Arc::new(AtomicBool::new(false));
        cancel_on_geometry_write(cancel.clone());
        let item = ContentItem { kind: ContentKind::Animation, id: 0 };
        let result = document.selection_dependencies(&[item], &cancel);
        assert!(cancel.load(Ordering::Acquire), "来源快照没有传递取消信号");
        assert!(result.is_err_and(|error| error.contains("取消")));
        let animated = document.encode().unwrap();
        assert_ne!(animated, original);
        assert_eq!(feathrise_scene_glb::read_scene_placements(&animated, "scene.glb").unwrap().placements, scene.placements);
        assert_eq!(AnimationDocument::from_glb_bytes(std::path::Path::new("scene.glb"), animated).unwrap().clips.len(), 1);

        // 节点名称可以照常修改；破坏根校验的结构事务必须在生成草稿前停止。
        document.edit_structure(|structure| structure.rename_node(1, "新名称")).unwrap();
        let error = document.edit_structure(|structure| {
            structure.set_node_extra(0, "feathrise_geometry_hash", Some(json!("invalid")))
        }).err().unwrap();
        assert!(error.contains("配方"));
    }

    #[test]
    fn native_mesh_document_transaction_preserves_other_author_nodes_and_unknown_chunk() {
        use super::super::{PrimitivePositionEdit, PrimitivePositionTransform};
        use bevy::prelude::{Mat3, Vec3};
        let placements = ["author", "native"].into_iter().map(|id| json!({
            "id":id, "asset_target":{"kind":"cuboid", "size_mm":[1000,1000,1000],
                "color_srgb":[128,128,128], "roughness_milli":500, "collision":true},
            "translation":[0,0,0], "yaw_degrees":0, "scale":[1,1,1]
        })).collect::<Vec<_>>();
        let scene: ScenePlacementsAsset = serde_json::from_value(json!({
            "schema_version":SCENE_SCHEMA_VERSION, "scene_id":"SCENE-mixed", "placements":placements
        })).unwrap();
        let mut source = GlbStructure::from_bytes(&write_scene_placements_glb(&scene, "scene.glb", None).unwrap()).unwrap();
        source.set_node_extra(2, "feathrise_builtin", None).unwrap();
        source.set_node_extra(2, "feathrise_builtin_mesh", None).unwrap();
        let mut bytes = source.encode().unwrap();
        bytes.extend_from_slice(&4_u32.to_le_bytes());
        bytes.extend_from_slice(b"EXT1");
        bytes.extend_from_slice(b"abcd");
        let length = bytes.len() as u32;
        bytes[8..12].copy_from_slice(&length.to_le_bytes());
        let document = AnimationDocument::from_glb_bytes(std::path::Path::new("scene.glb"), bytes.clone()).unwrap();
        assert!(document.scene_author_mesh_node(2).unwrap().is_none());
        assert!(document.scene_author_mesh_node(1).unwrap().is_some());
        let mesh = source.node(2).unwrap().mesh.unwrap();
        let (positions, indices) = source.primitive_geometry(2, 0).unwrap();
        let moved = positions.iter().map(|point| *point + Vec3::Z).collect::<Vec<_>>();
        let affected = (0..positions.len() as u32).collect::<Vec<_>>();
        super::super::writer::take_glb_encodes();
        let changed = document.edit_mesh_structure_if_changed(2, |structure| {
            structure.replace_mesh_positions_transformed(2, mesh, &[PrimitivePositionEdit {
                primitive:0, expected_positions:&positions, expected_indices:&indices, positions:&moved,
            }], &[PrimitivePositionTransform { primitive:0, local_linear:Mat3::IDENTITY, affected:&affected, mirrored: &[], weighted: &[] }])
        }).unwrap().unwrap();
        assert!(changed.has_deferred_geometry());
        assert!(changed.scene_author_mesh_node(2).unwrap().is_none());
        assert_eq!(super::super::writer::take_glb_encodes(), 0, "场景中的普通节点移动和查询不能强制打包 GLB");
        let updated = changed.encode().unwrap();
        assert_eq!(super::super::writer::take_glb_encodes(), 1);
        let before = feathrise_scene_glb::read_scene_placements(&bytes, "scene.glb").unwrap();
        let after = feathrise_scene_glb::read_scene_placements(&updated, "scene.glb").unwrap();
        assert_eq!(before.placements[0], after.placements[0]);
        assert_eq!(GlbStructure::from_bytes(&updated).unwrap().primitive_geometry(2, 0).unwrap().0, moved);
        assert!(updated.ends_with(b"\x04\0\0\0EXT1abcd"));
        GlbStructure::verify_mesh_geometry_transition(&bytes, &updated, 2).unwrap();

        // 先移动原生节点再做动画，追加曲线的参照物是移动后的几何而非磁盘源。
        let mut animated = changed;
        let mut clip = Clip { name: "移动".into(), source_index: 0, channels: Vec::new(), events: Default::default() };
        clip.push_transform_channel(2, "native", "translation", [0.0, 1.0].into_iter().map(|time| Keyframe {
            time, value: vec![time, 0.0, 0.0], in_tangent: Vec::new(), out_tangent: Vec::new(),
        }).collect()).unwrap();
        animated.clips.push(clip);
        let output = animated.encode().unwrap();
        assert_eq!(feathrise_scene_glb::read_scene_placements(&output, "scene.glb").unwrap().placements[0], before.placements[0]);
        assert_eq!(GlbStructure::from_bytes(&output).unwrap().primitive_geometry(2, 0).unwrap().0, moved);
    }
}
