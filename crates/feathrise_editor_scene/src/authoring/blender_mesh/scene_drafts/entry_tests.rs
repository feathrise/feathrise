//! 语料来自本轮真实 Blender 两种入口。输入只读，二次写盘始终使用测试独占的目录。
use super::*;
use feathrise_editor_animation_model::data::{GlbParent, GlbStructure};
use std::sync::atomic::AtomicBool;

fn corpus() -> PathBuf {
    PathBuf::from(std::env::var_os("FEATHRISE_GLB_ENTRY_FIXTURE").expect("需要场景 2 交替编辑夹具"))
}

#[test]
#[ignore = "需要场景 2 和在 Blender 编辑过的主 GLB"]
fn editor_reopens_blender_output_and_reorders_scene_placements_without_changing_references() {
    let fixture = Fixture::new();
    let relative = "scenes/2/scene.glb";
    let read = |path| block_on((SCENE_IO.read_main_scene_glb)(path, relative.into())).unwrap();
    let original = read(corpus().join("assets").join(relative));
    let mut file = read(corpus().join("2/已编辑.glb"));
    assert_ne!(original.digest, file.digest);
    let saved = file.bytes.clone();
    let source = GlbStructure::from_bytes(&saved).unwrap();
    block_on(file.prepare_adoption());
    let mut draft = test_heightfield_draft(Arc::new(vec![0; 121]));
    let scene = original.placements.scene_id.clone();
    draft.scene_id = scene.clone();
    draft.folder = "scenes/2".into();
    draft.placement_glb_hash = Some(original.digest.clone());
    draft.source_glb_edits = SourceGlbEdits::for_scene(relative.into(), original.digest, original.external)
        .with_placement_basis(original.placement_basis);
    draft.placements = original.placements;
    assert_eq!(draft.placements_path(), relative);
    let mut world = World::new();
    world.init_resource::<SceneEditorState>();
    world.init_resource::<Messages<feathrise_scene::ScenePlacementRebuildRequest>>();
    world.insert_resource(EditorAuthoringSession { draft: Some(draft), ..default() });
    let mut history = HistoryPreparation::default();
    let mut file = Some(file);
    wait(|| poll_main_file(&mut world, &scene, relative, &mut file, &mut history, |_| Ok(())));
    let draft = world.resource::<EditorAuthoringSession>().draft.as_ref().unwrap();
    assert_eq!(draft.placement_glb_hash, Some(bytes_hash(&saved)));
    assert_eq!(draft.motion.foreign_clip_count() + draft.motion.clip_count(), 1);
    let mut desired = draft.placements.clone();
    let id = source.json()["nodes"][1]["extras"]["feathrise_id"].as_str().unwrap();
    let actor = desired.placements.iter_mut().find(|record| record.id == id).unwrap();
    Arc::make_mut(&mut actor.editor).name = "往返后的场景对象".into();
    desired.placements.reverse();
    let updated = feathrise_scene_glb::replace_scene_author_placements(&saved, relative, &desired).unwrap().unwrap();
    let path = fixture.0.join(relative);
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::write(&path, &updated).unwrap();
    let reopened = read(path);
    assert_eq!(reopened.placements.placements, desired.placements);
    let final_doc = GlbStructure::from_bytes(&reopened.bytes).unwrap();
    for key in ["animations", "meshes", "materials", "accessors"] {
        assert_eq!(source.json()[key], final_doc.json()[key], "{key}");
    }
    let actor = &final_doc.json()["nodes"][1];
    assert_eq!(actor["name"], "往返后的场景对象");
    assert_eq!(actor["extras"]["feathrise_id"], id);
    assert_eq!(actor["extras"]["feathrise_collision"], true);
    assert_eq!(actor["extras"]["feathrise_motion_collider"], source.json()["nodes"][1]["extras"]["feathrise_motion_collider"]);
}

#[test]
#[ignore = "需要模型文件和单件摆放两条真实出件及含 Mixamo 骨骼的模型"]
fn editor_accepts_identical_file_and_placement_exports_and_protects_skin_and_collision() {
    use source_glbs::SourceNodeAddress;
    let fixture = Fixture::new();
    let file = std::fs::read(corpus().join("独立-123-文件/scene.glb")).unwrap();
    let placed = std::fs::read(corpus().join("独立-123-摆放/scene.glb")).unwrap();
    assert_eq!(bytes_hash(&file), bytes_hash(&placed));
    let character = std::fs::read(corpus().join("assets/gltf/角色-沈照雪/沈照雪_带Mixamo骨骼.glb")).unwrap();
    for (name, bytes, node) in [("model.glb", file, 0), ("hero.glb", character, 64)] {
        let path = fixture.0.join(name);
        std::fs::write(&path, &bytes).unwrap();
        let source = GlbStructure::from_bytes(&bytes).unwrap();
        let target = SourceGlbTarget { path: name.into(), world: Mat4::IDENTITY, node: Some(SourceNodeAddress {
            scene: 0, index: node, mesh: source.node(node).unwrap().mesh.map(|id| id as u32),
            path: source.node_path_in_scene(0, node).unwrap().into(),
        }) };
        let (renamed, _) = source_glbs::edit(&fixture.0, &SourceGlbEdits::default(), target.clone(),
            SourceGlbOperation::Rename { name: "重开后改名".into(), expected_hash: None }).unwrap().unwrap();
        let digest = save_sources(&fixture.0, vec![renamed]).unwrap();
        let updated = std::fs::read(&path).unwrap();
        assert_eq!(digest, bytes_hash(&updated));
        let mut next = GlbStructure::from_bytes(&updated).unwrap();
        assert_eq!(next.json()["nodes"][node]["name"], "重开后改名");
        assert!(source_glbs::edit(&fixture.0, &SourceGlbEdits::default(), target,
            SourceGlbOperation::Rename { name: "旧路径不可复用".into(), expected_hash: None }).is_err());
        for key in ["animations", "skins", "meshes", "materials", "accessors"] {
            assert_eq!(source.json()[key], next.json()[key], "{key}");
        }
        let folder = next.create_folder(GlbParent::Scene(0), "收纳").unwrap();
        let before = next.encode().unwrap();
        let result = next.move_node(node, GlbParent::Node(folder));
        if node == 64 {
            assert!(result.is_err(), "普通层级移动不得绕过骨骼工具");
            assert_eq!(bytes_hash(&next.encode().unwrap()), bytes_hash(&before));
            continue;
        }
        result.unwrap();
        assert!(next.remove_empty_folder(folder).is_err());
        next.move_node(node, GlbParent::Scene(0)).unwrap();
        next.remove_empty_folder(folder).unwrap();
        let mut copy = GlbStructure::from_bytes(&updated).unwrap();
        let clone = copy.copy_subtrees_from(&next, &[node], GlbParent::Scene(0), &fixture.0, &AtomicBool::new(false)).unwrap()[0];
        assert_ne!(clone, node);
        let data = copy.json();
        assert_eq!(data["nodes"][clone]["extras"]["feathrise_mesh_properties"]["collision"], true);
        for (index, owner) in [node, clone].into_iter().enumerate() {
            let channels = data["animations"][index]["channels"].as_array().unwrap();
            assert!(!channels.is_empty() && channels.iter().all(|channel| channel["target"]["node"] == owner));
        }
    }
}
