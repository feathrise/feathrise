//! 复用内置网格编码器构造标准几何，再移植到引用 GLB 的现有场景。

use crate::mesh_properties;
use bevy::prelude::Vec3;
use feathrise_editor_animation_model::data::{GlbParent, GlbStructure};
use feathrise_editor_scene_model::source_glbs::SourceMeshProperties;
use feathrise_scene_content::{SceneId, ScenePlacementAssetTarget, ScenePlacementRecord, ScenePlacementsAsset};
use feathrise_scene_glb::write_scene_placements_glb;

// 临时几何也会经过场景作者配方校验，必须有合法的场景标识。移植时只复制网格节点。
pub fn primitive_glb(placements: Vec<ScenePlacementRecord>) -> Result<Vec<u8>, String> {
    let seed = ScenePlacementsAsset {
        scene_id: SceneId::parse("primitive")?, placements, ..Default::default()
    };
    write_scene_placements_glb(&seed, "primitive.glb", None)
}

pub fn add(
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
    let label = mesh_label(&shape);
    let name = document.new_mesh_name(parent, label)?;
    let geometry = shape.editable_geometry().ok_or("新建网格缺少作者拓扑")?;
    let bytes = primitive_glb(vec![ScenePlacementRecord {
        id: name, asset_path: String::new(), asset_target: shape, editor: Default::default(),
        collision_layer: Default::default(), mesh_lod: None, terrain_binding: None, terrain_patch: None, building_preset_id: None, courtyard: None,
        translation: local.to_array(), height_mode: Default::default(), terrain_offset: 0.0,
        yaw_degrees: 0.0, scale: [1.0; 3],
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
    let properties = SourceMeshProperties { collision: Some(collision), ..Default::default() };
    mesh_properties::write(properties, document, index)
}

/// 创建工具和源节点应写入相同的名称。
pub fn mesh_label(target: &ScenePlacementAssetTarget) -> &'static str {
    if matches!(target, ScenePlacementAssetTarget::EditableMesh { geometry, .. } if geometry.is_open()) {
        "平面"
    } else { "立方体" }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn scene_reference_is_rejected_before_primitive_insertion() {
        let mut document = GlbStructure::from_bytes(&primitive_glb(Vec::new()).unwrap()).unwrap();
        let before = document.encode().unwrap();
        let scene = ScenePlacementAssetTarget::Scene {
            collision: false,
            animation_controller: None,
        };
        assert!(add(&mut document, GlbParent::Scene(0), scene, Vec3::ZERO).is_err());
        assert_eq!(document.encode().unwrap(), before);
    }
}
