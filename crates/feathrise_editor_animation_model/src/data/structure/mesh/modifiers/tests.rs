//! 按真实 GLB 编解码核对基网格和求值结果，不依赖会话内临时副本。

use super::{GlbStructure, KEY, MeshModifierEdit::*, MeshModifiers};
use super::super::{PrimitiveTopologyEdit, VertexSource, position::tests::fixture};
use crate::data::{EditFace, GlbParent, MeshSurfaceEdit};
use bevy::prelude::Vec2;
use serde_json::json;
use std::sync::{Arc, atomic::AtomicBool};

const ON: MeshModifiers = MeshModifiers { subdivisions: 1, ..MeshModifiers::PLAIN };
const BASE: MeshModifiers = MeshModifiers { show_base: true, ..ON };

fn reopen(doc: &GlbStructure) -> GlbStructure {
    GlbStructure::from_bytes(&doc.encode().unwrap()).unwrap()
}

// 求值闭包故意只拆一条边。每次都应收到原始单三角，不能把上一版结果再次细分。
fn split(doc: &mut GlbStructure, mesh: usize, options: MeshModifiers) -> Result<(), String> {
    assert!(!options.show_base);
    let (old, indices) = doc.primitive_geometry(0, 0)?;
    assert_eq!(indices, [0, 1, 2]);
    let mut positions = old.clone();
    let mut vertices = (0..old.len()).map(VertexSource::Original).collect::<Vec<_>>();
    let midpoint = positions.len() as u32;
    positions.push((old[0] + old[1]) * 0.5);
    vertices.push(VertexSource::Interpolated(vec![(0, 0.5), (1, 0.5)]));
    let faces = doc.checked_faces(mesh)?;
    doc.replace_editable_topology(0, mesh, &[PrimitiveTopologyEdit {
        primitive: 0, expected_positions: &old, expected_indices: &indices,
        positions: &positions, vertices: &vertices, indices: &[0, midpoint, 2, midpoint, 1, 2],
    }], faces.iter())?;
    Ok(())
}

fn unexpected(_: &mut GlbStructure, _: usize, _: MeshModifiers) -> Result<(), String> {
    panic!("当前操作不应重新求值")
}

#[test]
fn mesh_modifiers_read_old_recipes_and_invalidate_cached_extended_results() {
    let mut doc = fixture();
    doc.edit_mesh_modifiers(0, 0, Set(ON), split).unwrap();
    assert_eq!(doc.json["meshes"][1]["extras"][KEY]["version"], 1);
    let options = MeshModifiers { solidify_mm: 4, bevel_mm: 1, bevel_segments: 2,
        array_count: 3, array_axis: 1, spacing_mm: -400, ..ON };
    doc.edit_mesh_modifiers(0, 1, Set(options), split).unwrap();
    let mut doc = reopen(&doc);
    assert_eq!(doc.json["meshes"][1]["extras"][KEY]["version"], 2);
    assert_eq!(doc.mesh_modifiers(0).unwrap(), Some(options));
    let unchanged = doc.encode().unwrap();
    for bad in [MeshModifiers { bevel_segments: 0, ..options }, MeshModifiers { spacing_mm: 0, ..options },
        MeshModifiers { array_count: 0, ..options }, MeshModifiers { array_axis: 3, ..options }] {
        assert!(doc.edit_mesh_modifiers(0, 1, Set(bad), unexpected).is_err());
        assert_eq!(doc.encode().unwrap(), unchanged);
    }
    doc.edit_mesh_modifiers(0, 1, Set(MeshModifiers { show_base: true, ..options }), unexpected).unwrap();
    let mut base = reopen(&doc);
    for changed in [MeshModifiers { solidify_mm: 8, ..options }, MeshModifiers { bevel_mm: 2, ..options },
        MeshModifiers { bevel_segments: 4, ..options }, MeshModifiers { spacing_mm: 400, ..options },
        MeshModifiers { array_count: 4, ..options }, MeshModifiers { array_axis: 2, ..options }] {
        let mut next = base.clone();
        next.edit_mesh_modifiers(0, 1, Set(changed), split).unwrap();
        assert!(next.binary.len() > base.binary.len());
    }
    base.edit_mesh_modifiers(0, 1, Set(options), unexpected).unwrap();
    assert_eq!(base.encode().unwrap(), unchanged);
}

#[test]
fn mesh_modifiers_isolate_shared_mesh_and_publish_only_complete_evaluations() {
    let mut doc = fixture();
    let before = doc.encode().unwrap();
    assert!(!doc.edit_mesh_modifiers(0, 0, Set(MeshModifiers::default()), unexpected).unwrap());
    assert!(doc.edit_mesh_modifiers(0, 1, Set(ON), unexpected).is_err());
    assert!(doc.edit_mesh_modifiers(0, 0, Set(ON), |d, m, cfg| {
        split(d, m, cfg)?;
        Err("第二级已取消".into())
    }).is_err());
    let cancel = AtomicBool::new(false);
    assert!(doc.edit_mesh_modifiers_cancellable(0, 0, Set(ON), &cancel, |d, m, cfg| {
        split(d, m, cfg)?;
        cancel.store(true, std::sync::atomic::Ordering::Release);
        Ok(())
    }).is_err());
    assert_eq!(doc.encode().unwrap(), before);
    assert!(doc.edit_mesh_modifiers(0, 0, Set(ON), split).unwrap());
    let mut doc = reopen(&doc);
    let shown = doc.encode().unwrap();
    GlbStructure::verify_mesh_geometry_transition(&before, &shown, 0).unwrap();
    assert_eq!(doc.node(0).unwrap().mesh, Some(1));
    assert_eq!(doc.mesh_modifiers(0).unwrap(), Some(ON));
    assert_eq!(doc.mesh_modifiers(1).unwrap(), None);
    assert_eq!(doc.primitive_geometry(1, 0).unwrap().1.len(), 3);
    assert_eq!(doc.primitive_geometry(0, 0).unwrap().1.len(), 6);
    let saved = &doc.json["meshes"][1]["extras"][KEY]["base"];
    assert_eq!(saved["primitives"][0]["attributes"], doc.json["meshes"][0]["primitives"][0]["attributes"]);
    assert!(saved.get("buffers").is_none() && saved["primitives"][0].get("material").is_none());
    assert!(!doc.edit_mesh_modifiers(0, 1, Set(ON), unexpected).unwrap());
    assert!(doc.set_uv_seams(0, &[(0, 1)], true).is_err());
    assert!(doc.append_position_morph(0, 0, &[0], bevy::prelude::Vec3::Y).unwrap_err().contains("修改器"));
    assert!(doc.edit_mesh_surface(0, 1, &[(0, 0)], MeshSurfaceEdit::Assign(1)).is_err());
    assert_eq!(doc.encode().unwrap(), shown);
    let next = MeshModifiers { mirror_x: true, ..ON };
    assert!(doc.edit_mesh_modifiers(0, 1, Set(next), split).unwrap());
    assert_eq!(doc.mesh_modifiers(0).unwrap(), Some(next));
    assert!(doc.edit_mesh_modifiers(0, 1, Apply, unexpected).unwrap());
    assert_eq!(doc.mesh_modifiers(0).unwrap(), None);
    assert_eq!(doc.primitive_geometry(0, 0).unwrap().1.len(), 6);
}

#[test]
fn unchanged_base_switches_do_not_append_and_invalid_results_are_discarded() {
    let mut doc = fixture();
    doc.edit_mesh_modifiers(0, 0, Set(ON), split).unwrap();
    let mut doc = reopen(&doc);
    let shown = doc.encode().unwrap();
    for _ in 0..3 {
        doc.edit_mesh_modifiers(0, 1, Set(BASE), unexpected).unwrap();
        doc = reopen(&doc);
        let base = doc.encode().unwrap();
        doc.edit_mesh_modifiers(0, 1, Set(ON), unexpected).unwrap();
        assert_eq!(doc.encode().unwrap(), shown);
        GlbStructure::verify_mesh_geometry_transition(&base, &shown, 0).unwrap();
    }
    doc.edit_mesh_modifiers(0, 1, Set(BASE), unexpected).unwrap();
    let mut broken = doc.clone();
    broken.json["meshes"][1]["extras"][KEY]["result"]["primitives"][0]["indices"] = json!(99_999);
    broken.edit_mesh_modifiers(0, 1, Set(ON), split).unwrap();
    assert!(broken.binary.len() > doc.binary.len());
    let mut posed = doc.clone();
    posed.json["nodes"][0]["weights"] = json!([0.4]);
    posed.edit_mesh_modifiers(0, 1, Set(ON), split).unwrap();
    assert!(posed.binary.len() > doc.binary.len());
    let base = doc.encode().unwrap();
    doc.edit_mesh_modifiers(0, 1, Apply, unexpected).unwrap();
    GlbStructure::verify_mesh_geometry_transition(&base, &doc.encode().unwrap(), 0).unwrap();
    assert_eq!(doc.mesh_modifiers(0).unwrap(), None);
}

#[test]
fn mesh_modifiers_edit_base_preserves_polygons_seams_and_latest_surface() {
    let mut doc = fixture();
    doc.json["bufferViews"][9] = json!({"buffer":0,"byteOffset":352,"byteLength":12});
    doc.json["accessors"][9]["count"] = json!(6);
    let face = EditFace { primitive: 1, triangles: vec![0, 1], boundary: vec![0, 1, 2, 5] };
    doc.set_edit_faces(0, std::slice::from_ref(&face)).unwrap();
    doc.set_uv_seams(0, &[(0, 0)], true).unwrap();
    let original = doc.json["meshes"][1].clone();
    doc.edit_mesh_modifiers(0, 1, Set(ON), split).unwrap();
    let mut doc = reopen(&doc);
    assert_eq!(doc.uv_seams(0).unwrap(), [(0, 0), (0, 3)]);
    assert_eq!(doc.checked_faces(1).unwrap(), [face.clone()]);
    let before = doc.encode().unwrap();
    doc.edit_mesh_modifiers(0, 1, Set(BASE), unexpected).unwrap();
    GlbStructure::verify_mesh_geometry_transition(&before, &doc.encode().unwrap(), 0).unwrap();
    assert_eq!(doc.json["meshes"][1]["primitives"], original["primitives"]);
    assert!(doc.json["meshes"][1]["extras"][KEY].get("base").is_none());
    assert_eq!(doc.uv_seams(0).unwrap(), [(0, 0)]);
    doc.edit_mesh_surface(0, 1, &[(0, 0)], MeshSurfaceEdit::Transform {
        offset: Vec2::new(0.1, 0.2), angle: 0., scale: 1.,
    }).unwrap();
    doc.set_uv_seams(0, &[(1, 5)], true).unwrap();
    let mut doc = reopen(&doc);
    assert_eq!(doc.mesh_modifiers(0).unwrap(), Some(BASE));
    let edited = doc.json["meshes"][1]["primitives"].clone();
    assert_ne!(edited, original["primitives"]);
    let mut applied = doc.clone();
    applied.edit_mesh_modifiers(0, 1, Apply, split).unwrap();
    assert_eq!(applied.mesh_modifiers(0).unwrap(), None);
    assert_eq!(applied.primitive_geometry(0, 0).unwrap().1.len(), 6);
    doc.edit_mesh_modifiers(0, 1, Set(ON), split).unwrap();
    // 普通材质槽操作不改变几何，恢复时必须保留当前材质。
    doc.json["meshes"][1]["primitives"][0]["material"] = json!(1);
    let mut doc = reopen(&doc);
    let before = doc.encode().unwrap();
    doc.edit_mesh_modifiers(0, 1, Remove, unexpected).unwrap();
    GlbStructure::verify_mesh_geometry_transition(&before, &doc.encode().unwrap(), 0).unwrap();
    assert_eq!(doc.json["meshes"][1]["primitives"][0]["material"], 1);
    assert_eq!(doc.json["meshes"][1]["primitives"][0]["attributes"], edited[0]["attributes"]);
    assert_eq!(doc.checked_faces(1).unwrap(), [face]);
    assert_eq!(doc.uv_seams(0).unwrap(), [(0, 0), (1, 5)]);
}

#[test]
fn mesh_modifiers_stale_bases_and_visible_weights_never_overwrite_current_geometry() {
    let mut doc = fixture();
    doc.edit_mesh_modifiers(0, 0, Set(ON), split).unwrap();
    let visible = &doc.json["meshes"][1]["primitives"];
    let weights = visible[0]["attributes"]["WEIGHTS_0"].as_u64().unwrap() as usize;
    let view = doc.json["accessors"][weights]["bufferView"].as_u64().unwrap() as usize;
    let offset = doc.json["bufferViews"][view]["byteOffset"].as_u64().unwrap() as usize;
    // 160 是夹具基础图元的 UV 访问器。改动不涉及位置或索引，单靠拓扑摘要无法识别。
    for byte in [160, offset] {
        let mut stale = doc.clone();
        Arc::make_mut(&mut stale.binary)[byte] ^= 1;
        let mut stale = reopen(&stale);
        let bytes = stale.encode().unwrap();
        assert!(stale.mesh_modifiers(0).is_err());
        let data = stale.mesh_editing_data(1, &stale.polygon_parts(1).unwrap(), &AtomicBool::new(false)).unwrap();
        assert!(data.modifiers_stale && data.modifiers.is_none() && !data.stale);
        assert!(stale.edit_mesh_modifiers(0, 1, Remove, unexpected).is_err());
        assert!(stale.edit_mesh_modifiers(0, 1, Set(BASE), unexpected).is_err());
        assert_eq!(stale.encode().unwrap(), bytes);
        stale.edit_mesh_modifiers(0, 1, Apply, unexpected).unwrap();
        assert_eq!(stale.mesh_modifiers(0).unwrap(), None);
        assert_eq!(&stale.json["meshes"][1]["primitives"], visible);
        GlbStructure::verify_mesh_geometry_transition(&bytes, &stale.encode().unwrap(), 0).unwrap();
    }
}

#[test]
fn mesh_modifiers_transfer_rebinds_hidden_accessors_without_moving_materials_back() {
    let mut source = fixture();
    source.json["nodes"][0].as_object_mut().unwrap().remove("skin");
    let original = source.primitive_geometry(0, 0).unwrap();
    source.edit_mesh_modifiers(0, 0, Set(ON), split).unwrap();
    let mut destination = fixture();
    let node = source.transfer_node_to(0, &mut destination, GlbParent::Scene(0)).unwrap();
    let mut destination = reopen(&destination);
    let index = destination.node(node).unwrap().mesh.unwrap();
    let mesh = &destination.json["meshes"][index];
    assert_ne!(mesh["extras"][KEY]["base"]["primitives"][0]["attributes"]["POSITION"], 0);
    assert_eq!(destination.mesh_modifiers(node).unwrap(), Some(ON));
    destination.edit_mesh_modifiers(node, index, Remove, unexpected).unwrap();
    assert_eq!(destination.primitive_geometry(node, 0).unwrap(), original);
    assert_eq!(destination.json["meshes"][index]["primitives"][0]["material"], 2);
}
