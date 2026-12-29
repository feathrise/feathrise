//! 由当前编辑器文档确定主场景可编辑来源。
pub(crate) use feathrise_editor_scene_model::mesh_session::native_source::*;
use crate::{authoring::{EditorAuthoringSession, source_glbs::{SourceGlbEdits, SourceGlbTarget}},
    ui::scene_context_menu::SceneObjectTarget};
#[cfg(test)]
use crate::{
    authoring::source_glbs::{self, SourcePrimitivePositionEdit},
    ui::{gltf_browser::EditorGltfMeshSelection, scene_context_menu::SceneObjectKey},
};
#[cfg(test)]
use super::{mesh_geometry::native_edit_mesh_checked, types::NativeChange};
#[cfg(test)]
use feathrise_editor_mesh_model::{NativePositionTransform, topology::NativePrimitiveTopology};
#[cfg(test)]
use bevy::prelude::*;
#[cfg(test)]
use feathrise_editor_animation_model::data::{AnimationDocument, GlbStructure};
#[cfg(test)]
use std::sync::{Arc, atomic::AtomicBool};

/// 主场景建模和调权使用同一来源身份；只冻结作者数据，不声称画面或姿态已经就绪。
pub(crate) fn main_scene_source(session: &EditorAuthoringSession, index: usize)
    -> Option<(SceneObjectTarget, SourceGlbTarget, String)>
{
    let draft = session.draft.as_ref()?;
    let record = draft.placements.placements.get(index)?;
    if record.asset_path != draft.placements_path() { return None; }
    let object = SceneObjectTarget::mesh_placement(&draft.scene_id, session.revision, index, record);
    let source = crate::ui::scene_source_glb::resolve_source_target(&object, draft, false).ok()?;
    let hash = direct_scene_content_hash(&draft.source_glb_edits, &source.path)?;
    Some((object, source, hash))
}

/// 来源摘要沿用打开时冻结的外链票据；当前草稿优先。
pub(super) fn direct_scene_content_hash(edits: &SourceGlbEdits, path: &str) -> Option<String> {
    edits.version(path).map(|version| version.content_hash.clone())
        .or_else(|| edits.scene_content_hash(path))
}

#[cfg(test)]
use super::{mesh_geometry::native_world_mesh_morphed, selection::MeshSelection};
#[cfg(test)]
#[path = "partitioned_modeling_tests.rs"]
mod partitioned_modeling_tests;

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::Path;
    use feathrise_editor_animation_model::data::VertexSource;

    #[test]
    fn join_triangles_on_skinned_glb_records_and_replays_a_metadata_only_edit() {
        use feathrise_editor_animation_model::{data::tests::skin_partition_fixture, resources::Edit};

        let bytes = skin_partition_fixture::original();
        let document = AnimationDocument::from_glb_bytes(Path::new("quad.glb"), bytes.clone()).unwrap();
        let source = GlbStructure::from_bytes(&bytes).unwrap();
        let cancel = AtomicBool::new(false);
        let (mesh, primitives, _) = source_glbs::read_native_mesh_geometry(&source, 0, &cancel).unwrap();
        let read = |glb: &GlbStructure| {
            let data = glb.mesh_editing_data(mesh, &primitives, &cancel).unwrap();
            native_edit_mesh_checked(&primitives, None, Mat4::IDENTITY, Arc::new(data), &cancel).unwrap()
        };
        let world = read(&source);
        assert_eq!(world.faces().len(), 2);
        let (_, joined) = (feathrise_editor_mesh::OPERATIONS.topology.join)(&world, &primitives, &MeshSelection::all(2), 15, &cancel).unwrap();
        let joined = joined.unwrap();
        let change = |next: &mut GlbStructure| apply_topology(next, 0, mesh, &primitives, joined.primitives.clone(), &cancel);
        let mut after = document.edit_mesh_structure_if_changed(0, change).unwrap().expect("面分组改变必须写入历史");
        let saved = after.encode().unwrap();
        GlbStructure::verify_mesh_geometry_transition(&bytes, &saved, 0).unwrap();
        assert_eq!(gltf::binary::Glb::from_slice(&bytes).unwrap().bin, gltf::binary::Glb::from_slice(&saved).unwrap().bin);
        assert_eq!(read(&GlbStructure::from_bytes(&saved).unwrap()).faces().len(), 1);
        assert!(after.edit_mesh_structure_if_changed(0, change).unwrap().is_none());
        let history = Edit::MeshGeometry { node: 0, before: Arc::new(document), after: Arc::new(after.clone()) };
        for (forward, count) in [(false, 2), (true, 1)] {
            history.apply(&mut after, forward).unwrap();
            assert_eq!(read(&GlbStructure::from_bytes(&after.encode().unwrap()).unwrap()).faces().len(), count);
        }
    }

    #[test]
    fn scene_gesture_embeds_the_frozen_external_geometry_and_image() {
        use crate::authoring::source_glbs::{SourceNodeAddress, SourceGlbOperation, surface::{MeshCommitKind, open_node_fixture}};
        use bevy::tasks::block_on;

        struct Fixture(std::path::PathBuf);
        impl Drop for Fixture {
            fn drop(&mut self) {
                if self.0.parent() == Some(std::env::temp_dir().as_path()) {
                    let _ = std::fs::remove_dir_all(&self.0); // 只清理本测试创建的独立目录。
                }
            }
        }
        let nonce = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos();
        let directory = std::env::temp_dir().join(format!("feathrise-scene-gesture-{}-{nonce}", std::process::id()));
        std::fs::create_dir(&directory).unwrap();
        let fixture = Fixture(directory);
        let geometry: Vec<u8> = [0.0_f32, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 1.0, 0.0]
            .into_iter().flat_map(f32::to_le_bytes).collect();
        let image = b"\x89PNG\r\n\x1a\noriginal texture";
        std::fs::write(fixture.0.join("geometry.bin"), &geometry).unwrap();
        std::fs::write(fixture.0.join("texture.png"), image).unwrap();
        let value = serde_json::json!({
            "asset": {"version": "2.0"}, "scene": 0, "scenes": [{"nodes": [0, 1]}],
            "nodes": [{"name": "Mesh", "mesh": 0}, {"name": "Sibling", "mesh": 0}],
            "meshes": [{"primitives": [{"attributes": {"POSITION": 0}, "material": 0}]}],
            "materials": [{"pbrMetallicRoughness": {"baseColorTexture": {"index": 0}}}],
            "textures": [{"source": 0}], "images": [{"uri": "texture.png"}],
            "buffers": [{"uri": "geometry.bin", "byteLength": geometry.len()}],
            "bufferViews": [{"buffer": 0, "byteLength": geometry.len()}],
            "accessors": [{"bufferView": 0, "componentType": 5126, "count": 3,
                "type": "VEC3", "min": [0, 0, 0], "max": [1, 1, 0]}]
        });
        let mut json = serde_json::to_vec(&value).unwrap();
        json.resize(json.len().next_multiple_of(4), b' ');
        let mut original = b"glTF".to_vec();
        original.extend(2_u32.to_le_bytes());
        original.extend((20 + json.len() as u32).to_le_bytes());
        original.extend((json.len() as u32).to_le_bytes());
        original.extend(b"JSON");
        original.extend(json);
        std::fs::write(fixture.0.join("model.glb"), &original).unwrap();

        let source = SourceGlbTarget { path: "model.glb".into(), world: Mat4::IDENTITY,
            node: Some(SourceNodeAddress { scene: 0, index: 0, path: vec!["Mesh".into()].into(), mesh: Some(0) }) };
        let draft = SourceGlbEdits::default();
        let (mesh, primitives, hash) = source_glbs::read_mesh(&fixture.0, &source, &draft).unwrap();
        let (positions, indices) = &primitives[0];
        let mut moved = positions.clone();
        moved[0] += Vec3::Z;
        let scene = open_node_fixture(&fixture.0, &draft, &source).unwrap();
        let candidate = NativeSurfaceCandidate::for_document_test(
            scene.document.clone(), scene.node, mesh, NativeChange::Positions(vec![SourcePrimitivePositionEdit {
                primitive: 0, expected_positions: positions.clone().into(), expected_indices: indices.clone().into(),
                positions: moved.clone().into(), local_linear: Mat3::IDENTITY, affected: vec![0].into(), mirrored: Default::default(), weighted: Default::default(),
            }].into()),
        );
        assert!(block_on(candidate.clone().prepare(Arc::new(AtomicBool::new(true)))).err().unwrap().contains("取消"));

        // 打开后外部资源换代。预览只使用本次会话冻结的几何和贴图，确认却必须拒绝旧版本。
        let cancel = AtomicBool::new(false);
        std::fs::write(fixture.0.join("model.glb"), b"external change").unwrap();
        std::fs::write(fixture.0.join("geometry.bin"), b"changed geometry").unwrap();
        std::fs::write(fixture.0.join("texture.png"), b"changed texture").unwrap();
        let (preview, metadata) = block_on(candidate.prepare(Arc::new(AtomicBool::new(false)))).unwrap().unwrap();
        assert!(Arc::ptr_eq(&preview, &metadata.unwrap()));
        let geometry_snapshot = preview.structure_snapshot().unwrap();
        let geometry_ops = feathrise_editor_mesh_projection::test_glb::geometry_operations();
        feathrise_editor_mesh_projection::test_glb::operations().assets
            .prepare(Some(geometry_ops), &geometry_snapshot, 0, false, &cancel).unwrap();
        assert_eq!(geometry_snapshot.primitive_geometry(0, 0).unwrap().0, moved);
        let confirm = || block_on(feathrise_editor_scene_glb::surface::commit_document(&scene, &fixture.0, &cancel, preview.clone(), MeshCommitKind::Geometry));
        assert!(confirm().err().unwrap().contains("外部修改"));
        std::fs::write(fixture.0.join("model.glb"), &original).unwrap();
        assert!(confirm().err().unwrap().contains("外部资源"));
        std::fs::write(fixture.0.join("geometry.bin"), &geometry).unwrap();
        assert!(confirm().err().unwrap().contains("外部资源"));
        assert!(draft.version("model.glb").is_none());
        std::fs::write(fixture.0.join("texture.png"), image).unwrap();
        let edit = confirm().unwrap();
        let version = edit.after.version("model.glb").unwrap();
        let glb = version.structure().unwrap();
        assert!(Arc::ptr_eq(&preview, &version.mesh_document()) && Arc::ptr_eq(&geometry_snapshot, &glb));
        // 同一共享网格只分叉被移动的节点。目录先更新，树选区、重做和撤销均沿用原会话。
        let copied = glb.node(0).unwrap().mesh.unwrap();
        assert_ne!(copied, mesh);
        assert_eq!(glb.node(1).unwrap().mesh, Some(mesh));
        assert_eq!(glb.primitive_geometry(1, 0).unwrap().0, *positions);
        assert_eq!(source_glbs::read_mesh(&fixture.0, &source, &edit.after).unwrap().0, copied);
        let origin = |mesh: usize, edits: SourceGlbEdits, hash: String| {
            let mut source = source.clone();
            let mut object = scene.input.object.clone();
            let index = Some(mesh as u32);
            source.node.as_mut().unwrap().mesh = index;
            object.key = SceneObjectKey::Placement { index: 0, id: "mesh".into(), mesh: Some(EditorGltfMeshSelection {
                placement_id: "mesh".into(), node_path: vec!["Mesh".into()], mesh_name: String::new(),
                mesh_index: index, node_index: Some(0), valid: true, empty_source_folder: false,
            }) };
            NativeOrigin::Scene { object, source, edits, hash }
        };
        let before = origin(mesh, draft.clone(), hash);
        let after = origin(copied, edit.after.clone(), version.content_hash.clone());
        assert!(before.same_target(&after) && after.same_target(&before));
        let mut wrong = after.clone();
        let NativeOrigin::Scene { source: address, .. } = &mut wrong else { unreachable!() };
        address.node.as_mut().unwrap().scene = 1;
        assert!(!before.same_target(&wrong), "不能跨场景认领复制后的网格");
        let mut wrong = after.clone();
        let NativeOrigin::Scene { source: address, .. } = &mut wrong else { unreachable!() };
        address.world = Mat4::from_translation(Vec3::X);
        assert!(!before.same_target(&wrong), "不能跨摆放姿态认领网格");
        assert!(!before.same_version(&after), "保留会话不能复用旧写回票据");
        assert!(!before.same_target(&origin(copied + 1, edit.after.clone(), version.content_hash.clone())));
        let external = origin(mesh, SourceGlbEdits::default(), "external-change".into());
        assert!(!after.same_target(&external) && !external.same_target(&after));
        assert!(version.has_deferred_geometry());
        // 只有显式导出自包含文件时才打包冻结的外链。
        let bytes = version.preview_bytes().unwrap();
        let gltf = bevy::gltf::gltf::Gltf::from_slice(&bytes).unwrap();
        assert!(gltf.images().all(|image| matches!(image.source(),
            bevy::gltf::gltf::image::Source::Uri { uri: "data:image/png;base64,iVBORw0KGgpvcmlnaW5hbCB0ZXh0dXJl", .. })));
        assert_eq!(std::fs::read(fixture.0.join("model.glb")).unwrap(), original);
        assert_eq!(std::fs::read(fixture.0.join("texture.png")).unwrap(), image);
        let (committed, _) = source_glbs::edit(&fixture.0, &draft, source.clone(),
            SourceGlbOperation::PreparedMesh(edit.clone())).unwrap().unwrap();
        assert!(committed.verify_current(&edit.after).is_ok(),
            "正式事务必须采用显示候选已经生成的同一作者版本");
    }

    #[test]
    fn candidate_validation_rejects_truncated_or_mismatched_primitives() {
        let primitives = vec![
            (vec![Vec3::ZERO, Vec3::X, Vec3::Y], vec![0, 1, 2]),
            (vec![Vec3::ZERO, Vec3::X, Vec3::Y], vec![0, 1, 2]),
        ];
        let positions = primitives.iter().map(|(points, _)| points.clone()).collect::<Vec<_>>();
        let transforms = (0..2).map(|_| NativePositionTransform {
            local_linear: Mat3::IDENTITY, affected: vec![0, 1], mirrored: Vec::new(), weighted: Vec::new(),
        }).collect::<Vec<_>>();
        assert!(validate_positions(&primitives, &positions, &transforms).is_ok());
        assert!(validate_positions(&primitives, &positions[..1], &transforms).is_err());
        assert!(validate_positions(&primitives, &positions, &transforms[..1]).is_err());
        let mut bad_transform = transforms.clone();
        bad_transform[1].affected.push(3);
        assert!(validate_positions(&primitives, &positions, &bad_transform).is_err());

        let topology = primitives.iter().map(|(points, indices)| NativePrimitiveTopology {
            faces: vec![],
            vertices: (0..points.len()).map(VertexSource::Original).collect(),
            positions: points.clone(), indices: indices.clone(),
        }).collect::<Vec<_>>();
        assert!(validate_topology(&primitives, &topology).is_ok());
        assert!(validate_topology(&primitives, &topology[..1]).is_err());
        let mut bad_topology = topology.clone();
        bad_topology[1].indices[2] = 3;
        assert!(validate_topology(&primitives, &bad_topology).is_err());
    }
}
