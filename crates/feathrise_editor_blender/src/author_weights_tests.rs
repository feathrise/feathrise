//! 通过共享 GLB 夹具核对普通和分片蒙皮，覆盖改权、拓扑迁移、改骨以及失败时的原件保护。
use super::*;
use super::super::author_surface;
use feathrise_editor_animation_model::data::{JointEdit, tests::{glb, skin_partition_fixture as fixture}};
use serde_json::json;

fn partitioned() -> GlbStructure {
    GlbStructure::from_bytes(&fixture::partitioned().unwrap()).unwrap()
}

fn table(doc: &GlbStructure, split: bool) -> Rows {
    let cancel = AtomicBool::new(false);
    if split {
        let verified = doc.author_skin_parts(&cancel).unwrap();
        Rows::copied(&verified.nodes[&0].weights[&0])
    } else {
        let (sets, bytes) = doc.skin_weight_rows(0, 0, &cancel).unwrap();
        Rows { sets, bytes }
    }
}

fn extended(count: usize) -> GlbStructure {
    let bytes = fixture::original();
    let mut json = GlbStructure::from_bytes(&bytes).unwrap().json().clone();
    let nodes = json["nodes"].as_array_mut().unwrap();
    let mut joint_nodes = vec![1, 2];
    while joint_nodes.len() < count {
        joint_nodes.push(nodes.len());
        nodes.push(json!({}));
    }
    json["nodes"][3]["children"] = json!(joint_nodes);
    json["skins"][0] = json!({"joints":joint_nodes, "skeleton":3});
    let length = json["buffers"][0]["byteLength"].as_u64().unwrap() as usize;
    GlbStructure::from_bytes(&glb(&json, &bytes[bytes.len()-length..])).unwrap()
}

#[test]
fn preserves_unedited_rows_and_owner_after_painting_a_shared_vertex() {
    let cancel = AtomicBool::new(false);
    for split in [false, true] {
        let mut doc = if split { partitioned() } else { GlbStructure::from_bytes(&fixture::original()).unwrap() };
        let bytes = doc.encode().unwrap();
        let length = doc.json()["buffers"][0]["byteLength"].as_u64().unwrap() as usize;
        let hash = GlbStructure::scene_geometry_hash(doc.json(), &bytes[bytes.len()-length..]);
        doc.set_node_extra(4, "feathrise_geometry_hash", Some(json!(hash))).unwrap();
        assert!(doc.trusted_geometry(4).unwrap());
        let before = table(&doc, split);
        apply(&mut doc, 0, &[(0, 0, vec![(1, 0.25), (2, 0.75)])], &cancel).unwrap();
        let reopened = GlbStructure::from_bytes(&doc.encode().unwrap()).unwrap();
        assert!(reopened.trusted_geometry(4).unwrap());
        let read = table(&reopened, split);
        assert_eq!(read.influence(0, 0), Some((0, 0.25)));
        assert_eq!(read.influence(0, 1), Some((1, 0.75)));
        assert_eq!(&before.bytes[32..], &read.bytes[32..]);
        if split {
            assert_eq!(reopened.author_skin_parts(&cancel).unwrap().nodes[&0].parts.len(), 2);
        }
    }
}

#[test]
fn adding_one_effective_joint_beyond_a_full_palette_repartitions_the_triangles() {
    // 原绘制片恰好用完 65,536 个槽，最后一个顶点改用第 65,537 个关节，原分片边界不能再用。
    let cancel = AtomicBool::new(false);
    const N: usize = 16386;
    let mut doc = extended(65537);
    let mut json = doc.json().clone();
    let mut bin = Vec::new();
    for i in 0..N {
        for v in [(i / 3 * 2 + usize::from(i % 3 == 1)) as f32, u8::from(i % 3 == 2) as f32, 0.] {
            bin.extend(v.to_le_bytes());
        }
    }
    for i in 0..N*4 { bin.extend(((i % 65536) as u16).to_le_bytes()); }
    for _ in 0..N*4 { bin.extend(0.25f32.to_le_bytes()); }
    json["buffers"][0]["byteLength"] = json!(bin.len());
    json["meshes"][0]["primitives"] = json!([{"attributes":{"POSITION":0,"JOINTS_0":1,"WEIGHTS_0":2}}]);
    json["bufferViews"] = json!([
        {"buffer":0,"byteOffset":0,"byteLength":N*12},
        {"buffer":0,"byteOffset":N*12,"byteLength":N*8},
        {"buffer":0,"byteOffset":N*20,"byteLength":N*16}
    ]);
    json["accessors"] = json!([
        {"bufferView":0,"componentType":5126,"count":N,"type":"VEC3","min":[0,0,0],"max":[10923,1,0]},
        {"bufferView":1,"componentType":5123,"count":N,"type":"VEC4"},
        {"bufferView":2,"componentType":5126,"count":N,"type":"VEC4"}
    ]);
    doc = GlbStructure::from_bytes(&glb(&json, &bin)).unwrap();
    let (sets, bytes) = doc.skin_weight_rows(0, 0, &cancel).unwrap();
    write(&mut doc, 0, vec![Rows { sets, bytes }], BTreeMap::new(), &cancel).unwrap();
    assert_eq!(doc.author_skin_parts(&cancel).unwrap().nodes[&0].parts.len(), 1);
    let high = joints(&doc, 0).unwrap()[65536];
    apply(&mut doc, 0, &[(0, N-1, vec![(high, 1.)])], &cancel).unwrap();
    let saved = GlbStructure::from_bytes(&doc.encode().unwrap()).unwrap();
    let verified = saved.author_skin_parts(&cancel).unwrap();
    let group = &verified.nodes[&0];
    assert_eq!(group.parts.len(), 2);
    assert_eq!(group.parts.iter().map(|p| p.elements.len()/4).sum::<usize>(), N/3);
    let read = Rows::copied(&group.weights[&0]);
    assert_eq!(read.influence(16383, 3), Some((65535, 0.25)));
    assert_eq!(read.influence(N-1, 0), Some((65536, 1.)));
}

#[test]
fn rejects_invalid_rows_without_overwriting_the_last_result() {
    let cancel = AtomicBool::new(false);
    let mut doc = partitioned();
    let initial = doc.encode().unwrap();
    for edits in [
        vec![(0, 0, vec![(1, 0.25)])],
        vec![(0, 0, vec![(99, 1.)])],
        vec![(0, 0, vec![(1, 0.25), (1, 0.75)])],
        vec![(0, 0, vec![(1, 1.)]), (0, 0, vec![(2, 1.)])],
        vec![(0, 4, vec![(1, 1.)])],
    ] {
        assert!(apply(&mut doc, 0, &edits, &cancel).is_err());
        assert_eq!(doc.encode().unwrap(), initial);
    }
    assert!(apply(&mut doc, 0, &[(0, 0, vec![(2, 1.)])], &AtomicBool::new(true)).is_err());
    assert_eq!(doc.encode().unwrap(), initial);
}

#[test]
fn adds_a_fifth_influence_without_discarding_earlier_sets() {
    let cancel = AtomicBool::new(false);
    let mut doc = extended(5);
    apply(&mut doc, 0, &[(0, 0, vec![(1, 0.5), (2, 0.125), (5, 0.125), (6, 0.125), (7, 0.125)])], &cancel).unwrap();
    apply(&mut doc, 0, &[(0, 3, vec![(1, 0.25), (2, 0.75)])], &cancel).unwrap();
    let saved = GlbStructure::from_bytes(&doc.encode().unwrap()).unwrap();
    let rows = table(&saved, false);
    assert_eq!(rows.sets, 2);
    assert_eq!(rows.influence(0, 4), Some((4, 0.125)));
    assert_eq!(rows.influence(1, 0), Some((0, 1.)));
    assert_eq!(rows.influence(3, 1), Some((1, 0.75)));
}

#[test]
fn an_effective_high_joint_promotes_the_mesh_and_keeps_all_influence_sets() {
    let cancel = AtomicBool::new(false);
    let mut doc = extended(65537);
    let high = joints(&doc, 0).unwrap()[65536];
    apply(&mut doc, 0, &[(0, 0, vec![(high, 1.)])], &cancel).unwrap();
    apply(&mut doc, 0, &[(0, 3, vec![(1, 0.5), (2, 0.125), (5, 0.125), (6, 0.125), (high, 0.125)])], &cancel).unwrap();
    let saved = GlbStructure::from_bytes(&doc.encode().unwrap()).unwrap();
    let read = table(&saved, true);
    assert_eq!(read.sets, 2);
    assert_eq!(read.influence(0, 0), Some((65536, 1.)));
    assert_eq!(read.influence(3, 4), Some((65536, 0.125)));
}

#[test]
fn painted_rows_survive_topology_change_and_skeleton_rebuild() {
    let cancel = AtomicBool::new(false);
    let mut doc = partitioned();
    apply(&mut doc, 0, &[(0, 1, vec![(2, 1.)])], &cancel).unwrap();
    let surface: Surface = serde_json::from_value(json!({"parts":[{
        "primitive":0,"positions":[[0,0,0],[1,0,0],[1,1,0],[0,1,0],[0.5,0,0]],
        "sources":[[[0,1]],[[1,1]],[[2,1]],[[3,1]],[[0,0.5],[1,0.5]]],
        "indices":[0,4,2,4,1,2,0,2,3],"uv":[[[0,0],[1,0],[1,1],[0,1],[0.5,0]]],
        "faces":[],"seams":[0]
    }]})).unwrap();
    with_surface(&mut doc, 0, &surface, &cancel, |draft| {
        *draft = draft.edit_surface_transaction(0, |draft| {
            author_surface::apply(draft, 0, &surface, &cancel)?;
            Ok(true)
        })?.unwrap();
        Ok(())
    }).unwrap();
    let interpolated = table(&doc, true);
    assert_eq!(interpolated.influence(4, 0), Some((0, 0.5)));
    assert_eq!(interpolated.influence(4, 1), Some((1, 0.5)));
    apply(&mut doc, 0, &[(0, 4, vec![(1, 0.875), (2, 0.125)])], &cancel).unwrap();
    let before = table(&doc, true);
    assert_eq!(before.influence(4, 0), Some((0, 0.875)));
    assert_eq!(before.influence(4, 1), Some((1, 0.125)));
    with_skeleton(&mut doc, &cancel, |draft| {
        draft.edit_joint(JointEdit::Add { parent: Some(1), offset: bevy::math::Vec3::Y })?;
        Ok(())
    }).unwrap();
    let saved = GlbStructure::from_bytes(&doc.encode().unwrap()).unwrap();
    assert_eq!(table(&saved, true).bytes, before.bytes);
    assert_eq!(joints(&saved, 0).unwrap().len(), 3);
    let initial = doc.encode().unwrap();
    let error = with_skeleton(&mut doc, &cancel, |draft| {
        draft.edit_joint(JointEdit::Delete { node: 2 })?;
        Ok(())
    }).unwrap_err();
    assert!(error.contains("权重"), "{error}");
    assert_eq!(doc.encode().unwrap(), initial);
}
