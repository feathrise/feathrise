//! 复用内置网格编码器构造标准几何，再移植到引用 GLB 的现有场景。

use super::{GlbParent, GlbStructure, SourceMeshProperties, Vec3};
use feathrise_scene_content::{
    SceneId, ScenePlacementAssetTarget, ScenePlacementRecord, ScenePlacementsAsset, write_scene_placements_glb,
};

// 临时几何也会经过场景作者配方校验，必须有合法的场景标识。移植时只复制网格节点。
fn primitive_glb(placements: Vec<ScenePlacementRecord>) -> Result<Vec<u8>, String> {
    let seed = ScenePlacementsAsset {
        scene_id: SceneId::parse("primitive")?, placements, ..Default::default()
    };
    write_scene_placements_glb(&seed, "primitive.glb", None)
}

pub(crate) fn add(
    document: &mut GlbStructure,
    parent: GlbParent,
    shape: ScenePlacementAssetTarget,
    local: Vec3,
) -> Result<(), String> {
    let (ScenePlacementAssetTarget::Cuboid { collision, .. }
        | ScenePlacementAssetTarget::EditableMesh { collision, .. }) = &shape
    else {
        return Err("源 GLB 只能新建立方体或平面".into());
    };
    let collision = *collision;
    let label = crate::authoring::basic_shapes::creation_label(&shape);
    let name = document.new_mesh_name(parent, label)?;
    let geometry = shape.editable_geometry().ok_or("新建网格缺少作者拓扑")?;
    let bytes = primitive_glb(vec![ScenePlacementRecord {
        id: name, asset_path: String::new(), asset_target: shape, editor: Default::default(),
        collision_layer: Default::default(), mesh_lod: None, terrain_binding: None, terrain_patch: None, building_preset_id: None, courtyard: None,
        translation: local.to_array(), height_mode: Default::default(), terrain_offset: 0.0,
        yaw_degrees: 0.0, scale: [1.0; 3], water_surfaces: Vec::new(),
    }])?;
    let mut seed = GlbStructure::from_bytes(&bytes)?;
    let (node, mesh) = seed
        .children(GlbParent::Scene(0))?
        .into_iter()
        .find_map(|node| node.mesh.map(|mesh| (node, mesh)))
        .ok_or("新网格未编码到 GLB")?;
    // 主场景编码器只命名摆放节点；引用 GLB 还需要把网格名写进实际网格数据。
    seed.rename_mesh(mesh, &node.name)?;
    // 保留标准几何、材质与节点变换；临时场景的摆放身份不进入外部 GLB。
    seed.clear_node_extras(node.index)?;
    seed.set_author_topology(node.index, &geometry)?;
    let index = seed.transfer_node_to(node.index, document, parent)?;
    SourceMeshProperties { collision: Some(collision), ..Default::default() }.write(document, index)
}

#[cfg(test)]
mod tests {
    use super::*;
    use super::super::{Mat4, SourceGlbEdits, SourceGlbOperation, SourceGlbTarget};
    use feathrise_editor_animation_model::{data::AnimationDocument, resources::Edit};
    use std::sync::Arc;

    struct SourceFixture(std::path::PathBuf);

    impl SourceFixture {
        fn new(bytes: &[u8]) -> Self {
            let root = std::env::temp_dir().canonicalize().unwrap();
            let serial = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos();
            let path = root.join(format!("feathrise-source-primitives-{}-{serial}.glb", std::process::id()));
            std::fs::write(&path, bytes).unwrap();
            Self(path)
        }
    }

    impl Drop for SourceFixture {
        fn drop(&mut self) { let _ = std::fs::remove_file(&self.0); }
    }

    #[test]
    fn source_glb_primitives_keep_existing_nodes_and_store_standard_geometry() {
        let bytes = primitive_glb(Vec::new()).unwrap();
        let mut document = GlbStructure::from_bytes(&bytes).unwrap();
        let scene = GlbParent::Scene(0);
        let folder = document.create_folder(scene, "既有文件夹").unwrap();
        let source = SourceFixture::new(&document.encode().unwrap());
        let root = source.0.parent().unwrap();
        let relative = source.0.file_name().unwrap().to_str().unwrap().to_owned();
        let plane_local = Vec3::new(-4.0, 3.5, 2.0);
        let reference = Mat4::from_translation(Vec3::new(13.0, -5.0, 24.0));
        let mut edits = SourceGlbEdits::default();
        for (plane, world_center) in [(false, None), (true, Some(reference.transform_point3(plane_local)))] {
            let target = SourceGlbTarget { path: relative.clone(), node: None, world: reference };
            let shape = crate::ui::terrain_objects::tree_shape_target(plane).unwrap();
            edits = super::super::edit(root, &edits, target, SourceGlbOperation::AddPrimitive { shape, world_center })
                .unwrap().unwrap().0;
        }

        let bytes = &edits.version(&relative).unwrap().encoded_bytes().unwrap();
        let standard = bevy::gltf::gltf::Gltf::from_slice(bytes).unwrap();
        let names = ["立方体", "平面"];
        assert_eq!(standard.meshes().count(), names.len(), "两种形状都是标准 GLB 可读取的网格");
        for (mesh, name) in standard.meshes().zip(names) {
            assert_eq!(mesh.name(), Some(name), "外部 GLB 稳定引用需要网格数据拥有自己的显式名称");
        }
        let saved = GlbStructure::from_bytes(bytes).unwrap();
        assert!(saved.node(folder).unwrap().folder, "原有节点不参与重新编号");
        let shapes = saved.children(scene).unwrap().into_iter().filter(|node| node.mesh.is_some())
            .collect::<Vec<_>>();
        assert_eq!(shapes.iter().map(|node| node.name.as_str()).collect::<Vec<_>>(), names);
        // 偏移引用中的立方体使用文件原点，平面仍执行世界中心到本地的换算。
        for (node, local) in shapes.into_iter().zip([Vec3::ZERO, plane_local]) {
            let part = saved.primitive_geometry(node.index, 0).unwrap();
            let editing = saved.mesh_editing_data(node.mesh.unwrap(), &[part], &std::sync::atomic::AtomicBool::new(false)).unwrap();
            assert!(!editing.stale);
            assert_eq!(editing.faces.len(), if local == Vec3::ZERO { 6 } else { 1 });
            assert!(editing.faces.iter().all(|f| f.boundary.len() == 4 && f.triangles.len() == 2));
            assert_eq!(saved.node_transform(node.index).unwrap().translation, local);
            assert_eq!(SourceMeshProperties::read(&saved, node.index).unwrap().collision, Some(true));
        }
    }

    #[test]
    fn standalone_glb_primitive_draft_saves_and_undoes_against_current_disk() {
        let blank = primitive_glb(Vec::new()).unwrap();
        let mut seed = GlbStructure::from_bytes(&blank).unwrap();
        let scene = seed.ensure_scene_zero().unwrap();
        let folder = seed.create_folder(scene, "原有文件夹").unwrap();
        let original_children = seed.children(scene).unwrap();
        let original = seed.encode().unwrap();
        let source = SourceFixture::new(&original);
        let before = Arc::new(AnimationDocument::load(&source.0).unwrap());
        let after = Arc::new(before.edit_structure(|doc| {
            let parent = doc.ensure_scene_zero()?;
            add(doc, parent, crate::ui::terrain_objects::tree_shape_target(false).unwrap(), Vec3::ZERO)
        }).unwrap());
        assert!(after.has_structure_draft());
        assert!(after.disk_unchanged(&source.0).unwrap());
        assert_eq!(std::fs::read(&source.0).unwrap(), original);

        seed.rename_node(folder, "其他编辑器改名").unwrap();
        let external = seed.encode().unwrap();
        std::fs::write(&source.0, &external).unwrap();
        assert!(after.save_rebased(&source.0).is_err());
        assert_eq!(std::fs::read(&source.0).unwrap(), external);
        std::fs::write(&source.0, original).unwrap();

        let history = Edit::Structure { before, after: after.clone(), origin: feathrise_editor_animation_model::resources::StructureOrigin::General };
        let mut saved = after.save_rebased(&source.0).unwrap();
        assert!(!saved.has_structure_draft());
        let read = || GlbStructure::from_bytes(&std::fs::read(&source.0).unwrap()).unwrap();
        let saved_children = read().children(scene).unwrap();
        let (cube, previous) = saved_children.split_last().unwrap();
        assert!(cube.mesh.is_some());
        assert_eq!(previous, original_children.as_slice());
        history.apply(&mut saved, false).unwrap();
        assert!(saved.disk_unchanged(&source.0).unwrap());
        assert_eq!(read().children(scene).unwrap(), saved_children);
        saved.save_rebased(&source.0).unwrap();
        assert_eq!(read().children(scene).unwrap(), original_children);
    }
}
