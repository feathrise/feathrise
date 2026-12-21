//! 通过正式 GLB 插件的解码入口，对比 Bevy 实际加载的网格及场景采用所需的范围。
use super::{mesh_equivalence::begin_content, test_glb};
use bevy::{asset::io::embedded::EmbeddedAssetRegistry, camera::primitives::Aabb, gltf::Gltf, prelude::*};
use feathrise_editor_animation_model::data::GlbStructure;
use feathrise_editor_glb_model::geometry::GeometryOperations;
use feathrise_editor_mesh_projection_model::mesh_equivalence::MeshVersions;
use std::sync::atomic::AtomicBool;
use bevy::mesh::{Indices, VertexAttributeValues};
use feathrise_editor_animation_model::data::tests::skin_partition_fixture::original;
use serde_json::{Value, json};

fn from_fixture(glb: &mut gltf::binary::Glb, json: &Value) -> Result<Mesh, String> {
    glb.json = serde_json::to_vec(json).unwrap().into();
    let draft = GlbStructure::from_bytes(&glb.to_vec().unwrap()).unwrap();
    let decode = test_glb::geometry_operations().decode;
    Ok(decode(&draft, 0, false, &AtomicBool::new(false))?.meshes.pop().unwrap())
}

#[test]
fn shared_buffers_match_bevy_loader_and_rest_pose_does_not_strip_the_source() {
    let (app, _asset, handle) = test_glb::loaded();
    let loaded = app.world().resource::<Assets<Mesh>>().get(&handle).unwrap();
    let draft = GlbStructure::from_bytes(&original()).unwrap();
    let cancel = AtomicBool::new(false);
    let operations = *app.world().resource::<GeometryOperations>();
    let rest = (operations.decode)(&draft, 0, true, &cancel).unwrap().meshes.pop().unwrap();
    assert!(!rest.contains_attribute(Mesh::ATTRIBUTE_JOINT_INDEX));
    assert!(!rest.contains_attribute(Mesh::ATTRIBUTE_JOINT_WEIGHT));
    let decoded = (operations.decode)(&draft, 0, false, &cancel).unwrap();
    assert_eq!(decoded.bounds, [Aabb::from_min_max(Vec3::ZERO, Vec3::new(1., 1., 0.))]);
    let current = decoded.meshes.into_iter().next().unwrap();
    let version = MeshVersions { original: 1, candidate: 1, barrier: 0 };
    let mut proof = begin_content(loaded, &current, version).unwrap();
    assert!(proof.advance(loaded, &current, version, usize::MAX).unwrap());
    let assets = crate::operations().assets;
    assert!(assets.prepare(Some(operations), &draft, 0, false, &AtomicBool::new(true)).is_err());
    assert!(assets.prepare(None, &draft, 0, false, &cancel).is_err(), "缺少插件不能发布空图元或绕过正式解码");
}

#[test]
fn preserves_morph_and_index_layout_and_rejects_invalid_accessors() {
    let bytes = original();
    let mut glb = gltf::binary::Glb::from_slice(&bytes).unwrap();
    let mut json: Value = serde_json::from_slice(&glb.json).unwrap();
    // 交错存储整型 UV 和 RGB，验证渲染属性按加载器规则归一化，并补齐不透明 Alpha。
    let bin = glb.bin.as_mut().unwrap().to_mut();
    let offset = bin.len();
    bin.extend([255_u8, 0, 0, 0, 0, 255, 0, 0].repeat(4));
    json["buffers"][0]["byteLength"] = json!(bin.len());
    json["bufferViews"].as_array_mut().unwrap().push(
        json!({"buffer":0, "byteOffset":offset, "byteLength":32, "byteStride":8}));
    json["accessors"].as_array_mut().unwrap().extend([
        json!({"bufferView":5, "componentType":5121, "type":"VEC2", "count":4, "normalized":true}),
        json!({"bufferView":5, "byteOffset":4, "componentType":5121, "type":"VEC3", "count":4, "normalized":true}),
    ]);
    let mesh = &mut json["meshes"][0];
    mesh["extras"] = json!({"targetNames":["抬手"]});
    mesh["primitives"][0]["attributes"]["NORMAL"] = json!(0);
    mesh["primitives"][0]["attributes"]["TEXCOORD_1"] = json!(5);
    mesh["primitives"][0]["attributes"]["COLOR_0"] = json!(6);
    mesh["primitives"][0]["targets"] = json!([{"POSITION":0}]);
    let mesh = from_fixture(&mut glb, &json).unwrap();
    assert!(matches!(mesh.indices(), Some(Indices::U16(indices)) if indices.len() == 6));
    assert!(matches!(mesh.attribute(Mesh::ATTRIBUTE_UV_1), Some(VertexAttributeValues::Float32x2(uv)) if uv[3] == [1., 0.]));
    assert!(matches!(mesh.attribute(Mesh::ATTRIBUTE_COLOR), Some(VertexAttributeValues::Float32x4(rgb)) if rgb[3] == [0., 1., 0., 1.]));
    assert_eq!(mesh.morph_target_names().unwrap(), ["抬手"]);
    assert_eq!(mesh.try_morph_targets().unwrap().len(), 4);
    for (field, value) in [("count", 0), ("byteOffset", u64::MAX), ("componentType", 5126)] {
        let mut invalid = json.clone();
        invalid["accessors"][1][field] = json!(value);
        assert!(from_fixture(&mut glb, &invalid).is_err());
    }
    json["meshes"][0]["primitives"][0]["attributes"]["POSITION"] = json!(999);
    assert!(from_fixture(&mut glb, &json).is_err());
}

#[test]
fn borrowed_reader_checks_sparse_order_and_meshopt_fallback_before_rendering() {
    let bytes = original();
    let mut glb = gltf::binary::Glb::from_slice(&bytes).unwrap();
    let mut json: Value = serde_json::from_slice(&glb.json).unwrap();
    json["meshes"][0]["primitives"][0]["attributes"]["NORMAL"] = json!(5);
    json["accessors"].as_array_mut().unwrap().push(json!({
        "componentType":5126, "type":"VEC3", "count":4, "sparse":{
            "count":2, "indices":{"bufferView":1,"componentType":5123,"byteOffset":2},
            "values":{"bufferView":0}
        }
    }));
    // 同一索引视图从第 2 字节读到 [1,2]，从第 4 字节读到 [2,0]。
    let mesh = from_fixture(&mut glb, &json).unwrap();
    assert!(matches!(mesh.attribute(Mesh::ATTRIBUTE_NORMAL),
        Some(VertexAttributeValues::Float32x3(normals)) if normals[2] == [1., 0., 0.]));
    json["accessors"][5]["sparse"]["indices"]["byteOffset"] = json!(4);
    assert!(from_fixture(&mut glb, &json).unwrap_err().contains("未严格递增"));
    json["accessors"][5]["sparse"]["indices"]["byteOffset"] = json!(2);
    json["bufferViews"][0]["extensions"] = json!({"EXT_meshopt_compression":{"count":3,"byteStride":12}});
    assert!(from_fixture(&mut glb, &json).unwrap_err().contains("meshopt"));
}

#[test]
fn scene_handle_uses_the_same_frozen_source_as_the_mesh_candidate() {
    let (app, asset, _) = test_glb::loaded();
    let world = app.world();
    let registry = world.resource::<EmbeddedAssetRegistry>();
    let scene = asset.scene(world).unwrap().expect("真实 GLB 已加载");
    assert_eq!(world.resource::<Assets<Gltf>>().get(asset.gltf().unwrap()).unwrap().scenes.first(), Some(&scene));
    let source = asset.gltf().unwrap().path().unwrap();
    let target = scene.path().unwrap();
    assert_eq!(target.source(), source.source());
    assert_eq!(target.path(), source.path());
    assert_eq!(target.label(), Some("Scene0"));
    drop(asset.retire(registry));
}
