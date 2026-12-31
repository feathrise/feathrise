//! 事务需要同时覆盖共享网格、多个图元、蒙皮、形态目标和不同的顶点访问器布局。

use super::*;
use crate::data::{AnimationDocument, reader::JSON_CHUNK, types::Chunk, writer::encode_chunks};
use std::{path::Path, sync::Arc};

fn structure(json: &serde_json::Value, bytes: &[u8]) -> GlbStructure {
    let chunks = [
        Chunk {
            kind: JSON_CHUNK,
            bytes: Arc::default(),
        },
        Chunk {
            kind: 0x0ab1_23cd,
            bytes: Arc::from([0xde, 0xad, 0xbe, 0xef]),
        },
    ];
    GlbStructure::from_bytes(&encode_chunks(&chunks, json, bytes).unwrap()).unwrap()
}

pub(in crate::data::structure::mesh) fn fixture() -> GlbStructure {
    let mut binary = Vec::new();
    let floats = [
        0.00012345_f32,
        -0.0,
        0.0,
        1.0,
        0.0,
        0.0,
        0.0,
        1.0,
        0.0,
        0.0,
        0.0,
        1.0,
        0.0,
        0.0,
        1.0,
        0.0,
        0.0,
        1.0,
        0.0,
        0.0,
        1.0,
        0.0,
        0.0,
        1.0,
        1.0,
        0.0,
        0.0,
        1.0,
        1.0,
        0.0,
        0.0,
        1.0,
        1.0,
        0.0,
        0.0,
        1.0,
        1.0,
        0.0,
        0.0,
        1.0,
        0.0,
        0.0,
        1.0,
        0.0,
        0.0,
        1.0,
        1.0,
        1.0,
    ];
    binary.extend(floats.into_iter().flat_map(f32::to_le_bytes));
    binary.extend([
        255_u8, 0, 0, 255, 0, 255, 0, 255, 0, 0, 255, 255, 127, 127, 127, 255,
    ]);
    binary.extend(
        [0_u16, 1, 0, 0, 1, 0, 0, 0, 0, 1, 0, 0, 1, 0, 0, 0]
            .into_iter()
            .flat_map(u16::to_le_bytes),
    );
    binary.extend(
        [
            0.75_f32, 0.25, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 0.3, 0.7, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0,
        ]
        .into_iter()
        .flat_map(f32::to_le_bytes),
    );
    binary.extend(
        [
            0.1_f32, 0.0, 0.0, 0.1, 0.0, 0.0, 0.1, 0.0, 0.0, 0.1, 0.0, 0.0,
        ]
        .into_iter()
        .flat_map(f32::to_le_bytes),
    );
    binary.extend(
        [0_u16, 1, 2, 0, 2, 3]
            .into_iter()
            .flat_map(u16::to_le_bytes),
    );
    assert_eq!(binary.len(), 364);
    let json = json!({
        "asset":{"version":"2.0"}, "scene":0, "scenes":[{"nodes":[0,1,2]}],
        "nodes":[{"mesh":0,"skin":0},{"mesh":0,"skin":0},{"name":"joint"}],
        "skins":[{"joints":[2]}],
        "meshes":[{"weights":[0.25],"extras":{"targetNames":["smile"]},"primitives":[
            {"attributes":{"POSITION":0,"NORMAL":1,"TANGENT":2,"TEXCOORD_0":3,"COLOR_0":4,"JOINTS_0":5,"WEIGHTS_0":6},"targets":[{"POSITION":7}],"indices":8,"material":0},
            {"attributes":{"POSITION":0,"NORMAL":1,"TANGENT":2,"TEXCOORD_0":3,"COLOR_0":4,"JOINTS_0":5,"WEIGHTS_0":6},"targets":[{"POSITION":7}],"indices":9,"material":1}
        ]}],
        "materials":[{"doubleSided":true},{"name":"second"}],
        "buffers":[{"byteLength":binary.len()}],
        "bufferViews":[
            {"buffer":0,"byteOffset":0,"byteLength":48},
            {"buffer":0,"byteOffset":48,"byteLength":48},
            {"buffer":0,"byteOffset":96,"byteLength":64},
            {"buffer":0,"byteOffset":160,"byteLength":32},
            {"buffer":0,"byteOffset":192,"byteLength":16},
            {"buffer":0,"byteOffset":208,"byteLength":32},
            {"buffer":0,"byteOffset":240,"byteLength":64},
            {"buffer":0,"byteOffset":304,"byteLength":48},
            {"buffer":0,"byteOffset":352,"byteLength":6},
            {"buffer":0,"byteOffset":358,"byteLength":6}
        ],
        "accessors":[
            {"bufferView":0,"type":"VEC3","componentType":5126,"count":4,"min":[0,0,0],"max":[1,1,1],"name":"source","extras":{"tag":4}},
            {"bufferView":1,"type":"VEC3","componentType":5126,"count":4},
            {"bufferView":2,"type":"VEC4","componentType":5126,"count":4},
            {"bufferView":3,"type":"VEC2","componentType":5126,"count":4},
            {"bufferView":4,"type":"VEC4","componentType":5121,"normalized":true,"count":4},
            {"bufferView":5,"type":"VEC4","componentType":5123,"count":4},
            {"bufferView":6,"type":"VEC4","componentType":5126,"count":4},
            {"bufferView":7,"type":"VEC3","componentType":5126,"count":4,"min":[0,0,0],"max":[0.1,0,0]},
            {"bufferView":8,"type":"SCALAR","componentType":5123,"count":3},
            {"bufferView":9,"type":"SCALAR","componentType":5123,"count":3}
        ]
    });
    structure(&json, &binary)
}

/// 两个图元共用位置，但三角形索引不同。每轮从自己的快照冻结手势输入。
fn move_parts(before: &GlbStructure, parts: &[usize]) -> GlbStructure {
    let mesh = before.node(0).unwrap().mesh.unwrap();
    let inputs = parts.iter().map(|&primitive| {
        let (positions, indices) = before.primitive_geometry(0, primitive).unwrap();
        let moved = positions.iter().map(|p| *p + Vec3::Z).collect::<Vec<_>>();
        (primitive, positions, indices, moved)
    }).collect::<Vec<_>>();
    let edits = inputs.iter().map(|(primitive, positions, indices, moved)| PrimitivePositionEdit {
        primitive: *primitive, expected_positions: positions, expected_indices: indices, positions: moved,
    }).collect::<Vec<_>>();
    let mut next = before.clone();
    assert!(next.replace_mesh_positions(0, mesh, &edits).unwrap());
    before.verify_mesh_geometry_change(&next, 0).unwrap();
    next
}

#[test]
fn moving_one_of_two_shared_parts_forks_once_and_preserves_history() {
    let original = fixture();
    let shared = move_parts(&original, &[0, 1]);
    let split = move_parts(&shared, &[1]);
    let next = move_parts(&split, &[1]);
    let reopened = GlbStructure::from_bytes(&next.encode().unwrap()).unwrap();
    let initial = list(&original.json, "accessors").unwrap().len();
    for (draft, added, z) in [(&shared, 1, 1.), (&split, 2, 2.), (&next, 2, 3.), (&reopened, 2, 3.)] {
        assert_eq!(list(&draft.json, "accessors").unwrap().len(), initial + added);
        assert_eq!(draft.primitive_geometry(0, 0).unwrap().0[0].z, 1.);
        assert_eq!(draft.primitive_geometry(0, 1).unwrap().0[0].z, z);
        assert_eq!(draft.primitive_geometry(1, 1).unwrap().0[0].z, 0.);
    }
    // 重开后没有私有槽凭据，下一笔只能追加，不能覆盖磁盘来源。
    let resumed = move_parts(&reopened, &[1]);
    assert_eq!(list(&resumed.json, "accessors").unwrap().len(), initial + 3);
    assert!(resumed.read_buffers().unwrap()[0].starts_with(&reopened.binary));
}

#[test]
fn geometry_reader_shares_live_buffers_with_skin_and_mesh_tools_without_encoding() {
    use crate::data::writer::{take_glb_encodes, take_source_copy_bytes};

    let source = fixture();
    let changed = move_parts(&source, &[0]);
    take_glb_encodes();
    take_source_copy_bytes();
    let (document, buffers) = changed.geometry_document().unwrap();
    assert_eq!(take_glb_encodes(), 0);
    assert_eq!(take_source_copy_bytes(), 0);
    assert!(Arc::ptr_eq(&source.binary, &buffers[0]));
    let node = document.nodes().next().unwrap();
    assert_eq!(node.skin().unwrap().joints().next().unwrap().index(), 2);
    for primitive in node.mesh().unwrap().primitives() {
        let reader = primitive.reader(|buffer| Some(buffers[buffer.index()].as_ref()));
        let positions = reader.read_positions().unwrap().map(Vec3::from_array).collect::<Vec<_>>();
        assert_eq!(positions, changed.primitive_geometry(0, primitive.index()).unwrap().0);
        assert_eq!(reader.read_joints(0).unwrap().into_u16().count(), 4);
        assert_eq!(reader.read_morph_targets().count(), 1);
    }
}

#[test]
fn uri_backed_positions_preserve_unreferenced_bin_and_frozen_source() {
    use base64::{Engine, engine::general_purpose::STANDARD};
    let mut original = fixture();
    let uri = format!("data:application/octet-stream;base64,{}", STANDARD.encode(&original.binary));
    original.json["buffers"][0]["uri"] = json!(uri);
    let source = structure(&original.json, &[1, 2, 3, 4]);
    let changed = move_parts(&source, &[0]);
    let reopened = GlbStructure::from_bytes(&changed.encode().unwrap()).unwrap();
    assert_eq!(source.binary, reopened.binary);
    assert_eq!(source.json["buffers"][0], reopened.json["buffers"][0]);
    assert_eq!(reopened.primitive_geometry(0, 0).unwrap().0[0].z, 1.);
    assert_eq!(reopened.primitive_geometry(0, 1).unwrap().0[0].z, 0.);
}

#[test]
fn repeated_moves_share_the_frozen_bin_and_keep_only_live_position_data() {
    use crate::data::writer::{take_glb_encodes, take_source_copy_bytes};

    // 大块无关的嵌入数据模拟贴图。两图元及另一节点原先共享同一份顶点。
    let mut source = fixture();
    let mut binary = source.binary.to_vec();
    binary.resize(4 * 1024 * 1024, 0x5a);
    source.json["buffers"][0]["byteLength"] = json!(binary.len());
    let original = structure(&source.json, &binary);
    let initial = list(&original.json, "accessors").unwrap().len();
    let (start, _) = original.primitive_geometry(0, 0).unwrap();
    let mut history = vec![original.clone()];
    take_source_copy_bytes();
    take_glb_encodes();
    for _ in 0..16 {
        history.push(move_parts(history.last().unwrap(), &[0]));
    }
    assert_eq!(take_glb_encodes(), 0);
    let copied = take_source_copy_bytes();
    let first = history[1].encode().unwrap();
    let saved = history.last().unwrap().encode().unwrap();
    let reopened = GlbStructure::from_bytes(&saved).unwrap();
    let added = list(&reopened.json, "accessors").unwrap().len() - initial;
    println!("16 次移动复制源 BIN {copied} 字节，新增访问器 {added} 个，首次/最终 GLB {} / {} 字节",
        first.len(), saved.len());
    assert_eq!(history.last().unwrap().read_buffers().unwrap()[0], reopened.binary);
    for (step, draft) in history.iter().enumerate() {
        assert!(Arc::ptr_eq(&draft.binary, &original.binary));
        assert_eq!(draft.primitive_geometry(0, 0).unwrap().0[0].z, step as f32);
        assert_eq!(draft.primitive_geometry(0, 1).unwrap().0, start);
        assert_eq!(draft.primitive_geometry(1, 0).unwrap().0, start);
    }
    assert_eq!(reopened.primitive_geometry(0, 0).unwrap().0[0].z, 16.);
    assert!(reopened.binary.starts_with(&binary));
    assert_eq!(copied, 0);
    assert_eq!(added, 1);
    assert_eq!(reopened.binary.len(), binary.len() + start.len() * 12);
}

#[test]
fn reopened_positions_reuse_only_exclusive_file_ranges() {
    let cancel = std::sync::atomic::AtomicBool::new(false);
    let mut source = fixture();
    source.chunks.retain(|chunk| chunk.kind != 0x0ab1_23cd);
    source.json["accessors"][0].as_object_mut().unwrap().remove("extras");
    source.json["accessors"][0].as_object_mut().unwrap().remove("name");
    source.json["bufferViews"][0]["target"] = json!(34962);
    // 第二节点仍使用旧位置。单独移动第一个时不能覆盖另一份几何。
    let shared = move_parts(&source, &[0, 1]);
    assert_eq!(shared.encode_position_update(&cancel).unwrap(), shared.encode().unwrap());
    source.json["nodes"][1] = json!({"name":"spare"});
    let split = move_parts(&source, &[0]);
    assert_eq!(split.encode_position_update(&cancel).unwrap(), split.encode().unwrap());

    let mut current = source.clone();
    for i in 1..=6 {
        let moved = move_parts(&current, &[0, 1]);
        current = GlbStructure::from_bytes(&moved.encode_position_update(&cancel).unwrap()).unwrap();
        assert_eq!(current.json["bufferViews"], source.json["bufferViews"]);
        assert_eq!(current.json["meshes"], source.json["meshes"]);
        assert_eq!(&current.binary[48..], &source.binary[48..]);
        assert_eq!(current.primitive_geometry(0, 1).unwrap().0[0].z, i as f32);
        assert_eq!(source.primitive_geometry(0, 0).unwrap().0[0].z, 0.);
    }

    // 其他图元以外的引用、交叠的缓冲和无法解释的私有编号均回到保留前缀的写法。
    let edited = move_parts(&source, &[0, 1]);
    for pointer in ["/bufferViews/1/byteOffset", "/accessors/1/bufferView",
        "/meshes/0/primitives/0/targets/0/POSITION"] {
        let mut aliased = edited.clone();
        *aliased.json.pointer_mut(pointer).unwrap() = json!(0);
        assert_eq!(aliased.encode_position_update(&cancel).unwrap(), aliased.encode().unwrap());
    }
    let mut opaque = edited.clone();
    opaque.json["extras"] = json!({"privateBuffer":0});
    assert_eq!(opaque.encode_position_update(&cancel).unwrap(), opaque.encode().unwrap());
    cancel.store(true, std::sync::atomic::Ordering::Release);
    assert!(edited.encode_position_update(&cancel).is_err());
}

#[test]
fn position_transaction_preserves_shared_mesh_and_authored_attributes() {
    let mut glb = fixture();
    let before_json = glb.json.clone();
    let before_binary = glb.binary.to_vec();
    let (old0, indices0) = glb.primitive_geometry(0, 0).unwrap();
    let (old1, indices1) = glb.primitive_geometry(0, 1).unwrap();
    let shifted = old0
        .iter()
        .map(|v| *v + Vec3::new(0.1234567, 1.0, 2.0))
        .collect::<Vec<_>>();
    let edits = [
        PrimitivePositionEdit {
            primitive: 0,
            expected_positions: &old0,
            expected_indices: &indices0,
            positions: &shifted,
        },
        PrimitivePositionEdit {
            primitive: 1,
            expected_positions: &old1,
            expected_indices: &indices1,
            positions: &shifted,
        },
    ];
    let transforms = [
        PrimitivePositionTransform { primitive: 0, local_linear: Mat3::IDENTITY, affected: &[0, 1, 2, 3], mirrored: &[], weighted: &[] },
        PrimitivePositionTransform { primitive: 1, local_linear: Mat3::IDENTITY, affected: &[0, 1, 2, 3], mirrored: &[], weighted: &[] },
    ];
    assert!(glb.replace_mesh_positions_transformed(0, 0, &edits, &transforms).unwrap());
    let reopened = GlbStructure::from_bytes(&glb.encode().unwrap()).unwrap();
    assert_eq!(reopened.node(0).unwrap().mesh, Some(1));
    assert_eq!(reopened.node(1).unwrap().mesh, Some(0));
    assert_eq!(reopened.primitive_geometry(1, 0).unwrap(), (old0, indices0));
    assert_eq!(reopened.primitive_geometry(0, 1).unwrap().0, shifted);
    assert_eq!(reopened.json["meshes"][0], before_json["meshes"][0]);
    assert_eq!(reopened.json["skins"], before_json["skins"]);
    assert_eq!(reopened.json["materials"], before_json["materials"]);
    assert_eq!(
        reopened.json["meshes"][1]["primitives"][0]["attributes"]["POSITION"],
        reopened.json["meshes"][1]["primitives"][1]["attributes"]["POSITION"]
    );
    for primitive in 0..2 {
        let mut actual = reopened.json["meshes"][1]["primitives"][primitive].clone();
        actual["attributes"]["POSITION"] =
            before_json["meshes"][0]["primitives"][primitive]["attributes"]["POSITION"].clone();
        assert_eq!(actual, before_json["meshes"][0]["primitives"][primitive]);
    }
    assert!(reopened.binary.starts_with(&before_binary));
    assert!(
        reopened
            .chunks
            .iter()
            .any(|chunk| chunk.kind == 0x0ab1_23cd
                && chunk.bytes.as_ref() == [0xde, 0xad, 0xbe, 0xef])
    );
    let position = reopened.json["meshes"][1]["primitives"][0]["attributes"]["POSITION"]
        .as_u64()
        .unwrap() as usize;
    assert_eq!(reopened.json["accessors"][position]["name"], "source");
    assert_eq!(
        reopened.json["accessors"][position]["extras"],
        json!({"tag":4})
    );
    bevy::gltf::gltf::Gltf::from_slice(&glb.encode().unwrap()).unwrap();
}

#[test]
fn stale_or_invalid_batch_does_not_mutate_any_bytes() {
    let mut glb = fixture();
    let before = glb.encode().unwrap();
    let (old, indices0) = glb.primitive_geometry(0, 0).unwrap();
    let (_, indices1) = glb.primitive_geometry(0, 1).unwrap();
    let new = old.iter().map(|v| *v + Vec3::X).collect::<Vec<_>>();
    let ok = PrimitivePositionEdit {
        primitive: 0,
        expected_positions: &old,
        expected_indices: &indices0,
        positions: &new,
    };
    let stale = PrimitivePositionEdit {
        primitive: 1,
        expected_positions: &old,
        expected_indices: &indices0,
        positions: &new,
    };
    assert!(glb.replace_mesh_positions(0, 0, &[ok, stale]).is_err());
    assert_eq!(glb.encode().unwrap(), before);
    let no_op = PrimitivePositionEdit {
        primitive: 1,
        expected_positions: &old,
        expected_indices: &indices1,
        positions: &old,
    };
    assert!(!glb.replace_mesh_positions(0, 0, &[no_op]).unwrap());
    assert_eq!(glb.encode().unwrap(), before);
    let error = PrimitivePositionEdit {
        primitive: 0,
        expected_positions: &old,
        expected_indices: &indices0,
        positions: &new,
    };
    assert!(glb.replace_mesh_positions(0, 1, &[error]).is_err());
    assert_eq!(glb.encode().unwrap(), before);
}

#[test]
fn rotating_geometry_updates_authored_normals_and_tangents_without_touching_shared_node() {
    use bevy::math::Quat;
    let mut glb = fixture();
    let (old, indices) = glb.primitive_geometry(0, 0).unwrap();
    let rotation = Quat::from_rotation_x(std::f32::consts::FRAC_PI_2);
    let next = old
        .iter()
        .map(|&point| rotation * point)
        .collect::<Vec<_>>();
    let edit = PrimitivePositionEdit {
        primitive: 0,
        expected_positions: &old,
        expected_indices: &indices,
        positions: &next,
    };
    let transform = PrimitivePositionTransform {
        primitive: 0, local_linear: Mat3::from_quat(rotation), affected: &[0, 1, 2, 3], mirrored: &[], weighted: &[],
    };
    assert!(glb.replace_mesh_positions_transformed(0, 0, &[edit], &[transform]).unwrap());
    let reopened = GlbStructure::from_bytes(&glb.encode().unwrap()).unwrap();
    let normal = reopened.json["meshes"][1]["primitives"][0]["attributes"]["NORMAL"]
        .as_u64()
        .unwrap() as usize;
    let tangent = reopened.json["meshes"][1]["primitives"][0]["attributes"]["TANGENT"]
        .as_u64()
        .unwrap() as usize;
    let normals = reopened.read_vertex_accessor(normal).unwrap();
    let tangents = reopened.read_vertex_accessor(tangent).unwrap();
    for vertex in 0..3 {
        let normal = normals.element(vertex).unwrap();
        let actual = Vec3::new(
            normals.component(normal, 0).unwrap() as f32,
            normals.component(normal, 1).unwrap() as f32,
            normals.component(normal, 2).unwrap() as f32,
        );
        assert!(actual.abs_diff_eq(rotation * Vec3::Z, 1.0e-5), "{actual:?}");
        let tangent = tangents.element(vertex).unwrap();
        let actual = Vec3::new(
            tangents.component(tangent, 0).unwrap() as f32,
            tangents.component(tangent, 1).unwrap() as f32,
            tangents.component(tangent, 2).unwrap() as f32,
        );
        assert!(actual.abs_diff_eq(Vec3::X, 1.0e-5), "{actual:?}");
        assert_eq!(tangents.component(tangent, 3).unwrap(), 1.0);
    }
    assert_eq!(
        reopened.json["meshes"][0]["primitives"][0]["attributes"]["NORMAL"],
        1
    );
    assert_eq!(
        reopened.json["meshes"][1]["primitives"][1]["attributes"]["NORMAL"],
        1
    );
}

#[test]
fn mirrored_rotation_updates_opposite_normals_tangents_and_default_morph() {
    let mut glb = fixture();
    let (old, indices) = glb.primitive_geometry(0, 0).unwrap();
    let linear = Mat3::from_rotation_y(std::f32::consts::FRAC_PI_2);
    let mut next = old.clone();
    next[0] = linear * old[0];
    next[1] = linear.transpose() * old[1];
    let edit = PrimitivePositionEdit { primitive: 0, expected_positions: &old, expected_indices: &indices, positions: &next };
    let transform = PrimitivePositionTransform { primitive: 0, local_linear: linear, affected: &[0], mirrored: &[1], weighted: &[] };
    assert!(glb.replace_mesh_positions_transformed(0, 0, &[edit], &[transform]).unwrap());
    let reopened = GlbStructure::from_bytes(&glb.encode().unwrap()).unwrap();
    let part = &reopened.json["meshes"][1]["primitives"][0];
    let read = |value: &serde_json::Value, i| {
        let data = reopened.read_vertex_accessor(value.as_u64().unwrap() as usize).unwrap();
        let element = data.element(i).unwrap();
        Vec3::from_array([0,1,2].map(|axis| data.component(element, axis).unwrap() as f32))
    };
    for (i, sign) in [(0, 1.), (1, -1.)] {
        assert!(read(&part["attributes"]["NORMAL"], i).abs_diff_eq(Vec3::X * sign, 1e-6));
        assert!(read(&part["attributes"]["TANGENT"], i).abs_diff_eq(-Vec3::Z * sign, 1e-6));
        assert!(read(&part["targets"][0]["POSITION"], i).abs_diff_eq(-Vec3::Z * (sign * 0.1), 1e-6));
    }
    assert_eq!(read(&part["attributes"]["NORMAL"], 2), Vec3::Z);
}

#[test]
fn rotating_geometry_rebases_morph_normal_and_tangent_deltas() {
    use bevy::math::Quat;
    let mut glb = fixture();
    let mut binary = glb.binary.to_vec();
    for vertex in 0..4 {
        let offset = 304 + vertex * 12 + 4;
        binary[offset..offset + 4].copy_from_slice(&0.2_f32.to_le_bytes());
    }
    let normal = [0.6_f32, 0.0, -0.2].repeat(4);
    let tangent = [-0.2_f32, 0.0, -0.6].repeat(4);
    let normal = append_accessor(&mut glb.json, &mut binary, &normal, 3, false).unwrap();
    let tangent = append_accessor(&mut glb.json, &mut binary, &tangent, 3, false).unwrap();
    for primitive in 0..2 {
        glb.json["meshes"][0]["primitives"][primitive]["targets"][0]["NORMAL"] = json!(normal);
        glb.json["meshes"][0]["primitives"][primitive]["targets"][0]["TANGENT"] = json!(tangent);
    }
    glb.json["buffers"][0]["byteLength"] = json!(binary.len());
    glb.binary = binary.into();
    let (old, indices) = glb.primitive_geometry(0, 0).unwrap();
    let rotation = Quat::from_rotation_x(std::f32::consts::FRAC_PI_2);
    let next = old.iter().map(|&point| rotation * point).collect::<Vec<_>>();
    let edit = PrimitivePositionEdit { primitive: 0, expected_positions: &old, expected_indices: &indices, positions: &next };
    let transform = PrimitivePositionTransform {
        primitive: 0, local_linear: Mat3::from_quat(rotation), affected: &[0, 1, 2, 3], mirrored: &[], weighted: &[],
    };
    assert!(glb.replace_mesh_positions_transformed(0, 0, &[edit], &[transform]).unwrap());
    let target = &glb.json["meshes"][1]["primitives"][0]["targets"][0];
    for (name, expected) in [("POSITION", rotation * Vec3::new(0.1, 0.2, 0.0)), ("NORMAL", rotation * Vec3::new(0.6, 0.0, -0.2)), ("TANGENT", rotation * Vec3::new(-0.2, 0.0, -0.6))] {
        let index = target[name].as_u64().unwrap() as usize;
        let data = glb.read_vertex_accessor(index).unwrap();
        let value = data.element(0).unwrap();
        let actual = Vec3::new(data.component(value, 0).unwrap() as f32, data.component(value, 1).unwrap() as f32, data.component(value, 2).unwrap() as f32);
        assert!(actual.abs_diff_eq(expected, 1e-5), "{name}: {actual:?} != {expected:?}");
    }
}

#[test]
fn normal_axis_scale_updates_only_selected_morph_without_moving_base_vertices() {
    let mut glb = fixture();
    let mut binary = glb.binary.to_vec();
    for vertex in 0..4 {
        let offset = 304 + vertex * 12 + 8;
        binary[offset..offset + 4].copy_from_slice(&0.2_f32.to_le_bytes());
    }
    let normal = append_accessor(&mut glb.json, &mut binary, &[0.6_f32, 0.0, -0.2].repeat(4), 3, false).unwrap();
    let tangent = append_accessor(&mut glb.json, &mut binary, &[-0.2_f32, 0.0, -0.6].repeat(4), 3, false).unwrap();
    glb.json["meshes"][0]["primitives"][0]["targets"][0]["NORMAL"] = json!(normal);
    glb.json["meshes"][0]["primitives"][0]["targets"][0]["TANGENT"] = json!(tangent);
    glb.json["buffers"][0]["byteLength"] = json!(binary.len());
    glb.binary = binary.into();
    let (old, indices) = glb.primitive_geometry(0, 0).unwrap();
    let edit = PrimitivePositionEdit { primitive: 0, expected_positions: &old, expected_indices: &indices, positions: &old };
    let transform = PrimitivePositionTransform { primitive: 0, local_linear: Mat3::from_diagonal(Vec3::new(1.0, 1.0, 2.0)), affected: &[0], mirrored: &[], weighted: &[] };
    assert!(glb.replace_mesh_positions_transformed(0, 0, &[edit], &[transform]).unwrap());
    let reopened = GlbStructure::from_bytes(&glb.encode().unwrap()).unwrap();
    let primitive = &reopened.json["meshes"][1]["primitives"][0];
    assert_eq!(primitive["attributes"]["POSITION"], 0);
    for (name, expected, unselected) in [
        ("POSITION", Vec3::new(0.1, 0.0, 0.4), Vec3::new(0.1, 0.0, 0.2)),
        ("NORMAL", Vec3::new(1.2, 0.0, -0.2), Vec3::new(0.6, 0.0, -0.2)),
        ("TANGENT", Vec3::new(-0.2, 0.0, -1.2), Vec3::new(-0.2, 0.0, -0.6)),
    ] {
        let index = primitive["targets"][0][name].as_u64().unwrap() as usize;
        let accessor = reopened.read_vertex_accessor(index).unwrap();
        for (vertex, expected) in [(0, expected), (1, unselected)] {
            let data = accessor.element(vertex).unwrap();
            let actual = Vec3::new(accessor.component(data, 0).unwrap() as f32, accessor.component(data, 1).unwrap() as f32, accessor.component(data, 2).unwrap() as f32);
            assert!(actual.abs_diff_eq(expected, 1e-6), "{name} {vertex}: {actual:?} != {expected:?}");
        }
    }
    assert_eq!(reopened.node(1).unwrap().mesh, Some(0));
}

#[test]
fn missing_or_singular_transform_cannot_damage_directional_attributes() {
    let mut glb = fixture();
    let original = glb.encode().unwrap();
    let (old, indices) = glb.primitive_geometry(0, 0).unwrap();
    let changed = old.iter().map(|v| Vec3::new(v.x * 2.0, v.y, v.z)).collect::<Vec<_>>();
    let edit = || PrimitivePositionEdit { primitive: 0, expected_positions: &old, expected_indices: &indices, positions: &changed };
    assert!(glb.replace_mesh_positions(0, 0, &[edit()]).unwrap_err().contains("手势"));
    let singular = PrimitivePositionTransform { primitive: 0, local_linear: Mat3::from_diagonal(Vec3::new(1.0, 0.0, 1.0)), affected: &[0, 1, 2, 3], mirrored: &[], weighted: &[] };
    assert!(glb.replace_mesh_positions_transformed(0, 0, &[edit()], &[singular]).unwrap_err().contains("可逆"));
    let partial = PrimitivePositionTransform { primitive: 0, local_linear: Mat3::IDENTITY, affected: &[0], mirrored: &[], weighted: &[] };
    assert!(glb.replace_mesh_positions_transformed(0, 0, &[edit()], &[partial]).unwrap_err().contains("未受"));
    assert_eq!(glb.encode().unwrap(), original);
}

#[test]
fn sparse_quantized_positions_are_expanded_and_saved_as_float() {
    // 基础位置存于交错缓冲；稀疏覆盖是归一化 signed short，另一种无 base 全零。
    let binary: Vec<u8> = [
        0_u8, 0, 0, 0, 0, 0, 0, 0, 255, 127, 0, 0, 0, 0, 0, 0, 0, 0, 255, 127, 0, 0, 0, 0, 2, 0, 0,
        0, 0, 128, 0, 0, 255, 127, 0, 0,
    ]
    .into();
    let json = json!({
        "asset":{"version":"2.0"}, "extensionsUsed":["KHR_mesh_quantization"],
        "scene":0,"scenes":[{"nodes":[0]}],"nodes":[{"mesh":0}],
        "meshes":[{"primitives":[{"attributes":{"POSITION":0}},{"attributes":{"POSITION":1}}]}],
        "buffers":[{"byteLength":binary.len()}],"bufferViews":[
            {"buffer":0,"byteOffset":0,"byteLength":24,"byteStride":8},
            {"buffer":0,"byteOffset":24,"byteLength":1},
            {"buffer":0,"byteOffset":28,"byteLength":6}
        ],
        "accessors":[
            {"bufferView":0,"componentType":5122,"type":"VEC3","normalized":true,"count":3,"min":[-1,0,0],"max":[1,1,1],"name":"quantized","extras":{"tag":1},"sparse":{"count":1,"indices":{"bufferView":1,"componentType":5121},"values":{"bufferView":2}}},
            {"componentType":5122,"type":"VEC3","normalized":true,"count":3,"min":[-1,0,0],"max":[0,0,1],"sparse":{"count":1,"indices":{"bufferView":1,"componentType":5121},"values":{"bufferView":2}}}
        ]
    });
    let mut glb = structure(&json, &binary);
    let (old, indices) = glb.primitive_geometry(0, 0).unwrap();
    assert_eq!(old, vec![Vec3::ZERO, Vec3::X, Vec3::new(-1.0, 0.0, 1.0)]);
    assert_eq!(
        glb.primitive_geometry(0, 1).unwrap().0,
        vec![Vec3::ZERO, Vec3::ZERO, Vec3::new(-1.0, 0.0, 1.0)]
    );
    let new = old
        .iter()
        .map(|v| *v + Vec3::new(0.0001, 0.0, 0.0))
        .collect::<Vec<_>>();
    let edit = PrimitivePositionEdit {
        primitive: 0,
        expected_positions: &old,
        expected_indices: &indices,
        positions: &new,
    };
    assert!(glb.replace_mesh_positions(0, 0, &[edit]).unwrap());
    let reopened = GlbStructure::from_bytes(&glb.encode().unwrap()).unwrap();
    assert_eq!(reopened.primitive_geometry(0, 0).unwrap().0, new);
    let index = reopened.json["meshes"][0]["primitives"][0]["attributes"]["POSITION"]
        .as_u64()
        .unwrap() as usize;
    let accessor = &reopened.json["accessors"][index];
    assert_eq!(accessor["componentType"], 5126);
    assert!(
        accessor.get("sparse").is_none()
            && accessor.get("normalized").is_none()
            && accessor.get("byteOffset").is_none()
    );
    assert_eq!(accessor["name"], "quantized");
    assert_eq!(accessor["extras"], json!({"tag":1}));
    assert_eq!(reopened.json["accessors"][0], json["accessors"][0]);
    assert!(reopened.binary.starts_with(&binary));
}

#[test]
fn sparse_index_accessor_without_base_resolves_triangle_order() {
    let mut glb = fixture();
    let mut binary = glb.binary.to_vec();
    binary.extend_from_slice(&[1, 2, 0, 0, 1, 0, 2, 0]);
    glb.json["bufferViews"].as_array_mut().unwrap().extend([
        json!({"buffer":0,"byteOffset":364,"byteLength":2}),
        json!({"buffer":0,"byteOffset":368,"byteLength":4}),
    ]);
    glb.json["accessors"][8] = json!({
        "type":"SCALAR", "componentType":5123, "count":3,
        "sparse":{"count":2,"indices":{"bufferView":10,"componentType":5121},"values":{"bufferView":11}}
    });
    glb.json["buffers"][0]["byteLength"] = json!(binary.len());
    glb.binary = binary.into();
    assert_eq!(glb.primitive_geometry(0, 0).unwrap().1, [0, 1, 2]);
    let mut invalid = glb.binary.to_vec();
    invalid[364] = 2;
    invalid[365] = 1;
    glb.binary = invalid.into();
    assert!(glb.primitive_geometry(0, 0).unwrap_err().contains("稀疏"));
}

#[test]
fn document_transaction_reopens_and_keeps_original_unmodified() {
    let glb = fixture();
    let (positions, indices) = glb.primitive_geometry(0, 0).unwrap();
    let changed = positions.iter().map(|v| *v + Vec3::Z).collect::<Vec<_>>();
    let original =
        AnimationDocument::from_glb_bytes(Path::new("fixture.glb"), glb.encode().unwrap()).unwrap();
    let draft = original
        .edit_structure(|glb| {
            let edit = PrimitivePositionEdit {
                primitive: 0,
                expected_positions: &positions,
                expected_indices: &indices,
                positions: &changed,
            };
            glb.replace_mesh_positions(0, 0, &[edit]).map(|_| ())
        })
        .unwrap();
    original
        .inspect_structure(|glb| {
            assert_eq!(glb.primitive_geometry(0, 0)?.0, positions);
            Ok(())
        })
        .unwrap();
    draft
        .inspect_structure(|glb| {
            assert_eq!(glb.primitive_geometry(0, 0)?.0, changed);
            assert_eq!(glb.primitive_geometry(1, 0)?.0, positions);
            Ok(())
        })
        .unwrap();
}
