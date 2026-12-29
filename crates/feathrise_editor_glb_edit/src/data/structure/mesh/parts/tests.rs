//! 覆盖共享图元、坐标变换和带作者配方的场景。重新解析文件检查真实可保存的结果。
use super::*;
use bevy::math::Vec3;
use feathrise_scene_content::{SCENE_SCHEMA_VERSION, ScenePlacementAssetTarget, ScenePlacementsAsset};
use feathrise_scene_glb::{read_scene_placements, replace_scene_author_placements, write_scene_placements_glb};
use std::path::Path;

static CANCEL: AtomicBool = AtomicBool::new(false);

fn fixture() -> GlbStructure {
    let mut glb = super::super::position::tests::fixture();
    for i in [0, 1] {
        glb.json["nodes"][i].as_object_mut().unwrap().remove("skin");
        let p = glb.json["meshes"][0]["primitives"][i].as_object_mut().unwrap();
        p.remove("targets");
        let attrs = p["attributes"].as_object_mut().unwrap();
        attrs.remove("JOINTS_0");
        attrs.remove("WEIGHTS_0");
    }
    let mesh = glb.json["meshes"][0].as_object_mut().unwrap();
    mesh.remove("extras");
    mesh.remove("weights");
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
fn moving_origin_compensates_geometry_and_child_without_changing_a_shared_mesh() {
    let mut glb = fixture();
    glb.json["nodes"][0]["translation"] = json!([2., 1., 3.]);
    glb.json["nodes"][0]["rotation"] = json!([0., 0.6, 0., 0.8]);
    glb.json["nodes"][0]["scale"] = json!([2., 0.5, 1.]);
    let child = list(&glb.json, "nodes").unwrap().len();
    push(&mut glb.json, "nodes", json!({"translation": [0.3, 0.6, 0.4]}));
    glb.json["nodes"][0]["children"] = json!([child]);
    glb.replace_uv_seams(0, &[(1, 0), (1, 4)]).unwrap();
    let bytes = glb.encode().unwrap();
    let doc = AnimationDocument::from_glb_bytes(Path::new("origin.glb"), bytes.clone()).unwrap();
    let offset = Vec3::new(0.25, 2., -1.);
    assert!(doc.move_mesh_origin(0, Vec3::ZERO, false, &CANCEL).unwrap().is_none());
    assert!(doc.move_mesh_origin(0, offset, false, &AtomicBool::new(true)).is_err());
    let moved = doc.move_mesh_origin(0, offset, false, &CANCEL).unwrap().unwrap();
    assert_eq!(moved.disk_bytes().as_ref(), &bytes);
    let saved = GlbStructure::from_bytes(&moved.encode().unwrap()).unwrap();
    let original = glb.node_world_matrix(0).unwrap();
    let changed = saved.node_world_matrix(0).unwrap();
    assert!(original.transform_point3(offset).abs_diff_eq(changed.transform_point3(Vec3::ZERO), 2e-5));
    assert!(glb.node_world_matrix(child).unwrap().abs_diff_eq(saved.node_world_matrix(child).unwrap(), 2e-5));
    assert_eq!(saved.node(1).unwrap().mesh, Some(0));
    assert_eq!(glb.uv_seams(0).unwrap(), saved.uv_seams(0).unwrap());
    for index in [0, 1] {
        let (a, indices) = glb.primitive_geometry(0, index).unwrap();
        let (b, new_indices) = saved.primitive_geometry(0, index).unwrap();
        assert_eq!(indices, new_indices);
        for (x, y) in a.into_iter().zip(b) {
            assert!(original.transform_point3(x).abs_diff_eq(changed.transform_point3(y), 2e-5));
        }
    }
}

#[test]
fn separate_partial_primitive_copies_attributes_and_seams_then_joins_at_original_position() {
    let mut glb = fixture();
    glb.json["nodes"][0]["translation"] = json!([2., 1., 3.]);
    glb.replace_uv_seams(0, &[(1, 0), (1, 4)]).unwrap();
    let split = reopen(&glb.separate_mesh_faces(0, &[(1, 1)], &CANCEL).unwrap());
    assert_eq!(split.json["nodes"][3]["translation"], glb.json["nodes"][0]["translation"]);
    assert_eq!(split.json["meshes"][0], glb.json["meshes"][0]);
    assert_eq!(split.node(1).unwrap().mesh, Some(0));
    assert_eq!(split.uv_seams(0).unwrap(), [(1, 0)]);
    assert_eq!(split.uv_seams(3).unwrap(), [(0, 1)]);
    let index = split.node(3).unwrap().mesh.unwrap();
    let primitive = &split.json["meshes"][index]["primitives"][0];
    assert_eq!(primitive["material"], 1);
    let colors = index_field(&primitive["attributes"], "COLOR_0").unwrap();
    assert_eq!(split.json["accessors"][colors]["normalized"], true);
    let colors = split.read_vertex_accessor(colors).unwrap();
    let uv = split.primitive_uv(3, 0).unwrap().unwrap();
    let (positions, indices) = split.primitive_geometry(3, 0).unwrap();
    assert_eq!(positions.len(), 3);
    let (source, original) = glb.primitive_geometry(0, 1).unwrap();
    let original_uv = glb.primitive_uv(0, 1).unwrap().unwrap();
    let original_colors = glb.read_vertex_accessor(4).unwrap();
    for (&before, &after) in original[3..].iter().zip(&indices) {
        assert_eq!(positions[after as usize], source[before as usize]);
        assert_eq!(uv[after as usize], original_uv[before as usize]);
        assert_eq!(colors.element(after as usize).unwrap(), original_colors.element(before as usize).unwrap());
    }
    let joined = reopen(&split.join_mesh_nodes(0, 3, None, false, false, &CANCEL, |_, first| {
        assert_eq!(first, 2);
        Ok(())
    }).unwrap());
    assert_eq!(joined.primitive_geometry(0, 2).unwrap(), (positions, indices));
    assert_eq!(joined.uv_seams(0).unwrap(), [(1, 0), (2, 1)]);
    assert_eq!(joined.json["scenes"][0]["nodes"], json!([0, 1, 2]));
}

#[test]
fn bone_collection_lock_preserves_children_when_splitting_or_joining_meshes() {
    use crate::data::{BONE_LOCKED, BoneCollectionEdit::SetLocked, tests::with_bone_group};
    let mut glb = fixture();
    glb.json["scenes"][0]["nodes"] = json!([0, 2]);
    glb.json["nodes"][2]["children"] = json!([1]);
    let doc = AnimationDocument::from_glb_bytes(Path::new("parts.glb"), glb.encode().unwrap()).unwrap();
    let doc = with_bone_group(&doc, &[2], SetLocked { index: 0, locked: true });
    let glb = doc.source_structure();
    assert_eq!(glb.separate_mesh_faces(1, &[(1, 1)], &CANCEL).unwrap_err(), BONE_LOCKED);
    let join = |copy| glb.join_mesh_nodes(0, 1, None, false, copy, &CANCEL, |_, _| Ok(()));
    assert_eq!(join(false).unwrap_err(), BONE_LOCKED);
    assert_eq!(join(true).unwrap().node(2).unwrap().children, [1]);
}

#[test]
fn joining_meshes_cannot_consume_a_constraint_target_but_copying_is_safe() {
    use crate::data::{RigConstraint, RigEdit, RigKind};
    let mut glb = fixture();
    glb.edit_rig(RigEdit::Add(RigConstraint {node:2, target:1, kind:RigKind::Parent, enabled:true, weight:1.})).unwrap();
    let before = glb.encode().unwrap();
    let join = |copy| glb.join_mesh_nodes(0, 1, None, false, copy, &CANCEL, |_, _| Ok(()));
    assert!(join(false).is_err());
    assert_eq!(glb.encode().unwrap(), before);
    let copied = reopen(&join(true).unwrap());
    assert_eq!(copied.json["scenes"][0]["nodes"], json!([0,1,2]));
    assert_eq!(copied.json["extras"], glb.json["extras"]);
}

#[test]
fn joining_mirrored_sibling_preserves_face_and_winding_after_filtering() {
    let mut glb = fixture();
    glb.json["nodes"][0]["translation"] = json!([1., 0., 0.]);
    glb.json["nodes"][1]["translation"] = json!([4., 0., 0.]);
    glb.json["nodes"][1]["scale"] = json!([-2., 1., 1.]);
    glb.set_edit_faces(1, &[EditFace { primitive: 1, triangles: vec![0, 1], boundary: vec![0, 1, 2, 5] }]).unwrap();
    glb.replace_uv_seams(1, &[(1, 0)]).unwrap();
    let joined = glb.join_mesh_nodes(0, 1, None, false, true, &CANCEL, |result, first| {
        assert!(result.retain_mesh_primitives(0, &[]).is_err());
        assert!(result.retain_mesh_primitives(0, &[1, 0]).is_err());
        result.retain_mesh_primitives(0, &[0, first + 1])
    }).unwrap();
    let joined = reopen(&joined);
    let (positions, indices) = joined.primitive_geometry(0, 1).unwrap();
    assert_eq!(positions[1], Vec3::X);
    assert_eq!(indices, [0, 2, 1, 0, 3, 2]);
    assert_eq!(joined.uv_seams(0).unwrap(), [(1, 2)]);
    assert_eq!(joined.checked_faces(joined.node(0).unwrap().mesh.unwrap()).unwrap().len(), 1);
    assert_eq!(joined.primitive_geometry(1, 1).unwrap(), glb.primitive_geometry(1, 1).unwrap());
}

#[test]
fn subtraction_inverts_normals_and_tangent_handedness_but_leaves_winding_to_clipping() {
    let glb = fixture();
    let joined = glb.join_mesh_nodes(0, 1, None, true, false, &CANCEL, |_, _| Ok(())).unwrap();
    let node = joined.node(0).unwrap().mesh.unwrap();
    let attributes = &joined.json["meshes"][node]["primitives"][2]["attributes"];
    let normals = joined.read_frames(attributes, "NORMAL", 4, 3, None).unwrap().unwrap();
    let tangents = joined.read_frames(attributes, "TANGENT", 4, 4, None).unwrap().unwrap();
    assert_eq!(&normals[..3], [0., 0., -1.]);
    assert_eq!(&tangents[..4], [1., 0., 0., -1.]);
    assert_eq!(joined.primitive_geometry(0, 2).unwrap().1, [0, 1, 2]);
}

#[test]
fn invalid_selection_bound_mesh_and_interrupted_join_leave_original_untouched() {
    let mut glb = fixture();
    glb.set_edit_faces(0, &[EditFace { primitive: 1, triangles: vec![0, 1], boundary: vec![0, 1, 2, 5] }]).unwrap();
    let before = glb.encode().unwrap();
    for faces in [&[][..], &[(1, 0)], &[(1, 42)], &[(0, 0), (1, 0), (1, 1)]] {
        assert!(glb.separate_mesh_faces(0, faces, &CANCEL).is_err());
    }
    assert!(glb.separate_mesh_faces(0, &[(0, 0)], &AtomicBool::new(true)).is_err());
    assert!(glb.join_mesh_nodes(0, 1, None, false, false, &CANCEL, |_, _| Err("取消".into())).is_err());
    assert_eq!(before, glb.encode().unwrap());
    let skinned = super::super::position::tests::fixture();
    assert!(skinned.separate_mesh_faces(0, &[(0, 0)], &CANCEL).is_err());
    assert!(skinned.join_mesh_nodes(0, 1, None, false, false, &CANCEL, |_, _| Ok(())).is_err());
    glb.json["scenes"][0]["nodes"] = json!([1, 2]);
    glb.json["nodes"][1]["children"] = json!([0]);
    assert!(glb.join_mesh_nodes(0, 1, None, false, false, &CANCEL, |_, _| Ok(())).is_err());
}

#[test]
fn authored_scene_separate_and_join_keep_identity_components_and_unrelated_recipes() {
    let placements = ["a", "b", "c"].map(|id| json!({
        "id":id, "asset_target":{"kind":"cuboid","size_mm":[1000,1000,1000],
            "color_srgb":[128,128,128],"roughness_milli":500,"collision":true},
        "translation":[0,0,0],"yaw_degrees":0,"scale":[1,1,1],
        "editor":{"components":{"example.chest":{"label":id}}}
    }));
    let scene: ScenePlacementsAsset = serde_json::from_value(json!({
        "schema_version":SCENE_SCHEMA_VERSION, "scene_id":"SCENE-parts", "placements":placements
    })).unwrap();
    let path = "scene.glb";
    let bytes = write_scene_placements_glb(&scene, path, None).unwrap();
    let doc = AnimationDocument::from_glb_bytes(Path::new(path), bytes.clone()).unwrap();
    let split = doc.separate_mesh_faces(1, &[(0, 0), (0, 1)], &CANCEL).unwrap();
    assert_eq!(split.disk_bytes().as_ref(), bytes);
    let records = read_scene_placements(&split.encode().unwrap(), path).unwrap().placements;
    assert_eq!(records.len(), 4);
    assert_eq!(records[0].editor, scene.placements[0].editor);
    assert_eq!(records[1..3], scene.placements[1..]);
    assert_ne!(records[3].id, records[0].id);
    assert_eq!(json!(records[3].editor), json!({"name":"a 分离"}));
    let joined = split.join_mesh_nodes(1, 4, None, false, false, &CANCEL, |_, _| Ok(())).unwrap();
    let merged = joined.join_mesh_nodes(1, 2, Some(Mat4::from_translation(Vec3::X)), false,
        true, &CANCEL, |_, _| Ok(())).unwrap();
    let output = merged.encode().unwrap();
    let mut result = read_scene_placements(&output, path).unwrap();
    assert_eq!(result.placements.len(), 3);
    assert!(matches!(&result.placements[0].asset_target, ScenePlacementAssetTarget::Mesh {
        materials, collision: true, .. } if materials.as_slice().len() == 3));
    assert_eq!(result.placements[0].editor, scene.placements[0].editor);
    assert_eq!(result.placements[1..], scene.placements[1..]);
    let before = GlbStructure::from_bytes(&output).unwrap();
    let source = before.primitive_geometry(2, 0).unwrap();
    let moved = before.primitive_geometry(1, 2).unwrap();
    assert_eq!(source.0[0] + Vec3::X, moved.0[0]);
    result.placements[0].translation[1] = 1.;
    let saved = replace_scene_author_placements(&output, path, &result).unwrap().unwrap();
    assert_eq!(read_scene_placements(&saved, path).unwrap().placements, result.placements);
    assert_eq!(GlbStructure::from_bytes(&saved).unwrap().primitive_geometry(1, 2).unwrap(), moved);
}
