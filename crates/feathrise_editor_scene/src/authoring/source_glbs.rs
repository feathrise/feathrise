//! 场景保留联合保存和选中对象适配，草稿身份由场景模型共享，后台编辑由源文件插件提供。
pub(crate) use feathrise_editor_scene_model::source_glbs::*;
pub(crate) use feathrise_editor_scene_glb::{append_primitive, read_node_async};
pub(crate) use feathrise_editor_scene_files::{SourceGlbSave, freeze_baseline_async, source_path};
#[cfg(test)]
pub(crate) use feathrise_editor_scene_glb::{read_mesh, read_node};
#[cfg(test)]
pub(crate) use feathrise_editor_scene_files::{freeze_bytes, freeze_source};
pub(crate) mod deletion;
pub(crate) mod surface;

#[cfg(test)]
mod primitive;
#[cfg(test)]
pub(crate) use feathrise_editor_source_glb::edit;
#[cfg(test)]
use bevy::prelude::Mat4;

#[cfg(test)]
mod integration_tests {
    use super::*;
    use bevy::prelude::Vec3;
    use feathrise_editor_animation_model::data::GlbStructure;
    use feathrise_scene_content::{ScenePlacementsAsset, SCENE_SCHEMA_VERSION};
    use feathrise_scene_glb::write_scene_placements_glb;
    use serde_json::json;
    use std::{collections::BTreeSet, path::PathBuf, sync::{Arc, atomic::AtomicBool}};

    #[test]
    fn scene_draft_preview_normalizes_binary_data_uri_without_changing_source() {
        let root = std::env::temp_dir().canonicalize().unwrap();
        let nonce = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos();
        let relative = format!("feathrise-percent-{}-{nonce}.glb", std::process::id());
        let path = root.join(&relative);
        struct TempFile(PathBuf);
        impl Drop for TempFile { fn drop(&mut self) { let _ = std::fs::remove_file(&self.0); } }
        let _temp = TempFile(path.clone());
        let mut json = serde_json::to_vec(&json!({
            "asset": {"version": "2.0"}, "scene": 0, "scenes": [{"nodes": [0]}],
            "nodes": [{"name": "Mesh"}],
            "buffers": [{"byteLength": 2, "uri": "data:application/octet-stream,%FF%00"}],
            "images": [{"uri": "data:image/png,%89PNG%0D%0A%1A%0A%FF"}]
        })).unwrap();
        json.resize(json.len().next_multiple_of(4), b' ');
        let mut original = b"glTF".to_vec();
        original.extend(2_u32.to_le_bytes());
        original.extend((20 + json.len() as u32).to_le_bytes());
        original.extend((json.len() as u32).to_le_bytes());
        original.extend(b"JSON");
        original.extend(json);
        std::fs::write(&path, &original).unwrap();
        let target = SourceGlbTarget { path: relative.clone(), world: Mat4::IDENTITY,
            node: Some(SourceNodeAddress { scene: 0, index: 0, path: vec!["Mesh".into()].into(), mesh: None }) };
        let (draft, _) = edit(&root, &SourceGlbEdits::default(), target,
            SourceGlbOperation::Rename { name: "Changed".into(), expected_hash: None }).unwrap().unwrap();
        let version = draft.version(&relative).unwrap();
        let preview = version.preview_bytes().unwrap();
        let gltf = bevy::gltf::gltf::Gltf::from_slice(&preview).unwrap();
        assert!(matches!(gltf.buffers().next().unwrap().source(),
            bevy::gltf::gltf::buffer::Source::Uri("data:application/octet-stream;base64,/wA=")));
        assert!(matches!(gltf.images().next().unwrap().source(),
            bevy::gltf::gltf::image::Source::Uri { uri: "data:image/png;base64,iVBORw0KGgr/", .. }));
        let bytes = version.encoded_bytes().unwrap();
        let raw = bevy::gltf::gltf::binary::Glb::from_slice(&bytes).unwrap();
        let raw: serde_json::Value = serde_json::from_slice(&raw.json).unwrap();
        assert_eq!(raw["buffers"][0]["uri"], "data:application/octet-stream,%FF%00");
        assert_eq!(raw["images"][0]["uri"], "data:image/png,%89PNG%0D%0A%1A%0A%FF");
        assert_eq!(std::fs::read(&path).unwrap(), original);
    }

    #[test]
    fn mixed_scene_native_node_edit_keeps_author_recipe_and_disk_baseline() {
        let placements = ["author", "native"].into_iter().map(|id| json!({
            "id":id, "asset_target":{"kind":"cuboid", "size_mm":[1000,1000,1000],
                "color_srgb":[128,128,128], "roughness_milli":500, "collision":true},
            "translation":[0,0,0], "yaw_degrees":0, "scale":[1,1,1]
        })).collect::<Vec<_>>();
        let scene: ScenePlacementsAsset = serde_json::from_value(json!({
            "schema_version":SCENE_SCHEMA_VERSION, "scene_id":"SCENE-mixed", "placements":placements
        })).unwrap();
        let bytes = write_scene_placements_glb(&scene, "scene.glb", None).unwrap();
        let mut document = GlbStructure::from_bytes(&bytes).unwrap();
        document.set_node_extra(2, "feathrise_builtin", None).unwrap();
        document.set_node_extra(2, "feathrise_builtin_mesh", None).unwrap();
        let original = document.encode().unwrap();
        let root = std::env::temp_dir().canonicalize().unwrap();
        let nonce = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos();
        let relative = format!("feathrise-mixed-{}-{nonce}.glb", std::process::id());
        let path = root.join(&relative);
        struct TempFile(PathBuf);
        impl Drop for TempFile { fn drop(&mut self) { let _ = std::fs::remove_file(&self.0); } }
        let _temp = TempFile(path.clone());
        std::fs::write(&path, &original).unwrap();

        let mesh = document.node(2).unwrap().mesh.unwrap();
        let target = SourceGlbTarget { path: relative.clone(), world: Mat4::IDENTITY,
            node: Some(SourceNodeAddress { scene: 0, index: 2, path: document.node_path_in_scene(0, 2).unwrap().into(),
                mesh: Some(mesh as u32) }) };
        let draft = SourceGlbEdits::default();
        let move_first = |draft: &SourceGlbEdits, source: &SourceGlbTarget, delta: Vec3| {
            let (expected_mesh, primitives, _) = read_mesh(&root, source, draft).unwrap();
            assert_eq!(Some(expected_mesh as u32), source.node.as_ref().unwrap().mesh);
            let (positions, indices) = &primitives[0];
            let change = move_test_corner(positions, indices, delta);
            let moved = change.positions.to_vec();
            let scene = surface::open_node_fixture(&root, draft, source).unwrap();
            let cancel = AtomicBool::new(false);
            let next = NativeChange::Positions(vec![change].into()).edit_document(
                &scene.document, scene.node, expected_mesh, &cancel).unwrap().unwrap();
            let prepared = bevy::tasks::block_on(feathrise_editor_scene_glb::surface::commit_document(&scene, &root, &cancel, next, surface::MeshCommitKind::Geometry)).unwrap();
            (prepared, moved)
        };
        let (prepared, moved) = move_first(&draft, &target, Vec3::Z * 0.25);
        let next = prepared.after.clone();
        assert_eq!(next.version(&relative).unwrap().geometry_projection,
            SourceGlbGeometryProjection::Geometry { changed_nodes: Arc::new(BTreeSet::from([2])) });
        assert!(draft.version(&relative).is_none(), "旧版本必须继续表示磁盘基线");
        assert!(next.version(&relative).unwrap().has_deferred_geometry(), "混合场景的原生几何也应留在内存中");
        // 第二个节点还没写入文件时转换第一个参数节点。两处几何都从转换后基线读回，
        // 上一个历史版本仍可单独交接，且必须保留当时的创建参数。
        let author = SourceGlbTarget { path: relative.clone(), world: Mat4::IDENTITY,
            node: Some(SourceNodeAddress { scene: 0, index: 1, path: document.node_path_in_scene(0, 1).unwrap().into(),
                mesh: Some(document.node(1).unwrap().mesh.unwrap() as u32) }) };
        let (converted, changed) = move_first(&next, &author, Vec3::X * 0.125);
        let converted = converted.after;
        assert_eq!(read_mesh(&root, &author, &converted).unwrap().1[0].0, changed);
        assert_eq!(read_mesh(&root, &target, &converted).unwrap().1[0].0, moved);
        let both = converted.version(&relative).unwrap().encoded_bytes().unwrap();
        let published = GlbStructure::from_bytes(&both).unwrap();
        assert_eq!(published.primitive_geometry(1, 0).unwrap().0, changed);
        assert_eq!(published.primitive_geometry(2, 0).unwrap().0, moved);
        assert!(feathrise_scene_glb::read_scene_author_mesh_node(&both, 1).unwrap().is_none());

        let updated = &next.version(&relative).unwrap().encoded_bytes().unwrap();
        assert!(Arc::ptr_eq(updated, &next.version(&relative).unwrap().preview_bytes().unwrap()));
        let before = feathrise_scene_glb::read_scene_placements(&original, "scene.glb").unwrap();
        let after = feathrise_scene_glb::read_scene_placements(updated, "scene.glb").unwrap();
        assert_eq!(before.placements[0], after.placements[0]);
        assert!(after.placements[0].asset_target.is_builtin_mesh());
        assert_eq!(GlbStructure::from_bytes(updated).unwrap().primitive_geometry(2, 0).unwrap().0, moved);
        assert_eq!(std::fs::read(&path).unwrap(), original, "确认草稿不能提前写盘");

        // 确认采用显示候选的同一 Arc；旧草稿、节点或外部文件发生变化时必须拒绝。
        let (adopted, adopted_bytes) = edit(&root, &draft, target.clone(),
            SourceGlbOperation::PreparedMesh(prepared.clone())).unwrap().unwrap();
        assert!(adopted.verify_current(&next).is_ok());
        assert_eq!(adopted_bytes, prepared.bytes);

        // 真实目录重建会生成不同令牌；磁盘与节点仍相同时，已确认结果必须进入原草稿。
        let glb = bevy::gltf::gltf::binary::Glb::from_slice(&original).unwrap();
        let index = || Arc::new(crate::ui::gltf_browser::content::decode(
            &glb.json, &std::sync::atomic::AtomicBool::new(false)).unwrap());
        let indexed_path = |index: Arc<crate::ui::gltf_browser::content::Index>| {
            let raw = index.node_row(2).unwrap();
            SourceNodePath::Indexed { index, raw, identity: Arc::new(()) }
        };
        let mut old_directory = target.clone();
        let mut new_directory = target.clone();
        old_directory.node.as_mut().unwrap().path = indexed_path(index());
        new_directory.node.as_mut().unwrap().path = indexed_path(index());
        let original_path = document.node_path_in_scene(0, 2).unwrap();
        assert!(old_directory.node.as_ref().unwrap().path.matches_path(&original_path));
        assert!(new_directory.node.as_ref().unwrap().path.matches_path(&original_path));
        assert!(!old_directory.same_address(&new_directory));
        let mut confirmed = prepared.clone();
        confirmed.source = old_directory;
        let (rebound, _) = edit(&root, &draft, new_directory.clone(),
            SourceGlbOperation::PreparedMesh(confirmed.clone())).unwrap().unwrap();
        assert!(rebound.verify_current(&next).is_ok(), "必须沿用用户已经看到的同一未保存作者版本");
        assert_eq!(std::fs::read(&path).unwrap(), original, "目录重建不能提前保存磁盘文件");
        new_directory.node.as_mut().unwrap().index = 1;
        assert!(edit(&root, &draft, new_directory, SourceGlbOperation::PreparedMesh(confirmed)).is_err());

        let stale = SourceGlbEdits::default();
        assert!(edit(&root, &stale, target.clone(), SourceGlbOperation::PreparedMesh(prepared.clone())).is_err());
        let mut other = target.clone();
        other.world = Mat4::from_translation(Vec3::X);
        assert!(edit(&root, &draft, other, SourceGlbOperation::PreparedMesh(prepared.clone())).is_err());
        std::fs::write(&path, b"external change").unwrap();
        assert!(edit(&root, &draft, target, SourceGlbOperation::PreparedMesh(prepared)).is_err());
        std::fs::write(&path, &original).unwrap();

        assert_eq!(read_mesh(&root, &author, &next).unwrap().1[0], document.primitive_geometry(1, 0).unwrap());
    }
}
