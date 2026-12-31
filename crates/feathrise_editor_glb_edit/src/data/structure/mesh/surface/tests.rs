//! 复用多图元、蒙皮、形态与共享节点夹具，检查 UV 和材质写回的实际 GLB 数据。

use super::*;
use crate::data::structure::mesh::position::tests;
use crate::data::{EditFace, PrimitiveTopologyEdit, VertexSource};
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
fn surface_topology_splits_uv_corners_without_changing_the_sibling_or_old_seams() {
    let mut glb = fixture();
    let cancel = AtomicBool::new(false);
    // 第二图元的两个面在几何上共用 0、2 号点，仅第二套 UV 在这两个点分离。
    let sibling = glb.json["meshes"][0].clone();
    glb.set_uv_seams(0, &[(0, 1)], true).unwrap();
    let (old, indices) = glb.primitive_geometry(0, 1).unwrap();
    let uv = glb.primitive_uv(0, 1).unwrap().unwrap();
    let rows = [0, 1, 2, 3, 0, 2];
    let points = rows.map(|i| old[i]);
    let sources = rows.map(VertexSource::Original);
    let edit = PrimitiveTopologyEdit { primitive: 1, expected_positions: &old, expected_indices: &indices,
        positions: &points, vertices: &sources, indices: &[0,1,2,4,5,3] };
    let mut layers = [rows.map(|i| uv[i]).to_vec(), rows.map(|i| uv[i]).to_vec()];
    layers[1][4] += Vec2::X;
    layers[1][5] -= Vec2::Y;
    assert!(glb.replace_surface_topology(0, 1, &[edit], &[&layers], vec![], vec![(1,2),(1,3)], &cancel).unwrap());
    let glb = reopen(&glb);
    assert_eq!(glb.uv_seams(0).unwrap(), [(0,1),(1,2),(1,3)]);
    assert_eq!(glb.json["meshes"][0], sibling);
    let primitive = &glb.json["meshes"][1]["primitives"][1];
    for (layer, expected) in layers.iter().enumerate() {
        let values = glb.read_uv_layer(primitive, &format!("TEXCOORD_{layer}"), rows.len(), &cancel).unwrap().unwrap();
        assert_eq!(&values, expected);
    }
    for path in ["/attributes/JOINTS_0","/attributes/WEIGHTS_0","/attributes/COLOR_0","/targets/0/POSITION"] {
        let data = glb.read_vertex_accessor(index_value(primitive.pointer(path).unwrap()).unwrap()).unwrap();
        assert_eq!(data.element(4).unwrap(), data.element(0).unwrap());
        assert_eq!(data.element(5).unwrap(), data.element(2).unwrap());
    }
}

#[test]
fn surface_topology_interpolates_attributes_and_accepts_explicit_uv_and_new_polygon() {
    let mut glb = fixture();
    let (old, indices) = glb.primitive_geometry(0, 1).unwrap();
    let mut points = old.clone();
    // 一次会话内先插点，再沿法线方向移动。形态差量、颜色、蒙皮仍只按两端点插值。
    let offset = Vec3::Z * 0.25;
    points.push((old[0] + old[1]) * 0.5 + offset);
    let mut vertices = (0..4).map(VertexSource::Original).collect::<Vec<_>>();
    vertices.push(VertexSource::InterpolatedOffset { weights: vec![(0,0.5),(1,0.5)], offset });
    let edit = PrimitiveTopologyEdit { primitive: 1, expected_positions: &old, expected_indices: &indices,
        positions: &points, vertices: &vertices, indices: &[0,4,2,4,1,2,0,2,3] };
    let mut uv = glb.primitive_uv(0, 1).unwrap().unwrap();
    uv.push(Vec2::new(-0.25, 1.25));
    let face = EditFace { primitive: 1, triangles: vec![0,1,2], boundary: vec![0,1,4,2,8] };
    glb.replace_surface_topology(0, 0, &[edit], &[std::slice::from_ref(&uv)], vec![face.clone()],
        vec![(1,0),(1,3)], &AtomicBool::new(false)).unwrap();
    let glb = reopen(&glb);
    assert_eq!(glb.checked_faces(1).unwrap(), [face]);
    assert_eq!(glb.uv_seams(0).unwrap(), [(1,0),(1,3)]);
    assert_eq!(glb.primitive_geometry(0, 1).unwrap().0, points);
    assert_eq!(glb.primitive_uv(0, 1).unwrap().unwrap(), uv);
    let primitive = &glb.json["meshes"][1]["primitives"][1];
    let delta = glb.read_vertex_accessor(index_field(&primitive["targets"][0], "POSITION").unwrap()).unwrap();
    assert_eq!(delta.element(4).unwrap(), delta.element(0).unwrap());
    for (name, expected) in [("COLOR_0", [0.5, 0.5]), ("WEIGHTS_0", [0.625, 0.375])] {
        let attr = glb.read_vertex_accessor(index_field(&primitive["attributes"], name).unwrap()).unwrap();
        let row = attr.element(4).unwrap();
        assert_eq!([0,1].map(|k| attr.component(row, k).unwrap()), expected);
    }
}

#[test]
fn surface_topology_rejects_missing_layers_and_invalid_seams_atomically() {
    let mut glb = fixture();
    let (points, indices) = glb.primitive_geometry(0, 1).unwrap();
    let vertices = (0..4).map(VertexSource::Original).collect::<Vec<_>>();
    let before = glb.encode().unwrap();
    for (layers, edge) in [(vec![], 0), (vec![vec![Vec2::X; 4]], 2), (vec![vec![Vec2::X; 3]], 0)] {
        let edit = PrimitiveTopologyEdit { primitive: 1, expected_positions: &points, expected_indices: &indices,
            positions: &points, vertices: &vertices, indices: &indices };
        let face = EditFace { primitive: 1, triangles: vec![0,1], boundary: vec![0,1,2,5] };
        assert!(glb.replace_surface_topology(0, 0, &[edit], &[&layers], vec![face],
            vec![(1, edge)], &AtomicBool::new(false)).is_err());
        assert_eq!(glb.encode().unwrap(), before);
    }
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
    let glb = reopen(&glb);
    assert_eq!(glb.json["meshes"][1]["primitives"][1]["material"], 2);
    assert_eq!(glb.json["meshes"][1]["primitives"].as_array().unwrap().len(), 2);
    assert_eq!(glb.primitive_geometry(0, 1).unwrap().1.len(), 6);
}

#[test]
fn material_assignment_combines_independent_accessors_without_welding_corners() {
    let mut glb = fixture();
    let sibling = glb.json["meshes"][0].clone();
    glb.edit_mesh_surface(0, 0, &[(1, 1)], MeshSurfaceEdit::Create { color: [1.; 4], image: None }).unwrap();
    let mut glb = reopen(&glb);
    let before = glb.json["meshes"][1]["primitives"].as_array().unwrap();
    assert_eq!(before.len(), 3);
    assert_ne!(before[1]["attributes"]["POSITION"], before[2]["attributes"]["POSITION"]);
    // 不同图元可有重合的三角和完全相同的位置。核对每个实际渲染角的属性原字节。
    let values = |doc: &GlbStructure, path: &str| {
        let mut bytes = Vec::new();
        for (p, part) in doc.json["meshes"][1]["primitives"].as_array().unwrap().iter().enumerate() {
            let data = doc.read_vertex_accessor(index_value(part.pointer(path).unwrap()).unwrap()).unwrap();
            for v in doc.primitive_geometry(0, p).unwrap().1 { bytes.extend_from_slice(data.element(v as usize).unwrap()); }
        }
        bytes
    };
    let first = glb.clone();
    assert!(glb.edit_mesh_surface(0, 1, &[(0, 0), (1, 0), (2, 0)], MeshSurfaceEdit::Assign(0)).unwrap());
    let mut glb = reopen(&glb);
    assert_eq!(glb.json["meshes"][0], sibling);
    assert_eq!(glb.json["meshes"][1]["primitives"].as_array().unwrap().len(), 1);
    assert_eq!(glb.primitive_geometry(0, 0).unwrap().0.len(), 9);
    for path in ["/attributes/POSITION", "/attributes/NORMAL", "/attributes/TANGENT", "/attributes/COLOR_0",
        "/attributes/TEXCOORD_0", "/attributes/JOINTS_0", "/attributes/WEIGHTS_0", "/targets/0/POSITION"] {
        assert_eq!(values(&glb, path), values(&first, path), "{path}");
    }
    let bytes = glb.encode().unwrap();
    assert!(!glb.edit_mesh_surface(0, 1, &[(0, 2)], MeshSurfaceEdit::Assign(0)).unwrap());
    assert_eq!(glb.encode().unwrap(), bytes);
}

#[test]
fn reassigning_an_existing_slot_merges_duplicates_and_keeps_unsaved_slot_edits() {
    use crate::data::{AnimationDocument, MaterialSlot};
    let mut doc = AnimationDocument::from_bytes(std::path::Path::new("slots.glb"), fixture().encode().unwrap()).unwrap();
    let slot = MaterialSlot { node: 0, primitive: 0 };
    let edit = doc.plan_material(slot, 1).unwrap();
    doc.apply_material(&edit, true).unwrap();
    // 尚未保存的直接拖拽已使两个图元都用 1 号材质。面分配应只合并，不改变兄弟节点。
    let mut after = doc.edit_surface_if_changed(0, |draft| {
        let mesh = draft.node(0)?.mesh.unwrap();
        assert_eq!(draft.json["meshes"][mesh]["primitives"][0]["material"], 1);
        draft.edit_mesh_surface(0, mesh, &[(0, 0)], MeshSurfaceEdit::Assign(1))
    }).unwrap().unwrap();
    assert_eq!(doc.material_slot_count(0), 2);
    assert_eq!(after.material_slot_count(0), 1);
    assert_eq!(after.slot_material(slot), Some(Some(1)));
    assert_eq!(after.slot_material(MaterialSlot { node: 1, ..slot }), Some(Some(0)));
    let edit = after.plan_material(slot, 0).unwrap();
    after.apply_material(&edit, true).unwrap();
    let saved = GlbStructure::from_bytes(&after.encode().unwrap()).unwrap();
    let mesh = saved.node(0).unwrap().mesh.unwrap();
    assert_eq!(saved.json["meshes"][mesh]["primitives"][0]["material"], 0);
    assert_eq!(saved.primitive_geometry(0, 0).unwrap().1.len(), 9);
    assert!(saved.primitive_geometry(0, 1).is_err());
    assert_eq!(saved.primitive_geometry(1, 1).unwrap().1.len(), 6);
}

#[test]
fn merging_materials_moves_polygon_boundaries_and_seams_with_original_triangles() {
    use crate::data::EditFace;
    let mut glb = fixture();
    glb.set_edit_faces(0, &[EditFace { primitive: 1, triangles: vec![0, 1], boundary: vec![0, 1, 2, 5] }]).unwrap();
    glb.set_uv_seams(0, &[(0, 1), (1, 5)], true).unwrap();
    glb.edit_mesh_surface(0, 1, &[(1, 0), (1, 1)], MeshSurfaceEdit::Assign(0)).unwrap();
    let glb = reopen(&glb);
    assert_eq!(glb.checked_faces(1).unwrap(), [EditFace {
        primitive: 0, triangles: vec![1, 2], boundary: vec![3, 4, 5, 8],
    }]);
    assert_eq!(glb.uv_seams(0).unwrap(), [(0, 1), (0, 8)]);
}

#[test]
fn incompatible_channels_or_primitive_metadata_keep_their_own_material_part() {
    for variant in 0..4 {
        let mut glb = fixture();
        let part = &mut glb.json["meshes"][0]["primitives"][1];
        match variant {
            0 => { part["attributes"].as_object_mut().unwrap().remove("TEXCOORD_0"); }
            1 => part["attributes"]["COLOR_0"] = json!(2), // FLOAT VEC4 和归一化 U8 VEC4
            2 => part["targets"][0] = json!({"NORMAL":7}),
            _ => part["extras"] = json!({"tag":"separate"}),
        }
        glb.edit_mesh_surface(0, 0, &[(1, 0), (1, 1)], MeshSurfaceEdit::Assign(0)).unwrap();
        let glb = reopen(&glb);
        let parts = glb.json["meshes"][1]["primitives"].as_array().unwrap();
        assert_eq!(parts.len(), 2);
        assert!(parts.iter().all(|p| p["material"] == 0));
    }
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

// 沿用真实 GLB 夹具的蒙皮、颜色、形态和共享节点，只移除重复覆盖首三角的另一图元。
fn folded_pair() -> GlbStructure {
    let mut glb = fixture();
    glb.json["meshes"][0]["primitives"].as_array_mut().unwrap().remove(0);
    glb
}

fn corners(glb: &GlbStructure, part: usize) -> Vec<Vec2> {
    let uv = glb.primitive_uv(0, part).unwrap().unwrap();
    glb.primitive_geometry(0, part).unwrap().1.iter().map(|&v| uv[v as usize]).collect()
}

#[test]
fn uv_seam_splits_and_unmarks_across_a_material_split_without_a_face_selection() {
    let mut glb = folded_pair();
    assert_eq!(glb.uv_islands(0).unwrap(), [vec![(0,0),(0,1)]]);
    let edit = |edge, marked| MeshSurfaceEdit::Seams { edges: vec![edge], marked };
    assert!(glb.edit_mesh_surface(0, 0, &[], edit((0,3), true)).unwrap());
    assert!(!glb.edit_mesh_surface(0, 1, &[], edit((0,3), true)).unwrap());
    assert!(glb.uv_seams(1).unwrap().is_empty());
    assert_eq!(glb.uv_islands(0).unwrap().len(), 2);
    glb.edit_mesh_surface(0, 1, &[(0,1)], MeshSurfaceEdit::Assign(0)).unwrap();
    let mut glb = reopen(&glb);
    assert_eq!(glb.uv_seams(0).unwrap(), [(1,0)]);
    assert_eq!(glb.uv_islands(0).unwrap(), [vec![(0,0)], vec![(1,0)]]);
    assert!(glb.edit_mesh_surface(0, 1, &[], edit((1,0), false)).unwrap());
    assert_eq!(glb.uv_islands(0).unwrap(), [vec![(0,0),(1,0)]]);
}

#[test]
fn seam_unwrap_welds_old_uv_cuts_and_preserves_intrinsic_lengths_on_a_fold() {
    let mut glb = folded_pair();
    let selected = [(0,0),(0,1)];
    glb.edit_mesh_surface(0, 0, &selected, MeshSurfaceEdit::Unwrap).unwrap();
    assert_eq!(glb.uv_islands(0).unwrap().len(), 2);
    glb.edit_mesh_surface(0, 1, &selected, MeshSurfaceEdit::UnwrapSeams).unwrap();
    let mut glb = reopen(&glb);
    assert_eq!(glb.uv_islands(0).unwrap(), [selected.to_vec()]);
    let (positions, indices) = glb.primitive_geometry(0, 0).unwrap();
    let xyz = indices.iter().map(|&v| positions[v as usize]).collect::<Vec<_>>();
    let uv = corners(&glb, 0);
    let scale = uv[0].distance(uv[1]) / xyz[0].distance(xyz[1]);
    for i in 0..6 {
        let j = 3 * (i/3) + (i+1)%3;
        assert!((uv[i].distance(uv[j]) - scale * xyz[i].distance(xyz[j])).abs() < 1e-6);
    }
    assert!(!glb.edit_mesh_surface(0, 1, &selected, MeshSurfaceEdit::UnwrapSeams).unwrap());
}

#[test]
fn pack_preserves_relative_density_rotation_unselected_corners_and_seam_identity() {
    let mut glb = folded_pair();
    glb.edit_mesh_surface(0, 0, &[(0,0)], MeshSurfaceEdit::Transform {
        offset: Vec2::new(-3., 5.), angle: 0.3, scale: 2.,
    }).unwrap();
    let transformed = corners(&glb, 0);
    assert_eq!(glb.uv_islands(0).unwrap().len(), 2);
    let mut partial = glb.clone();
    partial.edit_mesh_surface(0, 1, &[(0,0)], MeshSurfaceEdit::Pack).unwrap();
    assert_eq!(&corners(&reopen(&partial), 0)[3..], &transformed[3..]);
    glb.edit_mesh_surface(0, 1, &[(0,0),(0,1)], MeshSurfaceEdit::Pack).unwrap();
    let mut glb = reopen(&glb);
    let packed = corners(&glb, 0);
    let scale = packed[0].distance(packed[1]) / transformed[0].distance(transformed[1]);
    for i in 0..6 {
        let j = 3 * (i/3) + (i+1)%3;
        assert!(packed[i].min_element() > 0. && packed[i].max_element() < 1.);
        assert!((packed[i] - packed[j]).distance((transformed[i] - transformed[j]) * scale) < 1e-6);
    }
    assert_eq!(glb.uv_islands(0).unwrap().len(), 2);
    let old = glb.encode().unwrap();
    assert!(!glb.edit_mesh_surface(0, 1, &[(0,0),(0,1)], MeshSurfaceEdit::Pack).unwrap());
    assert_eq!(glb.encode().unwrap(), old);
}

#[test]
fn missing_uv_and_cancel_do_not_publish_but_marking_and_unwrap_work_without_uv() {
    let mut glb = folded_pair();
    glb.json["meshes"][0]["primitives"][0]["attributes"].as_object_mut().unwrap().remove("TEXCOORD_0");
    let selected = [(0,0),(0,1)];
    let before = glb.encode().unwrap();
    assert!(glb.uv_islands(0).unwrap().is_empty());
    assert!(glb.edit_mesh_surface(0, 0, &selected, MeshSurfaceEdit::Pack).is_err());
    let cancelled = AtomicBool::new(true);
    assert!(glb.edit_mesh_surface_cancellable(0, 0, &selected, MeshSurfaceEdit::UnwrapSeams, &cancelled).is_err());
    assert!(glb.uv_layout(0, &cancelled).is_err());
    assert_eq!(glb.encode().unwrap(), before);
    glb.edit_mesh_surface(0, 0, &[], MeshSurfaceEdit::Seams { edges: vec![(0,2)], marked: true }).unwrap();
    glb.edit_mesh_surface(0, 1, &selected, MeshSurfaceEdit::UnwrapSeams).unwrap();
    let glb = reopen(&glb);
    assert_eq!(glb.uv_seams(0).unwrap(), [(0,2)]);
    assert_eq!(glb.uv_islands(0).unwrap().len(), 2);
    let uv = corners(&glb, 0);
    assert!(uv[0] != uv[3] && uv[2] != uv[4]);
}

fn chart(positions: Vec<Vec3>, indices: Vec<u32>) -> Parts {
    let selected = (0..indices.len()/3).collect();
    BTreeMap::from([(0, Part { positions, indices, selected, uv: None })])
}

#[test]
fn packing_six_equal_islands_twice_preserves_rows_after_float_rounding() {
    let mut parts = chart(
        (0..6).flat_map(|i| [Vec3::ZERO, Vec3::X, Vec3::X + Vec3::Y, Vec3::Y]
            .map(|p| p + Vec3::Z * i as f32)).collect(),
        (0..6).flat_map(|i| [0,1,2,0,2,3].map(|v| v + i*4)).collect(),
    );
    let pack = |parts: &Parts| unwrap::layout(parts, &[], &[], MeshSurfaceEdit::Pack, &AtomicBool::new(false)).unwrap();
    // 六座形状相同但互不相连的岛，分别验证正方形、极宽、极高以及高度贴近舍入分界的情形。
    for height in [1., 1e-5, 1e5, 12. * f32::EPSILON] {
        parts.get_mut(&0).unwrap().uv = Some([Vec2::ZERO, Vec2::X, Vec2::new(1., height), Vec2::Y * height].repeat(6));
        let first = pack(&parts);
        assert_eq!(first.len(), 12);
        let mut saved = Vec::new();
        for island in 0..6 {
            saved.extend(first[&(0, 2*island)]);
            saved.push(first[&(0, 2*island+1)][2]);
        }
        parts.get_mut(&0).unwrap().uv = Some(saved);
        assert!(pack(&parts).is_empty(), "等高岛重复排列产生了改动，高度 {height}");
    }
}

#[test]
fn automatic_projection_respects_marked_coplanar_edges_and_closed_unwrap_requires_cuts() {
    let parts = chart(vec![Vec3::ZERO,Vec3::X,Vec3::X+Vec3::Y,Vec3::Y], vec![0,1,2,0,2,3]);
    let cancel = AtomicBool::new(false);
    let project = |seams: &[(usize,usize)]| unwrap::layout(&parts, &[], seams, MeshSurfaceEdit::Unwrap, &cancel).unwrap();
    let plain = project(&[]);
    let marked = project(&[(0,3)]);
    assert_eq!(plain[&(0,0)][0], plain[&(0,1)][0]);
    assert_ne!(marked[&(0,0)][0], marked[&(0,1)][0]);
    let tetra = chart(vec![Vec3::ZERO,Vec3::X,Vec3::Y,Vec3::Z], vec![0,2,1,0,1,3,1,2,3,2,0,3]);
    assert!(unwrap::layout(&tetra, &[], &[], MeshSurfaceEdit::UnwrapSeams, &cancel).unwrap_err().contains("接缝"));
}

#[test]
fn conformal_chart_closes_a_curved_fan_without_cutting_the_interior() {
    let parts = chart(vec![0.4*Vec3::Z,Vec3::X,Vec3::Y,-Vec3::X,-Vec3::Y],
        vec![0,1,2, 0,2,3, 0,3,4, 0,4,1]);
    let uv = unwrap::layout(&parts, &[], &[], MeshSurfaceEdit::UnwrapSeams, &AtomicBool::new(false)).unwrap();
    for i in 0..4 {
        let [a,b,c] = uv[&(0,i)];
        assert_eq!(a, uv[&(0,0)][0]);
        assert_eq!(c, uv[&(0,(i+1)%4)][1]);
        assert!((b-a).perp_dot(c-a) < 0.);
    }
}
