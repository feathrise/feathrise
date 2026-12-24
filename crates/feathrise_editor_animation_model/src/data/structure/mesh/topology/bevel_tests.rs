//! 跨图元倒角角点在写回、保存重读及接缝拒绝时保留原网格和附属数据。

use super::*;
use crate::data::structure::mesh::position::tests::fixture;

fn fixture_with_morph() -> GlbStructure {
    let mut glb = fixture();
    let mut binary = glb.binary.to_vec();
    // 非平移形态会真实改变新三角的法线与切线，避免零差值掩盖错误。
    let accessor = crate::data::writer::append_accessor(&mut glb.json, &mut binary, &[
        0.0_f32, 0.0, 0.0, 0.0, 0.0, 0.3,
        0.0, 0.4, 0.0, 0.2, 0.0, 0.0,
    ], 3, false).unwrap();
    for primitive in 0..2 {
        glb.json["meshes"][0]["primitives"][primitive]["targets"][0]["POSITION"] = json!(accessor);
    }
    glb.json["accessors"][1]["name"] = json!("基础法线");
    glb.json["accessors"][1]["extras"] = json!({"base_only":true});
    glb.json["buffers"][0]["byteLength"] = json!(binary.len());
    glb.binary = binary.into();
    glb
}

fn corner(primitive: usize, indices: [usize; 2]) -> PrimitiveVertexSource {
    PrimitiveVertexSource { primitive, weights: vec![(indices[0], 0.5), (indices[1], 0.5)] }
}

fn candidate(old: &[Vec3]) -> (Vec<VertexSource>, Vec<Vec3>, Vec<u32>) {
    let mut vertices = (0..old.len()).map(VertexSource::Original).collect::<Vec<_>>();
    let mut positions = old.to_vec();
    let points = [(old[0] + old[1]) * 0.5, (old[0] + old[3]) * 0.5, (old[0] + old[2]) * 0.5];
    let start = old.len() as u32;
    let triangle = [start, start + 1, start + 2];
    for (index, (source, alternatives)) in [
        (corner(0, [0, 1]), vec![]),
        (corner(1, [0, 3]), vec![]),
        (corner(1, [0, 2]), vec![corner(0, [0, 2])]),
    ].into_iter().enumerate() {
        vertices.push(VertexSource::Beveled(Box::new(BevelCorner {
            source, alternatives, triangle, corner: index as u8, frame: points, offset: Vec3::ZERO,
        })));
        positions.push(points[index]);
    }
    (vertices, positions, vec![0, 1, 2, triangle[0], triangle[1], triangle[2]])
}

fn component(glb: &GlbStructure, accessor: usize, vertex: usize) -> Vec<f64> {
    let data = glb.read_vertex_accessor(accessor).unwrap();
    let element = data.element(vertex).unwrap();
    (0..data.dimensions).map(|axis| data.component(element, axis).unwrap()).collect()
}

#[test]
fn cross_primitive_bevel_rebuilds_attributes_and_morph_after_reopen() {
    let mut glb = fixture_with_morph();
    let before = glb.json.clone();
    let original_binary = glb.binary.to_vec();
    let (old0, indices0) = glb.primitive_geometry(0, 0).unwrap();
    let (old1, indices1) = glb.primitive_geometry(0, 1).unwrap();
    let (vertices0, positions0, next0) = candidate(&old0);
    let vertices1 = (0..old1.len()).map(VertexSource::Original).collect::<Vec<_>>();
    let edits = [
        PrimitiveTopologyEdit { primitive: 0, expected_positions: &old0, expected_indices: &indices0,
            vertices: &vertices0, positions: &positions0, indices: &next0 },
        PrimitiveTopologyEdit { primitive: 1, expected_positions: &old1, expected_indices: &indices1,
            vertices: &vertices1, positions: &old1, indices: &indices1 },
    ];
    assert!(glb.replace_mesh_topology(0, 0, &edits).unwrap());
    let glb = GlbStructure::from_bytes(&glb.encode().unwrap()).unwrap();
    assert_eq!(glb.node(0).unwrap().mesh, Some(1));
    assert_eq!(glb.node(1).unwrap().mesh, Some(0));
    assert_eq!(glb.json["meshes"][0], before["meshes"][0]);
    assert_eq!(glb.json["meshes"][1]["primitives"][1], before["meshes"][0]["primitives"][1]);
    assert_eq!(glb.json["materials"], before["materials"]);
    assert_eq!(glb.json["skins"], before["skins"]);
    assert!(glb.binary.starts_with(&original_binary));
    assert_eq!(glb.primitive_geometry(0, 0).unwrap(), (positions0.clone(), next0));

    let primitive = &glb.json["meshes"][1]["primitives"][0];
    assert_eq!(primitive["material"], 0);
    let attr = |name: &str, vertex| component(&glb, primitive["attributes"][name].as_u64().unwrap() as usize, vertex);
    let normal = (positions0[5] - positions0[4]).cross(positions0[6] - positions0[4]).normalize();
    for index in 4..7 {
        let actual = attr("NORMAL", index);
        assert!(Vec3::new(actual[0] as f32, actual[1] as f32, actual[2] as f32).abs_diff_eq(normal, 1e-6));
        let tangent = attr("TANGENT", index);
        let direction = Vec3::new(tangent[0] as f32, tangent[1] as f32, tangent[2] as f32);
        assert!((direction.length() - 1.0).abs() < 1e-6 && normal.dot(direction).abs() < 1e-6);
        assert!(tangent[3].abs() == 1.0);
        assert!((attr("WEIGHTS_0", index).iter().sum::<f64>() - 1.0).abs() < 1e-6);
    }
    let uv0 = attr("TEXCOORD_0", 4);
    let uv1 = attr("TEXCOORD_0", 5);
    assert!((uv1[0] - uv0[0] - positions0[5].distance(positions0[4]) as f64).abs() < 1e-6);
    let target = &primitive["targets"][0];
    for name in ["NORMAL", "TANGENT"] {
        let accessor = target[name].as_u64().unwrap() as usize;
        assert!(glb.json["accessors"][accessor].get("name").is_none());
        assert!(glb.json["accessors"][accessor].get("extras").is_none());
        for index in 0..4 { assert_eq!(component(&glb, accessor, index), vec![0.0; 3]); }
        assert!(component(&glb, accessor, 4).iter().any(|value| value.abs() > 1e-4), "{name}");
    }
    bevy::gltf::gltf::Gltf::from_slice(&glb.encode().unwrap()).unwrap();
}

#[test]
fn cross_primitive_bevel_rejects_skin_or_morph_seam_atomically() {
    for mismatch in ["WEIGHTS_0", "POSITION"] {
        let mut glb = fixture_with_morph();
        let mut binary = glb.binary.to_vec();
        let data: &[f32] = if mismatch == "WEIGHTS_0" {
            &[1.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0,
              1.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0]
        } else {
            &[0.0, 0.0, 0.0, 0.0, 0.0, 0.3,
              0.0, 0.7, 0.0, 0.2, 0.0, 0.0]
        };
        let accessor = crate::data::writer::append_accessor(&mut glb.json, &mut binary, data,
            if mismatch == "WEIGHTS_0" { 4 } else { 3 }, false).unwrap();
        if mismatch == "WEIGHTS_0" {
            glb.json["meshes"][0]["primitives"][1]["attributes"][mismatch] = json!(accessor);
        } else {
            glb.json["meshes"][0]["primitives"][1]["targets"][0][mismatch] = json!(accessor);
        }
        glb.json["buffers"][0]["byteLength"] = json!(binary.len());
        glb.binary = binary.into();
        let before = glb.encode().unwrap();
        let (old0, indices0) = glb.primitive_geometry(0, 0).unwrap();
        let (old1, indices1) = glb.primitive_geometry(0, 1).unwrap();
        let (vertices0, positions0, next0) = candidate(&old0);
        let vertices1 = (0..old1.len()).map(VertexSource::Original).collect::<Vec<_>>();
        let edits = [
            PrimitiveTopologyEdit { primitive: 0, expected_positions: &old0, expected_indices: &indices0,
                vertices: &vertices0, positions: &positions0, indices: &next0 },
            PrimitiveTopologyEdit { primitive: 1, expected_positions: &old1, expected_indices: &indices1,
                vertices: &vertices1, positions: &old1, indices: &indices1 },
        ];
        let error = glb.replace_mesh_topology(0, 0, &edits).unwrap_err();
        assert!(error.contains("变形后无法保持闭合"), "{mismatch}: {error}");
        assert_eq!(glb.encode().unwrap(), before);
    }
}

#[test]
fn cross_primitive_bevel_fills_missing_skin_slots_and_rgb_or_rgba_colors() {
    for target_has_rgb in [false, true] {
        let mut glb = fixture_with_morph();
        let mut binary = glb.binary.to_vec();
        let zero = crate::data::writer::append_accessor(&mut glb.json, &mut binary, &[0.0_f32; 16], 4, false).unwrap();
        // 相同骨骼影响分布在不同槽位，变形等价，不能因槽位编号不同而拒绝倒角。
        glb.json["meshes"][0]["primitives"][1]["attributes"]["WEIGHTS_0"] = json!(zero);
        glb.json["meshes"][0]["primitives"][1]["attributes"]["JOINTS_1"] = json!(5);
        glb.json["meshes"][0]["primitives"][1]["attributes"]["WEIGHTS_1"] = json!(6);
        if target_has_rgb {
            let rgb = crate::data::writer::append_accessor(&mut glb.json, &mut binary,
                &[0.2_f32, 0.4, 0.6].repeat(4), 3, false).unwrap();
            glb.json["meshes"][0]["primitives"][0]["attributes"]["COLOR_0"] = json!(rgb);
        } else {
            glb.json["meshes"][0]["primitives"][0]["attributes"].as_object_mut().unwrap().remove("COLOR_0");
        }
        glb.json["buffers"][0]["byteLength"] = json!(binary.len());
        glb.binary = binary.into();
        let before = glb.encode().unwrap();
        let (old0, indices0) = glb.primitive_geometry(0, 0).unwrap();
        let (old1, indices1) = glb.primitive_geometry(0, 1).unwrap();
        let (vertices0, positions0, next0) = candidate(&old0);
        let vertices1 = (0..old1.len()).map(VertexSource::Original).collect::<Vec<_>>();
        let edits = [
            PrimitiveTopologyEdit { primitive: 0, expected_positions: &old0, expected_indices: &indices0,
                vertices: &vertices0, positions: &positions0, indices: &next0 },
            PrimitiveTopologyEdit { primitive: 1, expected_positions: &old1, expected_indices: &indices1,
                vertices: &vertices1, positions: &old1, indices: &indices1 },
        ];
        assert!(glb.replace_mesh_topology(0, 0, &edits).unwrap());
        let after = glb.encode().unwrap();
        GlbStructure::verify_mesh_geometry_transition(&before, &after, 0).unwrap();
        let glb = GlbStructure::from_bytes(&after).unwrap();
        let attributes = &glb.json["meshes"][1]["primitives"][0]["attributes"];
        let values = |name: &str, vertex| component(&glb, attributes[name].as_u64().unwrap() as usize, vertex);
        let color = values("COLOR_0", 0);
        let expected = if target_has_rgb { vec![0.2, 0.4, 0.6, 1.0] } else { vec![1.0; 4] };
        assert!(color.iter().zip(expected).all(|(actual, expected)| (actual - expected).abs() < 1e-6));
        let color = values("COLOR_0", 5);
        let gray = 127.0 / 255.0;
        let expected = [(1.0 + gray) * 0.5, gray * 0.5, gray * 0.5, 1.0];
        assert!(color.iter().zip(expected).all(|(actual, expected)| (actual - expected).abs() < 1e-6));
        for (vertex, expected) in [(0, [0.75, 0.25]), (5, [0.375, 0.625]), (6, [0.525, 0.475])] {
            let mut influences = [0.0_f64; 2];
            for slot in 0..2 {
                let joints = values(&format!("JOINTS_{slot}"), vertex);
                let weights = values(&format!("WEIGHTS_{slot}"), vertex);
                for (joint, weight) in joints.into_iter().zip(weights) { influences[joint as usize] += weight; }
            }
            assert!(influences.iter().zip(expected).all(|(actual, expected)| (actual - expected).abs() < 1e-6));
        }
        bevy::gltf::gltf::Gltf::from_slice(&glb.encode().unwrap()).unwrap();
        if !target_has_rgb {
            for tamper in 0..7 {
                let mut changed = GlbStructure::from_bytes(&after).unwrap();
                match tamper {
                    0 => changed.json["meshes"][1]["primitives"][0]["attributes"]["COLOR_1"] =
                        changed.json["meshes"][1]["primitives"][0]["attributes"]["COLOR_0"].clone(),
                    1 => changed.json["meshes"][1]["primitives"][0]["attributes"]["COLOR_0"] = json!(4),
                    2 => changed.json["meshes"][1]["primitives"][0]["targets"][0]["NORMAL"] = json!(1),
                    3 => {
                        let index = changed.json["meshes"][1]["primitives"][0]["targets"][0]["NORMAL"].as_u64().unwrap() as usize;
                        changed.json["accessors"][index]["type"] = json!("VEC4");
                    }
                    4 => changed.json["meshes"][1]["primitives"][0]["targets"][0]["_UNRELATED"] =
                        changed.json["meshes"][1]["primitives"][0]["targets"][0]["NORMAL"].clone(),
                    5 => { changed.json["meshes"][1]["primitives"][0]["targets"][0].as_object_mut().unwrap().remove("POSITION"); }
                    _ => changed.json["meshes"][1]["primitives"][0]["attributes"]["WEIGHTS_1"] = json!(6),
                }
                assert!(GlbStructure::verify_mesh_geometry_transition(&before, &changed.encode().unwrap(), 0).is_err(),
                    "错误通道 {tamper} 不得通过几何回执");
            }
        }
    }
}

#[test]
fn cross_primitive_bevel_rejects_unrepresentable_skin_or_morph_direction_atomically() {
    for case in ["target_unskinned", "source_unskinned", "morph_normal", "morph_tangent"] {
        let mut glb = fixture_with_morph();
        let mut binary = glb.binary.to_vec();
        if case.ends_with("unskinned") {
            let index = if case == "target_unskinned" { 0 } else { 1 };
            let attributes = glb.json["meshes"][0]["primitives"][index]["attributes"].as_object_mut().unwrap();
            attributes.remove("JOINTS_0");
            attributes.remove("WEIGHTS_0");
        } else {
            let name = if case == "morph_normal" { "NORMAL" } else { "TANGENT" };
            glb.json["meshes"][0]["primitives"][0]["attributes"].as_object_mut().unwrap().remove(name);
            let direction = crate::data::writer::append_accessor(&mut glb.json, &mut binary,
                &[0.1_f32, 0.2, 0.3].repeat(4), 3, false).unwrap();
            glb.json["meshes"][0]["primitives"][1]["targets"][0][name] = json!(direction);
        }
        glb.json["buffers"][0]["byteLength"] = json!(binary.len());
        glb.binary = binary.into();
        let before = glb.encode().unwrap();
        let (old0, indices0) = glb.primitive_geometry(0, 0).unwrap();
        let (old1, indices1) = glb.primitive_geometry(0, 1).unwrap();
        let (mut vertices0, positions0, next0) = candidate(&old0);
        // 单独覆盖图元模式检查，避免先被接缝值检查拦截而误认为目标格式已受保护。
        if let VertexSource::Beveled(corner) = &mut vertices0[6] { corner.alternatives.clear(); }
        let vertices1 = (0..old1.len()).map(VertexSource::Original).collect::<Vec<_>>();
        let edits = [
            PrimitiveTopologyEdit { primitive: 0, expected_positions: &old0, expected_indices: &indices0,
                vertices: &vertices0, positions: &positions0, indices: &next0 },
            PrimitiveTopologyEdit { primitive: 1, expected_positions: &old1, expected_indices: &indices1,
                vertices: &vertices1, positions: &old1, indices: &indices1 },
        ];
        let error = glb.replace_mesh_topology(0, 0, &edits).unwrap_err();
        assert!(error.contains(if case.ends_with("unskinned") { "蒙皮状态不同" } else { "缺少基础属性" }),
            "{case}: {error}");
        assert_eq!(glb.encode().unwrap(), before);
    }
}
