//! 真实分片作者网格的共同读取、点位和拓扑事务：拒绝时不写入，接受时必须保留整组。

use super::*;
use crate::authoring::source_glbs::{NativeChange, SourceGlbOperation, SourceNodeAddress};
use crate::authoring::mesh_edit::{topology_ops::{SubdivisionOptions, subdivide_native}, types::MeshElementKind};
use bevy::gltf::gltf;
use feathrise_editor_animation_model::data::{GlbSkinPart, GlbSkinPartition, GlbSkinRemap, GlbWeightUpdate, GlbWideWeights,
    tests::skin_partition_fixture};
use std::{collections::BTreeSet, io::Write, path::{Path, PathBuf}, sync::atomic::AtomicBool};

/// 在现有作者网格上先加入共享节点和真实骨骼动画，再通过正式编码器生成两片。
fn animated_shared_partition() -> Vec<u8> {
    let original = skin_partition_fixture::original();
    let parsed = gltf::binary::Glb::from_slice(&original).unwrap();
    let mut json: serde_json::Value = serde_json::from_slice(&parsed.json).unwrap();
    let mut binary = parsed.bin.as_deref().unwrap().to_vec();
    let inverse_bindposes = [Mat4::IDENTITY, Mat4::from_translation(Vec3::new(0.125, 0.0, 0.0))];
    for (joint, matrix) in inverse_bindposes.iter().enumerate() {
        for (component, value) in matrix.to_cols_array().into_iter().enumerate() {
            let offset = 156 + joint * 64 + component * 4;
            binary[offset..offset + 4].copy_from_slice(&value.to_le_bytes());
        }
    }
    let time_offset = binary.len();
    for value in [0.0_f32, 1.0] { binary.extend(value.to_le_bytes()); }
    let motion_offset = binary.len();
    for value in [0.0_f32, 0.0, 0.0, 0.25, 0.0, 0.0] { binary.extend(value.to_le_bytes()); }
    let views = json["bufferViews"].as_array_mut().unwrap();
    let time_view = views.len();
    views.push(serde_json::json!({"buffer":0,"byteOffset":time_offset,"byteLength":8}));
    let motion_view = views.len();
    views.push(serde_json::json!({"buffer":0,"byteOffset":motion_offset,"byteLength":24}));
    let accessors = json["accessors"].as_array_mut().unwrap();
    let time_accessor = accessors.len();
    accessors.push(serde_json::json!({"bufferView":time_view,"componentType":5126,"count":2,
        "type":"SCALAR","min":[0.0],"max":[1.0]}));
    let motion_accessor = accessors.len();
    accessors.push(serde_json::json!({"bufferView":motion_view,"componentType":5126,"count":2,"type":"VEC3"}));
    let shared = json["nodes"].as_array().unwrap().len();
    assert_eq!(shared, 5);
    json["nodes"].as_array_mut().unwrap().push(serde_json::json!({"name":"共享实例","mesh":0,"skin":0}));
    json["scenes"][0]["nodes"].as_array_mut().unwrap().push(serde_json::json!(shared));
    json["animations"] = serde_json::json!([{"name":"骨骼动作","samplers":[{
        "input":time_accessor,"output":motion_accessor,"interpolation":"LINEAR"}],
        "channels":[{"sampler":0,"target":{"node":1,"path":"translation"}}]}]);
    json["buffers"][0]["byteLength"] = serde_json::json!(binary.len());
    let mut json = serde_json::to_vec(&json).unwrap();
    json.resize(json.len().next_multiple_of(4), b' ');
    let mut bytes = b"glTF".to_vec();
    bytes.extend(2_u32.to_le_bytes());
    bytes.extend(((28 + json.len() + binary.len()) as u32).to_le_bytes());
    bytes.extend((json.len() as u32).to_le_bytes());
    bytes.extend(b"JSON");
    bytes.extend(json);
    bytes.extend((binary.len() as u32).to_le_bytes());
    bytes.extend(b"BIN\0");
    bytes.extend(binary);

    let mut document = GlbStructure::from_bytes(&bytes).unwrap();
    let mut rows = Vec::new();
    for _ in 0..4 {
        for joint in [0_u32; 4] { rows.extend(joint.to_le_bytes()); }
        for weight in [1.0_f32, 0.0, 0.0, 0.0] { rows.extend(weight.to_le_bytes()); }
    }
    let weights = [GlbWideWeights { primitive: 0, count: 4, influence_sets: 1, bytes: &rows }];
    let local_joints = [0_u16; 12];
    let parts = [
        GlbSkinPart { primitive: 0, mode: 4, vertices: &[0,1,2], indices: &[0,1,2],
            elements: &[0], joints: &[0,1], local_joints: &local_joints },
        GlbSkinPart { primitive: 0, mode: 4, vertices: &[0,2,3], indices: &[0,1,2],
            elements: &[1], joints: &[0,1], local_joints: &local_joints },
    ];
    let partition = GlbSkinPartition { node: 0, mesh: 0, skin: 0,
        inverse_bindposes: &inverse_bindposes, weights: &weights, parts: &parts };
    document.replace_partitioned_skin_weights(&[partition], &AtomicBool::new(false)).unwrap();
    document.encode().unwrap()
}

/// 只删除本回归通过 create_new 创建的自有临时文件。
struct OwnedFile(PathBuf);
impl OwnedFile {
    fn create(bytes: &[u8]) -> Self {
        let nonce = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos();
        let path = std::env::temp_dir().join(format!("feathrise-partition-modeling-{}-{nonce}.glb", std::process::id()));
        let mut file = std::fs::OpenOptions::new().write(true).create_new(true).open(&path).unwrap();
        file.write_all(bytes).unwrap();
        Self(path)
    }
    fn reopen(&self) -> Vec<u8> { std::fs::read(&self.0).unwrap() }
}
impl Drop for OwnedFile { fn drop(&mut self) { let _ = std::fs::remove_file(&self.0); } }

#[derive(Debug, PartialEq)]
struct Evidence {
    positions: Vec<Vec3>,
    indices: Vec<u32>,
    weights: Vec<u8>,
    shared: (Vec<Vec3>, Vec<u32>),
    shared_skin: (Vec<usize>, Vec<[[f32; 4]; 4]>),
    animation: (usize, Vec<f32>, Vec<[f32; 3]>),
}

/// 每个物理片的每个顶点、基本元与局部关节均回查同一作者身份。
fn evidence(bytes: &[u8]) -> Evidence {
    let document = GlbStructure::from_bytes(bytes).unwrap();
    let cancel = AtomicBool::new(false);
    let view = document.authoring_view(&cancel).unwrap();
    assert!(view.parts().fallback_reason.is_none(), "已确认作者关联不能在保存后变成标准回退");
    let author = view.node(0).unwrap().unwrap();
    assert!(author.partitioned && author.skin == Some(0), "保存后仍须认领完整作者对象及原蒙皮");
    let shared_node = view.node(5).unwrap().unwrap();
    assert!(!shared_node.partitioned && shared_node.mesh.is_some() && shared_node.skin.is_some());
    let (positions, indices) = view.primitive_geometry(0, 0).unwrap();
    let group = view.parts().nodes.get(&0).expect("作者节点必须拥有完整分片");
    let weights = group.weights[&0].bytes.to_vec();
    let parsed = gltf::Gltf::from_slice(bytes).unwrap();
    let animation = parsed.animations().next().expect("夹具必须保留真实动画");
    let channel = animation.channels().next().unwrap();
    let target = channel.target().node().index();
    let animation_reader = channel.reader(|_| parsed.blob.as_deref());
    let times = animation_reader.read_inputs().unwrap().collect::<Vec<_>>();
    let gltf::animation::util::ReadOutputs::Translations(translations) = animation_reader.read_outputs().unwrap()
        else { panic!("夹具动作必须仍为骨骼平移"); };
    let animation = (target, times, translations.collect::<Vec<_>>());
    let skin = parsed.nodes().nth(5).unwrap().skin().expect("共享实例必须保留蒙皮");
    let shared_joints = skin.joints().map(|joint| joint.index()).collect();
    let inverse = skin.reader(|_| parsed.blob.as_deref()).read_inverse_bind_matrices().unwrap().collect();
    let shared_skin = (shared_joints, inverse);
    let mut elements = BTreeSet::new();
    assert!(!group.parts.is_empty());
    for part in &group.parts {
        let (physical_positions, physical_indices) = document.primitive_geometry(part.node, 0).unwrap();
        let node = parsed.nodes().nth(part.node).unwrap();
        let joints = node.skin().unwrap().joints().map(|joint| joint.index()).collect::<Vec<_>>();
        let mesh = node.mesh().unwrap();
        let primitive = mesh.primitives().next().unwrap();
        let reader = primitive.reader(|_| parsed.blob.as_deref());
        let ids = reader.read_joints(0).unwrap().into_u16().collect::<Vec<_>>();
        let values = reader.read_weights(0).unwrap().into_f32().collect::<Vec<_>>();
        assert_eq!((ids.len(), values.len()), (physical_positions.len(), physical_positions.len()));
        for (local, point) in physical_positions.iter().enumerate() {
            let author = part.author_vertex(local).expect("每个实际顶点必须映射到作者顶点") as usize;
            assert_eq!(*point, positions[author], "任一片不能保留过期位置");
            let mut total = 0.0_f32;
            for (&id, weight) in ids[local].iter().zip(values[local]) {
                if weight > 0.0 { assert_eq!(joints[id as usize], 1, "源作者唯一影响骨骼不可改变"); }
                total += weight;
            }
            assert!((total - 1.0).abs() < 1e-5);
        }
        for (local, triangle) in physical_indices.chunks_exact(3).enumerate() {
            let author = part.author_element(local).expect("每个实际三角必须映射到作者面") as usize;
            assert!(elements.insert(author), "同一作者面不能被重复绘制");
            let mapped = triangle.iter().map(|&index| part.author_vertex(index as usize).unwrap())
                .collect::<Vec<_>>();
            assert_eq!(mapped, indices[author * 3..author * 3 + 3], "物理片拓扑必须与作者面同版");
        }
    }
    assert_eq!(elements.len(), indices.len() / 3, "所有作者面都必须被实际绘制片覆盖");
    let shared = document.primitive_geometry(5, 0).unwrap();
    Evidence { positions, indices, weights, shared, shared_skin, animation }
}

fn explicit_rejection(error: &str) {
    assert!(error.contains("分片") || error.contains("作者") || error.contains("蒙皮"),
        "仅可把实际分片门禁当作安全拒绝，不能把其他失败当成功：{error}");
}

fn point_candidate(primitives: &[Primitive]) -> (Vec<Vec<Vec3>>, Vec<NativePositionTransform>) {
    let mesh = native_world_mesh_morphed(primitives, None, Mat4::IDENTITY).unwrap();
    let vertex = mesh.source_vertices()[0];
    native_positions(primitives, &mesh, &MeshSelection::single(vertex), Mat4::IDENTITY,
        ElementTransform::Move(Vec3::Z * 0.25), &[]).unwrap()
}

fn scene_target(file: &OwnedFile, document: &GlbStructure, node: usize) -> (PathBuf, String, SourceGlbTarget) {
    let root = file.0.parent().unwrap().canonicalize().unwrap();
    let relative = file.0.file_name().unwrap().to_string_lossy().into_owned();
    let target = SourceGlbTarget { path: relative.clone(), world: Mat4::IDENTITY,
        node: Some(SourceNodeAddress { scene: 0, index: node, path: document.node_path_in_scene(0, node).unwrap().into(),
            mesh: Some(document.node(node).unwrap().mesh.unwrap() as u32) }) };
    (root, relative, target)
}

#[test]
fn partitioned_reader_rejects_or_returns_the_complete_author_geometry() {
    let bytes = animated_shared_partition();
    let initial = evidence(&bytes);
    assert_eq!((initial.positions.len(), initial.indices.len()), (4, 6));
    assert_eq!(initial.animation, (1, vec![0.0, 1.0], vec![[0.0,0.0,0.0], [0.25,0.0,0.0]]));
    let document = GlbStructure::from_bytes(&bytes).unwrap();
    let view = document.authoring_view(&AtomicBool::new(false)).unwrap();
    assert_eq!(view.node(0).unwrap().unwrap().mesh, Some(0));
    assert_eq!(view.node(5).unwrap().unwrap().mesh, Some(0), "夹具的普通节点必须共享作者网格");
    match source_glbs::read_native_mesh_geometry(&document, 0, &AtomicBool::new(false)) {
        Err(error) => { explicit_rejection(&error); assert_eq!(document.encode().unwrap(), bytes); }
        Ok((_, primitives, _)) => {
            assert_eq!(primitives, vec![(initial.positions, initial.indices)], "不能将第一绘制片当完整作者网格");
        }
    }
}

#[test]
fn partitioned_generated_piece_reader_rejects_or_resolves_the_author_geometry() {
    let bytes = animated_shared_partition();
    let initial = evidence(&bytes);
    let document = GlbStructure::from_bytes(&bytes).unwrap();
    let view = document.authoring_view(&AtomicBool::new(false)).unwrap();
    let part = view.parts().nodes[&0].parts.iter().find(|part| part.node != 0)
        .expect("夹具必须包含独立派生绘制节点").node;
    assert_eq!(view.drawing(part).unwrap().0, 0, "派生片必须属于同一作者节点");
    match source_glbs::read_native_mesh_geometry(&document, part, &AtomicBool::new(false)) {
        Err(error) => { explicit_rejection(&error); assert_eq!(document.encode().unwrap(), bytes); }
        Ok((_, primitives, _)) => assert_eq!(primitives, vec![(initial.positions, initial.indices)],
            "派生绘制节点不能作为不完整的独立作者网格"),
    }
}

#[test]
fn partitioned_modeling_preserves_standard_fallback_and_honors_cancel() {
    let ordinary = GlbStructure::from_bytes(&skin_partition_fixture::original()).unwrap();
    let (mesh, geometry, _) = source_glbs::read_native_mesh_geometry(&ordinary, 0, &AtomicBool::new(false)).unwrap();
    assert_eq!(mesh, 0);
    assert_eq!((geometry[0].0.len(), geometry[0].1.len()), (4, 6));
    assert!(source_glbs::read_native_mesh_geometry(&ordinary, 0, &AtomicBool::new(true))
        .unwrap_err().contains("取消"));

    let mut changed = GlbStructure::from_bytes(&animated_shared_partition()).unwrap();
    let view = changed.authoring_view(&AtomicBool::new(false)).unwrap();
    let generated = *view.parts().generated_nodes.first().expect("夹具必须存在派生片");
    drop(view);
    changed.set_node_extra(generated, "external_edit", Some(serde_json::json!(true))).unwrap();
    let view = changed.authoring_view(&AtomicBool::new(false)).unwrap();
    assert!(view.parts().fallback_reason.is_some(), "外部修改必须回退到标准节点");
    assert!(view.drawing(0).is_none() && view.drawing(generated).is_none());
    drop(view);
    for node in [0, generated] {
        let (_, geometry, _) = source_glbs::read_native_mesh_geometry(&changed, node, &AtomicBool::new(false)).unwrap();
        assert_eq!(geometry, vec![changed.primitive_geometry(node, 0).unwrap()], "失效关联应保留标准 glTF 内容");
    }
}

#[test]
fn partitioned_direct_standalone_commits_recheck_the_frozen_source() {
    let bytes = animated_shared_partition();
    let mut structure = GlbStructure::from_bytes(&bytes).unwrap();
    let view = structure.authoring_view(&AtomicBool::new(false)).unwrap();
    let generated = *view.parts().generated_nodes.first().unwrap();
    drop(view);
    for node in [0, generated] {
        // 绕过进入读取，模拟旧票据在作者关联已经建立后才到达。
        let mesh = structure.node(node).unwrap().mesh.unwrap();
        let primitives = vec![structure.primitive_geometry(node, 0).unwrap()];
        let (positions, transforms) = point_candidate(&primitives);
        let error = apply_positions(&mut structure, node, mesh, &primitives, &positions, &transforms).unwrap_err();
        explicit_rejection(&error);
        assert_eq!(structure.encode().unwrap(), bytes);
        let work = native_world_mesh_morphed(&primitives, None, Mat4::IDENTITY).unwrap();
        let result = subdivide_native(&primitives, &work, Mat4::IDENTITY, MeshElementKind::Face,
            &MeshSelection::single(0), SubdivisionOptions::default(), None).unwrap();
        let error = apply_topology(&mut structure, node, mesh, &primitives, &result.primitives).unwrap_err();
        explicit_rejection(&error);
        assert_eq!(structure.encode().unwrap(), bytes);
    }
}

#[test]
fn partitioned_standalone_point_edit_reprojects_every_piece_or_preserves_the_source() {
    let bytes = animated_shared_partition();
    let initial = evidence(&bytes);
    let disk = OwnedFile::create(&bytes);
    let document = AnimationDocument::from_glb_bytes(Path::new("partitioned.glb"), bytes.clone()).unwrap();
    let source = GlbStructure::from_bytes(&bytes).unwrap();
    let (mesh, primitives, _) = match source_glbs::read_native_mesh_geometry(&source, 0, &AtomicBool::new(false)) {
        Ok(source) => source,
        Err(error) => { explicit_rejection(&error); assert_eq!(disk.reopen(), bytes); return; }
    };
    let (positions, transforms) = point_candidate(&primitives);
    let changed = match document.edit_mesh_structure_if_changed(0, |next|
        apply_positions(next, 0, mesh, &primitives, &positions, &transforms)) {
        Ok(Some(changed)) => changed,
        Ok(None) => panic!("真实顶点位移不能被当成空操作"),
        Err(error) => { explicit_rejection(&error); assert_eq!(document.encode().unwrap(), bytes);
            assert_eq!(disk.reopen(), bytes); return; }
    };
    assert_eq!(disk.reopen(), bytes, "未保存草稿不能提前改盘");
    let saved = OwnedFile::create(&changed.encode().unwrap());
    let actual = evidence(&saved.reopen());
    let mut expected = initial.positions.clone();
    expected[0] += Vec3::Z * 0.25;
    assert_eq!(actual.positions, expected, "全部作者顶点必须来自同一编辑目标");
    assert_eq!(actual.indices, initial.indices);
    assert_eq!(actual.weights, initial.weights);
    assert_eq!(actual.shared, initial.shared, "共享网格的另一节点不应受修改");
    assert_eq!(actual.shared_skin, initial.shared_skin);
    assert_eq!(actual.animation, initial.animation, "模型动画必须保留");
}

#[test]
fn partitioned_standalone_topology_preserves_other_faces_and_animation_or_rejects() {
    let bytes = animated_shared_partition();
    let initial = evidence(&bytes);
    let disk = OwnedFile::create(&bytes);
    let document = AnimationDocument::from_glb_bytes(Path::new("partitioned.glb"), bytes.clone()).unwrap();
    let source = GlbStructure::from_bytes(&bytes).unwrap();
    let (mesh, primitives, _) = match source_glbs::read_native_mesh_geometry(&source, 0, &AtomicBool::new(false)) {
        Ok(source) => source,
        Err(error) => { explicit_rejection(&error); assert_eq!(disk.reopen(), bytes); return; }
    };
    let world_mesh = native_world_mesh_morphed(&primitives, None, Mat4::IDENTITY).unwrap();
    let result = subdivide_native(&primitives, &world_mesh, Mat4::IDENTITY, MeshElementKind::Face,
        &MeshSelection::single(0), SubdivisionOptions::default(), None).unwrap();
    let changed = match document.edit_mesh_structure_if_changed(0, |next|
        apply_topology(next, 0, mesh, &primitives, &result.primitives)) {
        Ok(Some(changed)) => changed,
        Ok(None) => panic!("真实细分不能被当成空操作"),
        Err(error) => { explicit_rejection(&error); assert_eq!(document.encode().unwrap(), bytes);
            assert_eq!(disk.reopen(), bytes); return; }
    };
    assert_eq!(disk.reopen(), bytes);
    let saved = OwnedFile::create(&changed.encode().unwrap());
    let actual = evidence(&saved.reopen());
    assert_eq!((actual.positions.clone(), actual.indices.clone()),
        (result.primitives[0].positions.clone(), result.primitives[0].indices.clone()));
    assert_eq!(&actual.positions[..initial.positions.len()], initial.positions.as_slice());
    assert!(actual.indices.chunks_exact(3).any(|triangle| triangle == [0, 2, 3]), "未选作者面必须保留");
    assert!(actual.weights.starts_with(&initial.weights), "旧作者权重行不能被覆盖");
    for row in actual.weights.chunks_exact(32) { assert_eq!(row, &initial.weights[..32]); }
    assert_eq!(actual.shared, initial.shared);
    assert_eq!(actual.shared_skin, initial.shared_skin);
    assert_eq!(actual.animation, initial.animation);
}

#[test]
fn partitioned_scene_point_transaction_reprojects_or_preserves_disk_and_draft() {
    let bytes = animated_shared_partition();
    let initial = evidence(&bytes);
    let source = GlbStructure::from_bytes(&bytes).unwrap();
    let file = OwnedFile::create(&bytes);
    let (root, relative, target) = scene_target(&file, &source, 0);
    let draft = SourceGlbEdits::default();
    let (mesh, primitives, hash) = match source_glbs::read_mesh(&root, &target, &draft) {
        Ok(source) => source,
        Err(error) => { explicit_rejection(&error); assert_eq!(file.reopen(), bytes);
            assert!(draft.version(&relative).is_none()); return; }
    };
    let (positions, transforms) = point_candidate(&primitives);
    let edits = primitives.iter().zip(&positions).zip(&transforms).enumerate().map(|(primitive, (((old, indices), next), transform))|
        SourcePrimitivePositionEdit { primitive, expected_positions: old.clone().into(), expected_indices: indices.clone().into(),
            positions: next.clone().into(), local_linear: transform.local_linear, affected: transform.affected.clone().into(), mirrored: transform.mirrored.clone().into(), weighted: transform.weighted.clone().into() })
        .collect::<Vec<_>>().into();
    let next = match source_glbs::edit(&root, &draft, target, SourceGlbOperation::Mesh {
        expected_hash: hash, expected_mesh: mesh, change: NativeChange::Positions(edits) }) {
        Ok(Some((next, _))) => next,
        Ok(None) => panic!("真实场景顶点位移不能被当成空操作"),
        Err(error) => { explicit_rejection(&error); assert_eq!(file.reopen(), bytes);
            assert!(draft.version(&relative).is_none()); return; }
    };
    assert_eq!(file.reopen(), bytes, "场景草稿提交不能提前写盘");
    assert!(draft.version(&relative).is_none());
    let saved = OwnedFile::create(&next.version(&relative).unwrap().encoded_bytes().unwrap());
    let actual = evidence(&saved.reopen());
    let mut expected = initial.positions.clone();
    expected[0] += Vec3::Z * 0.25;
    assert_eq!(actual.positions, expected);
    assert_eq!(actual.indices, initial.indices);
    assert_eq!(actual.weights, initial.weights);
    assert_eq!(actual.shared, initial.shared);
    assert_eq!(actual.shared_skin, initial.shared_skin);
    assert_eq!(actual.animation, initial.animation);
}

#[test]
fn partitioned_scene_topology_transaction_preserves_other_faces_or_rejects() {
    let bytes = animated_shared_partition();
    let initial = evidence(&bytes);
    let source = GlbStructure::from_bytes(&bytes).unwrap();
    let file = OwnedFile::create(&bytes);
    let (root, relative, target) = scene_target(&file, &source, 0);
    let draft = SourceGlbEdits::default();
    let (mesh, primitives, hash) = match source_glbs::read_mesh(&root, &target, &draft) {
        Ok(source) => source,
        Err(error) => { explicit_rejection(&error); assert_eq!(file.reopen(), bytes);
            assert!(draft.version(&relative).is_none()); return; }
    };
    let world_mesh = native_world_mesh_morphed(&primitives, None, Mat4::IDENTITY).unwrap();
    let result = subdivide_native(&primitives, &world_mesh, Mat4::IDENTITY, MeshElementKind::Face,
        &MeshSelection::single(0), SubdivisionOptions::default(), None).unwrap();
    let edits = primitives.iter().zip(result.primitives.iter()).enumerate().map(|(primitive, ((before, indices), output))|
        SourcePrimitiveTopologyEdit { primitive, expected_positions: before.clone().into(), expected_indices: indices.clone().into(),
            faces: Default::default(),
            vertices: output.vertices.clone().into(), positions: output.positions.clone().into(),
            indices: output.indices.clone().into() }).collect::<Vec<_>>().into();
    let next = match source_glbs::edit(&root, &draft, target, SourceGlbOperation::Mesh {
        expected_hash: hash, expected_mesh: mesh, change: NativeChange::Topology(edits) }) {
        Ok(Some((next, _))) => next,
        Ok(None) => panic!("真实场景细分不能被当成空操作"),
        Err(error) => { explicit_rejection(&error); assert_eq!(file.reopen(), bytes);
            assert!(draft.version(&relative).is_none()); return; }
    };
    assert_eq!(file.reopen(), bytes);
    assert!(draft.version(&relative).is_none());
    let saved = OwnedFile::create(&next.version(&relative).unwrap().encoded_bytes().unwrap());
    let actual = evidence(&saved.reopen());
    assert_eq!((actual.positions.clone(), actual.indices.clone()),
        (result.primitives[0].positions.clone(), result.primitives[0].indices.clone()));
    assert_eq!(&actual.positions[..initial.positions.len()], initial.positions.as_slice());
    assert!(actual.indices.chunks_exact(3).any(|triangle| triangle == [0, 2, 3]), "未选作者面必须保留");
    assert!(actual.weights.starts_with(&initial.weights));
    for row in actual.weights.chunks_exact(32) { assert_eq!(row, &initial.weights[..32]); }
    assert_eq!(actual.shared, initial.shared);
    assert_eq!(actual.shared_skin, initial.shared_skin);
    assert_eq!(actual.animation, initial.animation);
}

enum SharedEdit {
    Positions(Vec<Vec<Vec3>>, Vec<NativePositionTransform>),
    Topology(Arc<Vec<NativePrimitiveTopology>>),
}

fn shared_edit(primitives: &[Primitive], topology: bool) -> (SharedEdit, Primitive) {
    if topology {
        let mesh = native_world_mesh_morphed(primitives, None, Mat4::IDENTITY).unwrap();
        let result = subdivide_native(primitives, &mesh, Mat4::IDENTITY, MeshElementKind::Face,
            &MeshSelection::single(0), SubdivisionOptions::default(), None).unwrap();
        let expected = (result.primitives[0].positions.clone(), result.primitives[0].indices.clone());
        (SharedEdit::Topology(result.primitives), expected)
    } else {
        let (positions, transforms) = point_candidate(primitives);
        let expected = (positions[0].clone(), primitives[0].1.clone());
        (SharedEdit::Positions(positions, transforms), expected)
    }
}

fn verify_shared_node_change(initial: &Evidence, after: &Evidence, expected: &Primitive) {
    assert_eq!(&after.shared, expected, "普通共享节点应只取得自己的修改结果");
    assert_eq!(after.positions, initial.positions, "普通节点不能改写分片作者网格");
    assert_eq!(after.indices, initial.indices);
    assert_eq!(after.weights, initial.weights);
    assert_eq!(after.shared_skin, initial.shared_skin);
    assert_eq!(after.animation, initial.animation);
}

fn scene_operation(mesh: usize, primitives: &[Primitive], hash: &str, edit: &SharedEdit) -> SourceGlbOperation {
    match edit {
        SharedEdit::Positions(positions, transforms) => {
            let edits = primitives.iter().zip(positions).zip(transforms).enumerate().map(|(primitive, (((old, indices), next), transform))|
                SourcePrimitivePositionEdit { primitive, expected_positions: old.clone().into(), expected_indices: indices.clone().into(),
                    positions: next.clone().into(), local_linear: transform.local_linear, affected: transform.affected.clone().into(), mirrored: transform.mirrored.clone().into(), weighted: transform.weighted.clone().into() })
                .collect::<Vec<_>>().into();
            SourceGlbOperation::Mesh { expected_hash: hash.into(), expected_mesh: mesh, change: NativeChange::Positions(edits) }
        }
        SharedEdit::Topology(output) => {
            let edits = primitives.iter().zip(output.iter()).enumerate().map(|(primitive, ((before, indices), output))|
                SourcePrimitiveTopologyEdit { primitive, expected_positions: before.clone().into(), expected_indices: indices.clone().into(),
                    faces: Default::default(),
                    vertices: output.vertices.clone().into(), positions: output.positions.clone().into(),
                    indices: output.indices.clone().into() }).collect::<Vec<_>>().into();
            SourceGlbOperation::Mesh { expected_hash: hash.into(), expected_mesh: mesh, change: NativeChange::Topology(edits) }
        }
    }
}

#[test]
fn partitioned_direct_scene_commits_recheck_the_frozen_source() {
    let bytes = animated_shared_partition();
    let structure = GlbStructure::from_bytes(&bytes).unwrap();
    let view = structure.authoring_view(&AtomicBool::new(false)).unwrap();
    let generated = *view.parts().generated_nodes.first().unwrap();
    drop(view);
    let file = OwnedFile::create(&bytes);
    let (root, relative, shared) = scene_target(&file, &structure, 5);
    let draft = SourceGlbEdits::default();
    let (_, _, hash) = source_glbs::read_mesh(&root, &shared, &draft).unwrap();
    for node in [0, generated] {
        let (_, _, target) = scene_target(&file, &structure, node);
        let mesh = structure.node(node).unwrap().mesh.unwrap();
        let primitives = vec![structure.primitive_geometry(node, 0).unwrap()];
        for topology in [false, true] {
            let (edit, _) = shared_edit(&primitives, topology);
            let operation = scene_operation(mesh, &primitives, &hash, &edit);
            let error = source_glbs::edit(&root, &draft, target.clone(), operation).err()
                .expect("绕过进入读取的过期分片候选必须被提交门拒绝");
            explicit_rejection(&error);
            assert_eq!(file.reopen(), bytes);
            assert!(draft.version(&relative).is_none());
        }
    }
}

fn shared_standalone(topology: bool) {
    let bytes = animated_shared_partition();
    let initial = evidence(&bytes);
    let disk = OwnedFile::create(&bytes);
    let document = AnimationDocument::from_glb_bytes(Path::new("partitioned.glb"), bytes.clone()).unwrap();
    let source = GlbStructure::from_bytes(&bytes).unwrap();
    let (mesh, primitives, _) = match source_glbs::read_native_mesh_geometry(&source, 5, &AtomicBool::new(false)) {
        Ok(source) => source,
        Err(error) => { explicit_rejection(&error); assert_eq!(disk.reopen(), bytes); return; }
    };
    assert_eq!(primitives, vec![initial.shared.clone()], "普通节点须读取完整的共享网格");
    let (edit, expected) = shared_edit(&primitives, topology);
    let changed = match document.edit_mesh_structure_if_changed(5, |next| match &edit {
        SharedEdit::Positions(positions, transforms) => apply_positions(next, 5, mesh, &primitives, positions, transforms),
        SharedEdit::Topology(output) => apply_topology(next, 5, mesh, &primitives, output),
    }) {
        Ok(Some(changed)) => changed,
        Ok(None) => panic!("普通共享节点的真实编辑不能被当成空操作"),
        Err(error) => { explicit_rejection(&error); assert_eq!(document.encode().unwrap(), bytes);
            assert_eq!(disk.reopen(), bytes); return; }
    };
    assert_eq!(disk.reopen(), bytes, "草稿确认前不能改动原文件");
    let saved = OwnedFile::create(&changed.encode().unwrap());
    verify_shared_node_change(&initial, &evidence(&saved.reopen()), &expected);
}

fn shared_scene(topology: bool) {
    let bytes = animated_shared_partition();
    let initial = evidence(&bytes);
    let source = GlbStructure::from_bytes(&bytes).unwrap();
    let file = OwnedFile::create(&bytes);
    let (root, relative, target) = scene_target(&file, &source, 5);
    let draft = SourceGlbEdits::default();
    let (mesh, primitives, hash) = match source_glbs::read_mesh(&root, &target, &draft) {
        Ok(source) => source,
        Err(error) => { explicit_rejection(&error); assert_eq!(file.reopen(), bytes);
            assert!(draft.version(&relative).is_none()); return; }
    };
    assert_eq!(primitives, vec![initial.shared.clone()]);
    let (edit, expected) = shared_edit(&primitives, topology);
    let operation = scene_operation(mesh, &primitives, &hash, &edit);
    let next = match source_glbs::edit(&root, &draft, target, operation) {
        Ok(Some((next, _))) => next,
        Ok(None) => panic!("场景共享节点的真实编辑不能被当成空操作"),
        Err(error) => { explicit_rejection(&error); assert_eq!(file.reopen(), bytes);
            assert!(draft.version(&relative).is_none()); return; }
    };
    assert_eq!(file.reopen(), bytes);
    assert!(draft.version(&relative).is_none());
    let saved = OwnedFile::create(&next.version(&relative).unwrap().encoded_bytes().unwrap());
    verify_shared_node_change(&initial, &evidence(&saved.reopen()), &expected);
}

#[test]
fn partitioned_shared_standalone_point_preserves_author_baseline() { shared_standalone(false); }
#[test]
fn partitioned_shared_standalone_topology_preserves_author_baseline() { shared_standalone(true); }
#[test]
fn partitioned_shared_scene_point_preserves_author_baseline() { shared_scene(false); }
#[test]
fn partitioned_shared_scene_topology_preserves_author_baseline() { shared_scene(true); }

#[test]
fn partitioned_shared_skin_reorder_preserves_author_binding_and_animation() {
    let bytes = animated_shared_partition();
    let initial = evidence(&bytes);
    let disk = OwnedFile::create(&bytes);
    let document = AnimationDocument::from_glb_bytes(Path::new("partitioned.glb"), bytes.clone()).unwrap();
    let mut rows = Vec::new();
    for vertex in 0..4 {
        // 重排后第 0 槽指向原骨骼 1，第 1 槽指向原骨骼 0；首点实际改变影响骨骼。
        for joint in [if vertex == 0 { 0_u16 } else { 1 }, 0, 0, 0] { rows.extend(joint.to_le_bytes()); }
        for weight in [1.0_f32, 0.0, 0.0, 0.0] { rows.extend(weight.to_le_bytes()); }
    }
    let updates = [GlbWeightUpdate { node: 5, mesh: 0, skin: 0, primitive: 0, count: 4, bytes: &rows }];
    let matrices = [Mat4::IDENTITY, Mat4::from_translation(Vec3::new(0.125, 0.0, 0.0))];
    let remaps = [GlbSkinRemap { node: 5, mesh: 0, skin: 0, order: &[1, 0], inverse_bindposes: &matrices }];
    let changed = document.edit_mesh_structure_if_changed(5, |next| {
        next.replace_skin_weights(&updates, &remaps, &AtomicBool::new(false))?;
        Ok(true)
    }).unwrap().expect("实际权重和关节顺序修改必须生成草稿");
    assert_eq!(disk.reopen(), bytes, "权重草稿不能提前改盘");
    let saved = OwnedFile::create(&changed.encode().unwrap());
    let output = saved.reopen();
    let after = evidence(&output);
    assert_eq!(after.positions, initial.positions, "共享 skin 改动不能破坏分片作者网格");
    assert_eq!(after.indices, initial.indices);
    assert_eq!(after.weights, initial.weights);
    assert_eq!(after.shared, initial.shared);
    assert_eq!(after.animation, initial.animation);
    assert_eq!(after.shared_skin.0, [2, 1], "普通节点采用的关节顺序必须真实变化");
    assert_ne!(initial.shared_skin.1[0], initial.shared_skin.1[1], "夹具须能辨别逆绑定顺序");
    assert_eq!(after.shared_skin.1, [initial.shared_skin.1[1], initial.shared_skin.1[0]],
        "重排后逆绑定必须跟随原关节");
    let parsed = gltf::Gltf::from_slice(&output).unwrap();
    let node = parsed.nodes().nth(5).unwrap();
    assert_ne!(node.skin().unwrap().index(), 0, "原作者 skin 必须写时复制");
    assert_ne!(node.mesh().unwrap().index(), 0, "原作者 mesh 必须写时复制");
    let joint_nodes = node.skin().unwrap().joints().map(|joint| joint.index()).collect::<Vec<_>>();
    let mesh = node.mesh().unwrap();
    let primitive = mesh.primitives().next().unwrap();
    let reader = primitive.reader(|_| parsed.blob.as_deref());
    let ids = reader.read_joints(0).unwrap().into_u16().collect::<Vec<_>>();
    let weights = reader.read_weights(0).unwrap().into_f32().collect::<Vec<_>>();
    for (vertex, (&id, &weight)) in ids.iter().map(|row| &row[0]).zip(weights.iter().map(|row| &row[0])).enumerate() {
        assert_eq!(joint_nodes[id as usize], if vertex == 0 { 2 } else { 1 });
        assert_eq!(weight, 1.0);
    }
}
