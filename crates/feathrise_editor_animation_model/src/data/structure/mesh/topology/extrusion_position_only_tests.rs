//! 只有位置目标的挤出也要为新侧壁生成方向差值，不改变原有顶帽。

use super::*;
use bevy::prelude::Vec2;

fn saved_position_only_extrusion(with_directions: bool) -> GlbStructure {
    let mut glb = fixture();
    let target = &glb.json["meshes"][0]["primitives"][0]["targets"][0];
    assert!(target.get("POSITION").is_some());
    assert!(target.get("NORMAL").is_none() && target.get("TANGENT").is_none());
    if !with_directions {
        let attributes = glb.json["meshes"][0]["primitives"][0]["attributes"].as_object_mut().unwrap();
        attributes.remove("NORMAL");
        attributes.remove("TANGENT");
    }
    let mut binary = glb.binary.to_vec();
    // 形态改变侧壁边的方向，避免零形变使丢失的方向目标无法观察。
    let offset = 304 + 12 + 4;
    binary[offset..offset + 4].copy_from_slice(&0.2_f32.to_le_bytes());
    glb.binary = binary.into();
    let original = glb.json["meshes"][0].clone();
    let (old, old_indices) = glb.primitive_geometry(0, 0).unwrap();
    let (vertices, positions, indices) = extrusion_edit(&old);
    let edit = PrimitiveTopologyEdit { primitive: 0, expected_positions: &old, expected_indices: &old_indices,
        vertices: &vertices, positions: &positions, indices: &indices };
    assert!(glb.replace_mesh_topology(0, 0, &[edit]).unwrap());
    let bytes = glb.encode().unwrap();
    bevy::gltf::gltf::Gltf::from_slice(&bytes).unwrap();
    let reopened = GlbStructure::from_bytes(&bytes).unwrap();
    assert_eq!(reopened.json["meshes"][0], original, "共享原节点不可被改写");
    assert_eq!(reopened.primitive_geometry(0, 0).unwrap(), (positions, indices));
    assert_eq!(reopened.primitive_geometry(1, 0).unwrap(), (old, old_indices));
    reopened
}

fn check_new_side_direction(name: &str) {
    let glb = saved_position_only_extrusion(true);
    let target = &glb.json["meshes"][1]["primitives"][0]["targets"][0];
    assert!(target.get("POSITION").is_some());
    let accessor = target.get(name).and_then(serde_json::Value::as_u64)
        .unwrap_or_else(|| panic!("仅含 POSITION 的形态挤出后缺少新侧壁 {name} 差值"));
    let data = glb.read_vertex_accessor(accessor as usize).unwrap();
    for vertex in [0, 4] {
        let element = data.element(vertex).unwrap();
        assert!((0..3).all(|axis| data.component(element, axis).unwrap().abs() < 1e-6),
            "无原始方向目标时，原角和顶帽的 {name} 差值应保持为零");
    }
    let side = data.element(7).unwrap();
    assert!(data.component(side, 0).unwrap().abs() > 0.01,
        "侧壁的 {name} 差值必须反映实际形态后的方向");
    let position = glb.read_vertex_accessor(target["POSITION"].as_u64().unwrap() as usize).unwrap();
    let points = glb.primitive_geometry(0, 0).unwrap().0;
    let deformed = [7, 8, 10].map(|vertex| {
        let element = position.element(vertex).unwrap();
        points[vertex] + Vec3::new(position.component(element, 0).unwrap() as f32,
            position.component(element, 1).unwrap() as f32, position.component(element, 2).unwrap() as f32)
    });
    let normal = (deformed[1] - deformed[0]).cross(deformed[2] - deformed[0]).normalize();
    let expected = if name == "NORMAL" { normal } else {
        let uv = [7, 8, 10].map(|vertex| {
            let value = components(&glb, 1, 0, "TEXCOORD_0", vertex);
            Vec2::new(value[0] as f32, value[1] as f32)
        });
        let edge = deformed[1] - deformed[0];
        let other = deformed[2] - deformed[0];
        let du = uv[1] - uv[0];
        let dv = uv[2] - uv[0];
        let tangent = (edge * dv.y - other * du.y) / (du.x * dv.y - du.y * dv.x);
        (tangent - normal * normal.dot(tangent)).normalize()
    };
    let base = components(&glb, 1, 0, name, 7);
    let actual = (Vec3::new(base[0] as f32, base[1] as f32, base[2] as f32)
        + Vec3::new(data.component(side, 0).unwrap() as f32, data.component(side, 1).unwrap() as f32,
            data.component(side, 2).unwrap() as f32)).normalize();
    assert!(actual.abs_diff_eq(expected, 1e-5), "{name} 须与实际形态目标下的侧壁一致");
}

#[test]
fn position_only_morph_generates_new_extrusion_side_normals() {
    check_new_side_direction("NORMAL");
}

#[test]
fn position_only_morph_generates_new_extrusion_side_tangents() {
    check_new_side_direction("TANGENT");
}

#[test]
fn position_only_morph_does_not_invent_absent_base_directions() {
    let glb = saved_position_only_extrusion(false);
    let primitive = &glb.json["meshes"][1]["primitives"][0];
    for name in ["NORMAL", "TANGENT"] {
        assert!(primitive["attributes"].get(name).is_none());
        assert!(primitive["targets"][0].get(name).is_none());
    }
    assert!(primitive["targets"][0].get("POSITION").is_some());
}
