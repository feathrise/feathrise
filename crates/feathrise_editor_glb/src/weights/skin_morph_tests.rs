//! 用真实 GLB 访问器验证蒙皮形态、原始权重身份、可见拾取及写盘保留。

use super::{asset::{Document, chunks, decode}, edit, file, posed};
use bevy::{mesh::morph::MorphAttributes, prelude::*};
use feathrise_editor_animation_model::{data::GlbStructure, media::AssetPreviewModelBounds, preview::Pose};
use feathrise_editor_glb_model::weights::{Brush, EditRequest, FrozenSkinPose, Geometry, Operation, PoseSample, Selection, Tool, WeightDocument};
use feathrise_editor_core::view_projection::ViewProjection;
use serde_json::{Value, json};
use std::sync::{Arc, atomic::AtomicBool};

fn test_bind() -> Mat4 {
    Mat4::from_scale_rotation_translation(Vec3::new(1.5, 0.75, 1.0),
        Quat::from_rotation_z(0.6), Vec3::new(0.25, 0.0, 0.0))
}

fn buffer_view(json: &mut Value, bin: &mut Vec<u8>, data: &[u8]) -> usize {
    bin.resize(bin.len().next_multiple_of(4), 0);
    let views = json["bufferViews"].as_array_mut().unwrap();
    let index = views.len();
    views.push(json!({"buffer": 0, "byteOffset": bin.len(), "byteLength": data.len()}));
    bin.extend_from_slice(data);
    index
}

fn accessor(json: &mut Value, data: Value) -> usize {
    let accessors = json["accessors"].as_array_mut().unwrap();
    let index = accessors.len();
    accessors.push(data);
    index
}

fn float_accessor(json: &mut Value, bin: &mut Vec<u8>, kind: &str, count: usize, data: &[f32]) -> usize {
    let data = data.iter().flat_map(|value| value.to_le_bytes()).collect::<Vec<_>>();
    let view = buffer_view(json, bin, &data);
    accessor(json, json!({"bufferView": view, "componentType": 5126, "count": count, "type": kind}))
}

fn fixture() -> Vec<u8> {
    let original = file::tests::fixture(false, false);
    let (header, binary) = chunks(&original).unwrap();
    let mut json: Value = serde_json::from_slice(&original[header]).unwrap();
    let mut bin = original[binary].to_vec();
    let indices = buffer_view(&mut json, &mut bin, &[1]);
    let values = buffer_view(&mut json, &mut bin, &[3.0_f32, 1.0, 0.0]
        .into_iter().flat_map(f32::to_le_bytes).collect::<Vec<_>>());
    let displacement = accessor(&mut json, json!({"componentType": 5126, "count": 3, "type": "VEC3",
        "min": [0.0,0.0,0.0], "max": [3.0,1.0,0.0], "sparse": {"count": 1,
            "indices": {"bufferView": indices, "componentType": 5121}, "values": {"bufferView": values}}}));
    let base_normal = float_accessor(&mut json, &mut bin, "VEC3", 3, &[0.0,0.0,1.0].repeat(3));
    let base_tangent = float_accessor(&mut json, &mut bin, "VEC4", 3, &[1.0,0.0,0.0,1.0].repeat(3));
    let normal = float_accessor(&mut json, &mut bin, "VEC3", 3, &[0.0,0.5,0.0].repeat(3));
    let tangent = float_accessor(&mut json, &mut bin, "VEC3", 3, &[0.0,0.0,0.5].repeat(3));
    let bind = float_accessor(&mut json, &mut bin, "MAT4", 2,
        &[test_bind().to_cols_array(), Mat4::IDENTITY.to_cols_array()].concat());
    let rigid = float_accessor(&mut json, &mut bin, "VEC3", 3, &[2.0,0.0,0.0].repeat(3));
    json["accessors"][rigid]["min"] = json!([2.0,0.0,0.0]);
    json["accessors"][rigid]["max"] = json!([2.0,0.0,0.0]);
    json["materials"] = json!([{"name":"半透明遮罩", "alphaMode":"MASK", "alphaCutoff":0.35,
        "doubleSided":true, "pbrMetallicRoughness":{"baseColorFactor":[0.1,0.7,0.4,0.8]}}]);
    let primitive = &mut json["meshes"][0]["primitives"][0];
    primitive["attributes"]["NORMAL"] = json!(base_normal);
    primitive["attributes"]["TANGENT"] = json!(base_tangent);
    primitive["material"] = json!(0);
    primitive["targets"] = json!([
        {"POSITION": displacement, "NORMAL": normal, "TANGENT": tangent}, {"NORMAL": normal}
    ]);
    json["meshes"][0]["weights"] = json!([0.625, 0.75]);
    json["meshes"][0]["extras"] = json!({"targetNames":["顶点位移", "法线变化"]});
    json["nodes"][0]["weights"] = json!([0.25, -0.5]);
    json["nodes"][1]["translation"] = json!([0.5, -0.25, 0.0]);
    json["skins"][0]["inverseBindMatrices"] = json!(bind);
    json["nodes"].as_array_mut().unwrap().extend([json!({"mesh":0,"skin":0}), json!({"mesh":1})]);
    json["scenes"][0]["nodes"].as_array_mut().unwrap().extend([json!(3), json!(4)]);
    json["meshes"].as_array_mut().unwrap().push(json!({"weights":[0.625], "primitives":[{
        "attributes":{"POSITION":0}, "indices":1, "targets":[{"POSITION":rigid}]
    }]}));
    json["buffers"][0]["byteLength"] = json!(bin.len());
    let mut header = serde_json::to_vec(&json).unwrap();
    header.resize(header.len().next_multiple_of(4), b' ');
    let mut bytes = b"glTF".to_vec();
    bytes.extend(2_u32.to_le_bytes());
    bytes.extend(u32::try_from(28 + header.len() + bin.len()).unwrap().to_le_bytes());
    bytes.extend(u32::try_from(header.len()).unwrap().to_le_bytes());
    bytes.extend(b"JSON");
    bytes.extend(header);
    bytes.extend(u32::try_from(bin.len()).unwrap().to_le_bytes());
    bytes.extend(b"BIN\0");
    bytes.extend(bin);
    bytes
}

fn load(bytes: &[u8], cancel: &AtomicBool) -> Result<Arc<Document>, String> {
    decode(Arc::new(GlbStructure::from_bytes(bytes).unwrap()), cancel)
}

#[test]
fn skinned_morph_rest_uses_node_default_and_preserves_native_targets_and_material_on_save() {
    let cancel = AtomicBool::new(false);
    let zero_default = load(&file::tests::fixture(false, true), &cancel).unwrap();
    assert_eq!(zero_default.surfaces[0].points.positions[1], Vec3::X);
    let bytes = fixture();
    let doc = load(&bytes, &cancel).unwrap();
    assert_eq!(doc.surfaces.len(), 2);
    assert!(doc.has_position_morph(Geometry::Skin(0)));
    assert!(doc.has_position_morph(Geometry::Skin(1)));
    assert!(doc.has_position_morph(Geometry::Rigid(0)));
    let joint = Mat4::from_translation(Vec3::new(0.5, -0.25, 0.0)) * test_bind();
    for (surface, node, default_weight) in [(0, 0, 0.25), (1, 3, 0.625)] {
        let shape = &doc.surfaces[surface];
        let expected = joint.transform_point3(Vec3::X + Vec3::new(3.0, 1.0, 0.0) * default_weight);
        assert_eq!(shape.info.node, node);
        assert!(shape.points.positions[1].abs_diff_eq(expected, 1e-5));
        assert_eq!(shape.geometry().0[1], [1.0, 0.0, 0.0]);
    }
    let part = &doc.surfaces[0];
    let native = part.mesh(&part.info.original, None, &cancel).unwrap();
    let layers = native.morph_targets().unwrap();
    assert_eq!(layers.len(), 6);
    assert_eq!(layers[1], MorphAttributes::new(Vec3::new(3.0, 1.0, 0.0), Vec3::Y * 0.5, Vec3::Z * 0.5));
    assert_eq!(layers[4], MorphAttributes::new(Vec3::ZERO, Vec3::Y * 0.5, Vec3::ZERO));
    assert_eq!(native.morph_target_names().unwrap(), &["顶点位移", "法线变化"]);

    let mut changed = part.info.original.to_vec();
    changed[1].weights = [0.5, 0.5, 0.0, 0.0];
    let output = file::encode_bytes(&doc, &[changed.into(), doc.surfaces[1].info.original.clone()], &cancel).unwrap();
    let reopened = load(&output, &cancel).unwrap();
    for (source, edited) in doc.surfaces.iter().zip(&reopened.surfaces) {
        assert_eq!(edited.geometry(), source.geometry());
        let restored = edited.mesh(&edited.info.original, None, &cancel).unwrap();
        assert_eq!(restored.morph_targets().unwrap(), layers);
        assert_eq!(restored.morph_target_names(), native.morph_target_names());
    }
    assert_eq!(reopened.surfaces[0].info.original[1].weight(1), 0.5);
    assert_eq!(reopened.surfaces[1].info.original[1].weight(1), 0.0);
    let source_gltf = gltf::Gltf::from_slice(&bytes).unwrap();
    let output_gltf = gltf::Gltf::from_slice(&output).unwrap();
    for node in [0, 3] {
        let read = |source: &gltf::Gltf| {
            let node = source.nodes().nth(node).unwrap();
            let mesh = node.mesh().unwrap();
            let material = mesh.primitives().next().unwrap().material();
            (node.weights().or_else(|| mesh.weights()).unwrap().to_vec(), material.index(),
                material.alpha_mode(), material.alpha_cutoff(), material.double_sided(),
                material.pbr_metallic_roughness().base_color_factor())
        };
        assert_eq!(read(&source_gltf), read(&output_gltf));
    }
    assert!(load(&bytes, &AtomicBool::new(true)).is_err());
    assert!(part.mesh(&part.info.original, None, &AtomicBool::new(true)).is_err());
}

#[test]
fn skinned_morph_pick_and_brush_use_visible_frame_and_keep_author_vertex() {
    let cancel = AtomicBool::new(false);
    let doc = load(&fixture(), &cancel).unwrap();
    let original = doc.surfaces[0].info.original.clone();
    let bindings = &doc.surfaces[0].info.skin.inverse_bindposes;
    let moved_joint = Mat4::from_translation(Vec3::Z * -10.0);
    let joint = moved_joint * bindings[0];
    let matrices = Arc::new(vec![joint, moved_joint * bindings[1]]);
    let motion = Arc::new(Pose { document: std::sync::Weak::new(), clip: 0, draft: None, time: 0.2,
        local: Vec::new(), materials: Default::default(), morph_weights: [(0, vec![0.25, -0.5])].into(), model_local: None,
        world: vec![moved_joint; 5], rig: Default::default(), model_world: None, skeleton: Arc::from([]),
        bounds: AssetPreviewModelBounds { minimum: Vec3::ZERO, maximum: Vec3::ONE } });
    let frozen = Arc::new(FrozenSkinPose { pose: Arc::downgrade(&motion),
        skin: Arc::downgrade(&doc.surfaces[0].info.skin), root_world: Mat4::IDENTITY, embedded: true });
    let skin = |surface: usize, morph_weights: Option<Arc<[f32]>>| PoseSample::FrozenSkin {
        surface, pose: frozen.clone(), weights: doc.surfaces[surface].info.original.clone(), morph_weights,
    };
    let view = ViewProjection::from_view(Projection::default(), Mat4::IDENTITY, Vec2::new(800.0, 600.0), 1.0).unwrap();
    let position = joint.transform_point3(Vec3::X + Vec3::new(3.0, 1.0, 0.0) * 0.75);
    let cursor = view.project(position).unwrap();
    // 前一单位深度处取实际相机射线上的点，避免把透视相机按平行射线构造。
    let hit = position * ((position.z + 1.0) / position.z);
    let rigid = Mat4::from_translation(hit - Vec3::new(0.25, 0.25, 0.0));
    let attachment = |weight| PoseSample::RigidMorph { surface: 0, world: rigid, weights: Arc::from([weight]) };
    let parts = |skin_weight, rigid_weight| vec![
        skin(0, Some(Arc::from([skin_weight, -0.1]))), attachment(rigid_weight),
    ];
    let request = |operation| EditRequest { surface: 0, before: original.clone(),
        selection: Arc::from([]), joint: 1, operation, heat_peers: Vec::new() };
    let pick = |parts, cancel: &AtomicBool| edit::prepare(&doc, request(Operation::Select(
        Selection { view, cursor, extend: false, visible: true }, Some(parts))), cancel);
    assert_eq!(pick(parts(0.75, 1.0), &cancel).unwrap().picked_vertex, Some(1));
    assert_eq!(pick(parts(0.75, 0.0), &cancel).unwrap().picked_vertex, None);
    assert_eq!(pick(parts(0.25, 1.0), &cancel).unwrap().picked_vertex, None);
    assert!(pick(parts(f32::NAN, 1.0), &cancel).is_err());
    assert!(pick(parts(0.75, 1.0), &AtomicBool::new(true)).is_err());
    assert!(pick(vec![skin(0, None), attachment(1.0)], &cancel)
        .is_err_and(|error| error.contains("蒙皮图元缺少同帧形态权重")));
    assert!(pick(vec![PoseSample::Skin { surface: 0, matrices: matrices.clone(), weights: original.clone() }], &cancel).is_err());
    assert!(edit::prepare(&doc, request(Operation::Select(
        Selection { view, cursor, extend: false, visible: false }, None)), &cancel).is_err());

    let result = edit::prepare(&doc, request(Operation::Paint { view, dabs: vec![cursor],
        brush: Brush { tool: Tool::Add, joint: 1, radius: 10.0, strength: 0.5, visible_only: true,
            mirror: false, restrict_selection: false, locks: vec![false; 2].into() },
        pose: Some(parts(0.75, 1.0)) }), &cancel).unwrap();
    assert_eq!(result.changed, 1);
    assert!(result.weights[1].weight(1) > 0.0);
    assert_eq!(result.weights[0].weight(1), 0.0);
    assert_eq!(result.weights[2].weight(1), 0.0);
    assert_eq!(result.heat.morph_targets().unwrap().len(), 6);

    // 两个原图元共享骨架矩阵，后台缓存不能把一个图元的形态权重套给另一个。
    let (peer, _) = posed::deform(vec![skin(0, Some(Arc::from([0.75, 0.0]))),
        skin(1, Some(Arc::from([0.25, 0.0])))], &doc, 1, true, &cancel).unwrap();
    let expected = joint.transform_point3(Vec3::X + Vec3::new(3.0, 1.0, 0.0) * 0.25);
    assert!(peer.positions[1].abs_diff_eq(expected, 1e-5));

    drop(motion);
    assert!(pick(parts(0.75, 1.0), &cancel).is_err_and(|error| error.contains("动作姿态已换代")));
}
