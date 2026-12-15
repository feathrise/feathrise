//! 复用多图元、蒙皮、形态与共享节点夹具，检查 UV 和材质写回的实际 GLB 数据。

use super::*;
use crate::data::structure::mesh::position::tests;
use base64::{Engine, engine::general_purpose::STANDARD};

fn png() -> Arc<[u8]> {
    STANDARD.decode("iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAQAAAC1HAwCAAAAC0lEQVR42mNk+A8AAQUBAScY42YAAAAASUVORK5CYII=").unwrap().into()
}

fn fixture() -> GlbStructure {
    let mut glb = tests::fixture();
    // 原夹具把两个连续三角各分一组。此处第二图元同时使用两个三角，共用 0 和 2 号点。
    glb.json["bufferViews"][9] = json!({"buffer":0,"byteOffset":352,"byteLength":12});
    glb.json["accessors"][9]["count"] = json!(6);
    glb
}

fn reopen(glb: &GlbStructure) -> GlbStructure {
    let bytes = glb.encode().unwrap();
    bevy::gltf::gltf::Gltf::from_slice(&bytes).unwrap();
    GlbStructure::from_bytes(&bytes).unwrap()
}

#[test]
fn unwrap_splits_hard_edges_and_preserves_morph_skin_and_sibling() {
    let mut glb = fixture();
    glb.json["meshes"][0]["primitives"][1]["attributes"].as_object_mut().unwrap().remove("TEXCOORD_0");
    let original = glb.json.clone();
    let faces = [(1, 0), (1, 1)];
    glb.edit_mesh_surface(0, 0, &faces, MeshSurfaceEdit::Unwrap).unwrap();
    let mut glb = reopen(&glb);
    assert_eq!(glb.json["nodes"][0]["mesh"], 1);
    assert_eq!(glb.json["nodes"][1]["mesh"], 0);
    assert_eq!(glb.json["meshes"][0], original["meshes"][0]);
    let uv = glb.primitive_uv(0, 1).unwrap().unwrap();
    assert_eq!(uv.len(), 6);
    let (_, indices) = glb.primitive_geometry(0, 1).unwrap();
    assert!(indices[..3].iter().all(|&i| uv[i as usize].x < 0.5));
    assert!(indices[3..].iter().all(|&i| uv[i as usize].x > 0.5));
    assert!(uv.iter().all(|v| v.min_element() > 0. && v.max_element() < 1.));
    for pointer in ["/attributes/JOINTS_0", "/attributes/COLOR_0", "/attributes/WEIGHTS_0", "/targets/0/POSITION"] {
        let id = glb.json["meshes"][1]["primitives"][1].pointer(pointer).unwrap().as_u64().unwrap() as usize;
        let attr = glb.read_vertex_accessor(id).unwrap();
        assert_eq!(attr.count, 6);
        assert_eq!(attr.element(indices[0] as usize).unwrap(), attr.element(indices[3] as usize).unwrap());
    }
    let before = glb.encode().unwrap();
    assert!(!glb.edit_mesh_surface(0, 1, &faces, MeshSurfaceEdit::Unwrap).unwrap());
    assert_eq!(glb.encode().unwrap(), before);
}

#[test]
fn editing_quad_preserves_diagonal_attributes_and_other_users_of_the_mesh() {
    use crate::data::EditFace;
    let mut glb = fixture();
    let original = glb.json["meshes"][0].clone();
    let face = EditFace { primitive: 1, triangles: vec![0, 1], boundary: vec![0, 1, 2, 5] };
    assert!(glb.set_edit_faces(0, std::slice::from_ref(&face)).unwrap());
    assert_eq!(glb.json["nodes"][0]["mesh"], 1);
    assert_eq!(glb.json["nodes"][1]["mesh"], 0);
    assert_eq!(glb.json["meshes"][0], original);
    let mut glb = reopen(&glb);
    assert_eq!(glb.checked_faces(1).unwrap(), [face.clone()]);
    let bytes = glb.encode().unwrap();
    assert!(glb.edit_mesh_surface(0, 1, &[(1, 1)], MeshSurfaceEdit::Assign(0)).is_err());
    assert_eq!(glb.encode().unwrap(), bytes, "不能发布只包含半个四边面的修改");
    let corners = [(1, 0), (1, 1)];
    glb.edit_mesh_surface(0, 1, &corners, MeshSurfaceEdit::Unwrap).unwrap();
    let uv = glb.primitive_uv(0, 1).unwrap().unwrap();
    let (_, indices) = glb.primitive_geometry(0, 1).unwrap();
    for [a, b] in [[0, 3], [2, 4]] {
        assert_eq!(uv[indices[a] as usize], uv[indices[b] as usize], "折面内部不能切开 UV");
    }
    glb.edit_mesh_surface(0, 1, &corners, MeshSurfaceEdit::Create { color: [1.;4], image: Some(png()) }).unwrap();
    let mut glb = reopen(&glb);
    assert_eq!(glb.checked_faces(1).unwrap(), [face]);
    assert_eq!(glb.json["meshes"][0], original);
    assert_eq!(glb.json["meshes"][1]["primitives"][1]["material"], 2);
    assert_eq!(glb.json["meshes"][1]["primitives"][0]["material"], 0);
    let parts = (0..2).map(|p| glb.primitive_geometry(0, p).unwrap()).collect::<Vec<_>>();
    let check = std::sync::atomic::AtomicBool::new(false);
    let valid = glb.json["meshes"][1]["extras"]["feathriseTopology"].clone();
    for (field, invalid) in [("/hash", json!("stale")), ("/faces/0/boundary", json!([0,2,1,5])),
        ("/faces/0/triangles", json!([0,0])), ("/faces/0/primitive", json!(2))] {
        let mut bad = valid.clone();
        *bad.pointer_mut(field).unwrap() = invalid;
        glb.json["meshes"][1]["extras"]["feathriseTopology"] = bad;
        let read = glb.mesh_editing_data(1, &parts, &check).unwrap();
        assert!(read.stale && read.faces.is_empty());
        assert!(glb.checked_faces(0).unwrap().is_empty());
    }
}

#[test]
fn transforming_one_face_does_not_move_uv_of_unselected_neighbours() {
    let mut glb = fixture();
    let old = glb.primitive_uv(0, 1).unwrap().unwrap();
    let (points, indices) = glb.primitive_geometry(0, 1).unwrap();
    let (angle, offset, scale) = (std::f32::consts::FRAC_PI_2, Vec2::new(0.2, -0.3), 1.4);
    glb.edit_mesh_surface(0, 0, &[(1, 0)], MeshSurfaceEdit::Transform { angle, offset, scale }).unwrap();
    let glb = reopen(&glb);
    let uv = glb.primitive_uv(0, 1).unwrap().unwrap();
    let (new_points, new_indices) = glb.primitive_geometry(0, 1).unwrap();
    for (i, (&before, &after)) in indices.iter().zip(&new_indices).enumerate() {
        assert_eq!(points[before as usize], new_points[after as usize]);
        let start = old[before as usize];
        let expected = if i < 3 { Vec2::splat(0.5) + (start - Vec2::splat(0.5)).perp() * scale + offset } else { start };
        assert!(uv[after as usize].distance(expected) < 1e-6);
    }
}

#[test]
fn assign_one_triangle_embeds_png_and_shares_material_on_demand() {
    let mut glb = fixture();
    glb.edit_mesh_surface(0, 0, &[(1, 1)], MeshSurfaceEdit::Create { color: [1.; 4], image: Some(png()) }).unwrap();
    let mut glb = reopen(&glb);
    let primitives = &glb.json["meshes"][1]["primitives"];
    assert_eq!(primitives[0]["material"], 0);
    assert_eq!(primitives[1]["material"], 1);
    assert_eq!(primitives[2]["material"], 2);
    for index in [1, 2] {
        let (points, indices) = glb.primitive_geometry(0, index).unwrap();
        assert_eq!((points.len(), indices.len()), (3, 3));
        assert_eq!(glb.primitive_uv(0, index).unwrap().unwrap().len(), 3);
    }
    assert_eq!(glb.json["materials"][2]["pbrMetallicRoughness"]["baseColorTexture"]["index"], 0);
    assert_eq!(glb.json["textures"][0]["source"], 0);
    let image = &glb.json["images"][0];
    assert_eq!(image["mimeType"], "image/png");
    let view = &glb.json["bufferViews"][image["bufferView"].as_u64().unwrap() as usize];
    let start = view["byteOffset"].as_u64().unwrap() as usize;
    assert_eq!(&glb.binary[start..start + png().len()], png().as_ref());
    assert!(!glb.edit_mesh_surface(0, 1, &[(2, 0)], MeshSurfaceEdit::Assign(2)).unwrap());
    assert!(glb.edit_mesh_surface(0, 1, &[(1, 0)], MeshSurfaceEdit::Assign(2)).unwrap());
    assert_eq!(reopen(&glb).json["meshes"][1]["primitives"][1]["material"], 2);
}

#[test]
fn node_material_reopens_with_standard_channels_and_only_changes_selected_faces() {
    let mut glb = fixture();
    let original = glb.json["meshes"][0].clone();
    let recipe = json!({"version":1,"base":0,"nodes":[{"kind":"Color"}]});
    glb.edit_mesh_surface(0, 0, &[(1, 0)], MeshSurfaceEdit::Nodes {
        recipe: recipe.clone(), base: png().to_vec(), factors: Some(png().to_vec()), emissive: Some(png().to_vec()),
    }).unwrap();
    let glb = reopen(&glb);
    assert_eq!(glb.json["meshes"][0], original);
    assert_eq!(glb.json["meshes"][1]["primitives"][1]["material"], 1);
    assert_eq!(glb.json["meshes"][1]["primitives"][2]["material"], 2);
    let slot = &glb.json["materials"][2];
    let pbr = &slot["pbrMetallicRoughness"];
    assert_eq!(pbr["baseColorTexture"]["index"], 0);
    assert_eq!(pbr["metallicRoughnessTexture"]["index"], 1);
    assert_eq!(pbr["roughnessFactor"], 1.0);
    assert_eq!(pbr["metallicFactor"], 1.0);
    assert_eq!(slot["emissiveTexture"]["index"], 2);
    assert_eq!(slot["emissiveFactor"], json!([1., 1., 1.]));
    let document = crate::data::AnimationDocument::from_bytes(std::path::Path::new("node.glb"), glb.encode().unwrap()).unwrap();
    assert_eq!(document.material_nodes(2), Some(&recipe));
    assert!(document.material_nodes(1).is_none());
    let before = glb.encode().unwrap();
    let mut invalid = glb;
    assert!(invalid.edit_mesh_surface(0, 1, &[(1, 0)], MeshSurfaceEdit::Nodes {
        recipe, base: png().to_vec(), factors: None, emissive: Some(vec![0; 4]),
    }).is_err());
    assert_eq!(invalid.encode().unwrap(), before);
}

#[test]
fn new_color_preserves_double_sided_faces_and_linear_factor() {
    let mut glb = fixture();
    glb.json["meshes"][0]["primitives"][0]["material"] = json!(0);
    let color = [0.25, 0.5, 0.75, 1.0];
    glb.edit_mesh_surface(0, 0, &[(0, 0)], MeshSurfaceEdit::Create { color, image: None }).unwrap();
    let glb = reopen(&glb);
    let new = &glb.json["materials"][2];
    assert_eq!(new["doubleSided"], true);
    assert_eq!(new["pbrMetallicRoughness"]["baseColorFactor"], json!(color));
}

#[test]
fn invalid_face_material_image_or_transform_never_publishes_partial_data() {
    let mut glb = fixture();
    let original = glb.encode().unwrap();
    for (face, edit) in [
        (3, MeshSurfaceEdit::Unwrap),
        (0, MeshSurfaceEdit::Assign(20)),
        (0, MeshSurfaceEdit::Create { color: [1.; 4], image: Some(Arc::from([1, 2])) }),
        (0, MeshSurfaceEdit::Transform { offset: Vec2::NAN, angle: 0., scale: 1. }),
    ] {
        assert!(glb.edit_mesh_surface(0, 0, &[(0, 0), (1, face)], edit).is_err());
        assert_eq!(glb.encode().unwrap(), original);
    }
}
