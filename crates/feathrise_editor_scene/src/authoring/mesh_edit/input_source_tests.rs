//! 来源身份、节点换代和精度回归，使用与实际入口相同的文档准备函数。

use super::*;
use super::session::{direct_identity_matches, NativeFrame};
use crate::{authoring::source_glbs::{self, SourceGlbEdits, SourceGlbOperation, SourceGlbTarget, SourceNodeAddress},
    ui::scene_context_menu::{SceneObjectKey, SceneObjectTarget}};

#[test]
fn pending_file_entry_binds_the_first_document_and_rejects_a_replaced_selection() {
    use crate::ui::asset_preview::gltf_tree::TreeItemBinding;
    use feathrise_editor_animation_model::data::AnimationDocument;
    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../feathrise_editor_animation/tests/fixtures/animation_preview");
    let path = root.join("skinned_rig.glb");
    let mut request = FileSelection {
        binding: TreeItemBinding { asset_root: root, path: "skinned_rig.glb".into(),
            tab: 1, generation: 1, revision: 1 },
        node: 0, document: None,
    };
    let mut current = request.clone();
    assert!(request.keep_current(&current));
    current.document = Some(Arc::new(AnimationDocument::load(&path).unwrap()));
    assert!(request.keep_current(&current));
    current.binding.revision += 1; // 折叠树分组不换文档。
    assert!(request.keep_current(&current));
    for change in 0..5 {
        let mut other = current.clone();
        match change {
            0 => other.node += 1,
            1 => other.binding.tab += 1,
            2 => other.binding.generation += 1,
            3 => other.document = None,
            _ => other.document = Some(Arc::new(AnimationDocument::load(&path).unwrap())),
        }
        assert!(!request.keep_current(&other));
    }
}

#[test]
fn direct_scene_ticket_includes_frozen_external_resources_and_prefers_draft() {
    struct Fixture(std::path::PathBuf);
    impl Drop for Fixture {
        fn drop(&mut self) {
            if self.0.parent() == Some(std::env::temp_dir().as_path()) {
                let _ = std::fs::remove_dir_all(&self.0); // 只回收本测试成功创建的临时目录。
            }
        }
    }
    let suffix = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos();
    let path = std::env::temp_dir().join(format!("feathrise-direct-scene-ticket-{}-{suffix}", std::process::id()));
    std::fs::create_dir(&path).unwrap();
    let fixture = Fixture(path);
    let source = fixture.0.join("source.glb");
    let image = fixture.0.join("surface.png");
    let mut json = br#"{"asset":{"version":"2.0"},"scene":0,"scenes":[{"nodes":[0]}],"nodes":[{"name":"Original"}],"images":[{"uri":"surface.png"}]}"#.to_vec();
    json.resize(json.len().next_multiple_of(4), b' ');
    let mut bytes = b"glTF".to_vec();
    bytes.extend(2_u32.to_le_bytes());
    bytes.extend((20 + json.len() as u32).to_le_bytes());
    bytes.extend((json.len() as u32).to_le_bytes());
    bytes.extend(b"JSON");
    bytes.extend(json);
    std::fs::write(&source, &bytes).unwrap();
    std::fs::write(&image, b"original image").unwrap();
    let file_hash = feathrise_scene_content::authoring_io::bytes_hash(&bytes);
    let (_, frozen, external) = source_glbs::freeze_source(&fixture.0, &SourceGlbEdits::default(), "source.glb").unwrap();
    let scene = SourceGlbEdits::for_scene("source.glb".into(), file_hash.clone(), external);
    assert_ne!(frozen, file_hash);
    assert_eq!(direct_scene_content_hash(&scene, "source.glb"), Some(frozen.clone()));
    assert_eq!(direct_scene_content_hash(&scene, "other.glb"), None);
    assert_eq!(direct_scene_content_hash(&SourceGlbEdits::default(), "source.glb"), None);

    // 外链在磁盘换代时交互票据仍固定，后台冻结必须拒绝新旧版本混用。
    std::fs::write(&image, b"changed image").unwrap();
    assert_eq!(direct_scene_content_hash(&scene, "source.glb"), Some(frozen.clone()));
    assert!(source_glbs::freeze_source(&fixture.0, &scene, "source.glb").is_err());
    std::fs::write(&image, b"original image").unwrap();
    let target = SourceGlbTarget {
        path: "source.glb".into(), world: Mat4::IDENTITY,
        node: Some(SourceNodeAddress { scene: 0, index: 0, path: vec!["Original".into()].into(), mesh: None }),
    };
    let (draft, _) = source_glbs::edit(&fixture.0, &scene, target,
        SourceGlbOperation::Rename { name: "Changed".into(), expected_hash: Some(frozen.clone()) }).unwrap().unwrap();
    let (_, draft_hash, _) = source_glbs::freeze_source(&fixture.0, &draft, "source.glb").unwrap();
    assert_ne!(draft_hash, frozen);
    assert_eq!(direct_scene_content_hash(&draft, "source.glb"), Some(draft_hash));
}

#[test]
fn direct_source_requires_the_selected_scene_instance_and_parent() {
    let scene = feathrise_scene_content::SceneId::parse("TEST").unwrap();
    let record: feathrise_scene_content::ScenePlacementRecord = serde_json::from_value(serde_json::json!({
        "id":"mesh", "asset_path":"scene.glb",
        "asset_target":{"kind":"primitive","mesh":0,"primitive":0},
        "translation":[0,0,0], "yaw_degrees":0, "scale":[1,1,1]
    })).unwrap();
    let instance = feathrise_scene::ScenePlacementInstance::new(&scene, &record);
    let root = Entity::from_raw_u32(1).unwrap();
    let other = Entity::from_raw_u32(2).unwrap();
    assert!(direct_identity_matches(&scene, &record, root, &instance, root));
    assert!(!direct_identity_matches(&scene, &record, root, &instance, other));
    assert!(!direct_identity_matches(&feathrise_scene_content::SceneId::parse("OTHER").unwrap(),
        &record, root, &instance, root));
    let mut replaced = record.clone();
    replaced.asset_path = "different.glb".into();
    assert!(!direct_identity_matches(&scene, &replaced, root, &instance, root));
    replaced = record.clone();
    replaced.id = "other".into();
    assert!(!direct_identity_matches(&scene, &replaced, root, &instance, root));
}

#[test]
fn scene_save_requires_the_frozen_node_entity_world_and_source_version() {
    let origin = NativeOrigin::Scene {
        object: SceneObjectTarget {
            scene_id: feathrise_scene_content::SceneId::parse("MAP-native-save").unwrap(),
            revision: 1, key: SceneObjectKey::Placement { index: 0, id: "a".into(), mesh: None },
            name: "对象".into(), hidden: false, locked: false, copyable: true,
        },
        source: SourceGlbTarget { path: "gltf/a.glb".into(), node: None, world: Mat4::IDENTITY },
        edits: SourceGlbEdits::default(), hash: "version-a".into(),
    };
    let entity = Entity::from_raw_u32(1).unwrap();
    let target = NativeTarget { origin: origin.clone(), root: entity, node: 2, entity, world: Mat4::IDENTITY,
        source: None, pending_commit: None };
    let mut frame = NativeFrame { origin, root: entity, node: 2, entity, world: Mat4::IDENTITY,
        busy: false, projection: Projection::Ready };
    assert!(frame.matches_target(&target));
    frame.root = Entity::from_raw_u32(2).unwrap();
    assert!(!frame.matches_target(&target));
    frame.root = entity;
    frame.node = 3;
    assert!(!frame.matches_target(&target));
    frame.node = 2;
    frame.entity = Entity::from_raw_u32(2).unwrap();
    assert!(!frame.matches_target(&target));
    frame.entity = entity;
    frame.world = Mat4::from_translation(Vec3::X);
    assert!(!frame.matches_target(&target));
    frame.world = Mat4::IDENTITY;
    if let NativeOrigin::Scene { hash, .. } = &mut frame.origin { *hash = "version-b".into(); }
    assert!(!frame.matches_target(&target));
}

#[test]
fn scene_entry_and_save_reject_a_changed_source_node_address() {
    let origin = NativeOrigin::Scene {
        object: SceneObjectTarget {
            scene_id: feathrise_scene_content::SceneId::parse("MAP-native-entry").unwrap(),
            revision: 1, key: SceneObjectKey::Placement { index: 0, id: "a".into(), mesh: None },
            name: "对象".into(), hidden: false, locked: false, copyable: true,
        },
        source: SourceGlbTarget { path: "gltf/a.glb".into(), world: Mat4::IDENTITY,
            node: Some(SourceNodeAddress { scene: 1, index: 2, path: vec!["Body".into()].into(), mesh: Some(3) }) },
        edits: SourceGlbEdits::default(), hash: "same-version".into(),
    };
    let entity = Entity::from_raw_u32(1).unwrap();
    let target = NativeTarget { origin: origin.clone(), root: entity, node: 2, entity, world: Mat4::IDENTITY,
        source: None, pending_commit: None };
    let mut frame = NativeFrame { origin, root: entity, node: 2, entity, world: Mat4::IDENTITY,
        busy: false, projection: Projection::Ready };
    let entry = frame.scene_entry().unwrap();
    assert!(frame.matches_scene_entry_source(&entry) && frame.matches_target(&target));

    // 节点地址变化时，即使文件摘要、根实体及世界矩阵未变，也不能认领旧输入或保存。
    for change in 0..6 {
        let NativeOrigin::Scene { source, .. } = &mut frame.origin else { unreachable!() };
        *source = entry.source.clone();
        match change {
            0 => source.node.as_mut().unwrap().scene += 1,
            1 => source.node.as_mut().unwrap().index += 1,
            2 => source.node.as_mut().unwrap().path = vec!["Other".into()].into(),
            3 => source.node.as_mut().unwrap().mesh = Some(4),
            4 => source.node = None,
            _ => source.world = Mat4::from_translation(Vec3::X),
        }
        assert!(!frame.matches_scene_entry_source(&entry));
        assert!(!frame.matches_target(&target));
    }
}

#[test]
fn recipe_file_enters_native_geometry_before_any_gesture_and_keeps_submillimeter_edits() {
    use feathrise_editor_mesh_model::ElementTransform;
    use feathrise_editor_mesh::OPERATIONS;
    use feathrise_editor_animation_model::data::{AnimationDocument, GlbStructure};
    use feathrise_scene_content::{SCENE_SCHEMA_VERSION, ScenePlacementsAsset, ScenePlacementAssetTarget};
    use feathrise_scene_glb::{read_scene_placements, write_scene_placements_glb};
    let scene: ScenePlacementsAsset = serde_json::from_value(serde_json::json!({
        "scene_id":"SCENE-native-edit","schema_version":SCENE_SCHEMA_VERSION,
        "placements":[{"id":"cube","asset_target":ScenePlacementAssetTarget::DEFAULT_CUBOID,
            "translation":[0,0,0],"yaw_degrees":0,"scale":[1,1,1]}]
    })).unwrap();
    let bytes = write_scene_placements_glb(&scene, "scene.glb", None).unwrap();
    let document = Arc::new(AnimationDocument::from_glb_bytes(std::path::Path::new("scene.glb"), bytes.clone()).unwrap());
    let mut state = MeshEditState::default();
    state.set_model_target_for_test(document.clone(), Entity::PLACEHOLDER, 1, Entity::PLACEHOLDER, Mat4::IDENTITY);
    let Some(EditTarget::Native(target)) = state.core.target else { unreachable!() };
    let cancel = Arc::new(AtomicBool::new(false));
    let (source, mesh) = super::super::native_source::NativeSource::from_document(
        &document, target.origin, 1, Mat4::IDENTITY, &cancel).unwrap();
    assert_eq!((mesh.vertices.len(), mesh.edges().len(), mesh.faces().len()), (8,12,6));
    assert_eq!(mesh.source_faces().len(), 12);
    let edit = |delta| {
        let (points, transforms) = (OPERATIONS.transform)(&source.primitives, &mesh, &MeshSelection::single(0), source.world,
            ElementTransform::Move(delta), &[], &Default::default()).unwrap();
        let change = source.position_change(points, transforms).unwrap();
        change.edit_document(&document, 1, source.mesh, &cancel).unwrap()
    };
    assert!(edit(Vec3::ZERO).is_none());
    assert!(document.scene_author_mesh_node(1).unwrap().is_some());
    let delta = Vec3::X * 0.000125;
    let saved = edit(delta).unwrap().encode().unwrap();
    let glb = GlbStructure::from_bytes(&saved).unwrap();
    let (_, parts, _, editing) = source_glbs::read_editable_geometry(&glb, 1, &cancel).unwrap();
    let reloaded = super::super::mesh_geometry::native_edit_mesh(&parts, None, Mat4::IDENTITY, editing).unwrap();
    assert_eq!(reloaded.vertices[0], mesh.vertices[0] + delta);
    assert_eq!(&reloaded.vertices[1..], &mesh.vertices[1..]);
    assert_eq!(reloaded.faces(), mesh.faces());
    assert!(!read_scene_placements(&saved, "scene.glb").unwrap().placements[0].asset_target.is_builtin_mesh());
    assert_eq!(document.disk_bytes().as_ref(), bytes);
}
