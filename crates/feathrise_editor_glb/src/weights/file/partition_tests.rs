//! GLB 单组关节索引位宽与骨架总数分离的真实文件回归。

use super::*;
use crate::weights::asset::decode;
use feathrise_editor_animation_model::data::GlbStructure;
use serde_json::json;

const JOINTS: usize = u16::MAX as usize + 2;
const DRAWN_VERTICES: usize = JOINTS + 1;
const VERTICES: usize = DRAWN_VERTICES + 1;
const SHARED_FACE: [usize; 3] = [0, DRAWN_VERTICES - 1, 1];

fn resource_sizes(bytes: &[u8]) -> ([usize; 5], usize) {
    let (definition, bin) = crate::weights::asset::chunks(bytes).unwrap();
    let json: serde_json::Value = serde_json::from_slice(&bytes[definition]).unwrap();
    (["nodes", "meshes", "skins", "accessors", "bufferViews"].map(|table| json[table].as_array().unwrap().len()), bin.len())
}

#[test]
fn weight_edit_preserves_existing_partition_boundaries_when_they_still_fit() {
    let cancel = AtomicBool::new(false);
    let source = wide_skin_fixture();
    let document = decode(Arc::new(GlbStructure::from_bytes(&source).unwrap()), &cancel).unwrap();
    let mut rows = document.surfaces[0].info.original.to_vec();
    rows[JOINTS - 1].joints[0] = JOINTS - 1;
    let first = encode_bytes(&document, &[rows.into()], &cancel).unwrap();
    let part_ids = |bytes: &[u8]| {
        let (chunk, _) = crate::weights::asset::chunks(bytes).unwrap();
        let json: serde_json::Value = serde_json::from_slice(&bytes[chunk]).unwrap();
        json["extensions"]["FEATHRISE_skin_partitions"]["nodes"][0]["parts"]
            .as_array().unwrap().iter().map(|part| (part["node"].clone(), part["mesh"].clone(), part["skin"].clone()))
            .collect::<Vec<_>>()
    };
    let original_parts = part_ids(&first);
    assert!(original_parts.len() > 1);
    let reopened = decode(Arc::new(GlbStructure::from_bytes(&first).unwrap()), &cancel).unwrap();
    let mut changed = reopened.surfaces[0].info.original.to_vec();
    // 实际关节数降至一片可容纳，但现有两片仍合法；不得无谓退役外部可能引用的身份。
    changed[42].joints[0] = 0;
    let second = encode_bytes(&reopened, &[changed.into()], &cancel).unwrap();
    assert_eq!(part_ids(&second), original_parts);
    assert_eq!(resource_sizes(&second), resource_sizes(&first));
    let after = decode(Arc::new(GlbStructure::from_bytes(&second).unwrap()), &cancel).unwrap();
    assert_eq!(after.surfaces[0].info.original[42].joints[0], 0);

    let mut overflow = reopened.surfaces[0].info.original.to_vec();
    // 第一个旧片已接近局部槽上限，同时加入两根原本在另一片的关节必须重新分组。
    overflow[0].joints = [0, JOINTS - 2, JOINTS - 1, 0];
    overflow[0].weights = [0.5, 0.25, 0.25, 0.0];
    let overflow = [Arc::from(overflow)];
    let error = encode_bytes(&reopened, &overflow, &cancel).unwrap_err();
    assert!(error.contains("附加数据"), "无法保留旧身份时必须明确保留草稿：{error}");
    assert_eq!(reopened.structure.encode().unwrap(), *first);

    // 同一溢出草稿移除未知作者数据，改用已知骨骼集合。集合锁不能阻止重新分片或改变全局关节编号。
    use feathrise_editor_animation_model::data::BoneCollectionEdit::*;
    let mut grouped = (*reopened.structure).clone();
    grouped.clear_node_extras(0).unwrap();
    for edit in [
        Create { name: "衣摆".into(), color: [32, 120, 160] },
        Add { index: 0, nodes: Arc::from([1, JOINTS]) },
        SetLocked { index: 0, locked: true },
    ] { grouped.edit_bone_collection(edit).unwrap(); }
    let grouped = decode(Arc::new(grouped), &cancel).unwrap();
    let saved = encode_bytes(&grouped, &overflow, &cancel).unwrap();
    let after = decode(Arc::new(GlbStructure::from_bytes(&saved).unwrap()), &cancel).unwrap();
    assert_eq!(after.structure.json()["extras"], grouped.structure.json()["extras"]);
    assert_eq!(after.surfaces[0].info.original[0], overflow[0][0]);
}

/// 所有旧关节均有实际顶点影响，额外一个关节只在用户修改后参与绘制。
pub(super) fn wide_skin_fixture() -> Arc<Vec<u8>> {
    let mut binary = Vec::new();
    for vertex in 0..VERTICES {
        for value in [vertex as f32, if vertex % 3 == 2 { 1.0 } else { 0.0 }, 0.0] {
            binary.extend(value.to_le_bytes());
        }
    }
    let joint_offset = binary.len();
    for vertex in 0..VERTICES {
        let joint = if vertex <= u16::MAX as usize { vertex as u16 } else { 0 };
        for value in [joint, 0, 0, 0] { binary.extend(value.to_le_bytes()); }
    }
    let weight_offset = binary.len();
    for _ in 0..VERTICES {
        for value in [1.0_f32, 0.0, 0.0, 0.0] { binary.extend(value.to_le_bytes()); }
    }
    let uv_offset = binary.len();
    for vertex in 0..VERTICES {
        for value in [vertex as f32 / VERTICES as f32, 0.25_f32] {
            binary.extend(value.to_le_bytes());
        }
    }
    let indices_offset = binary.len();
    for index in (0..DRAWN_VERTICES).chain(SHARED_FACE) {
        binary.extend((index as u32).to_le_bytes());
    }
    let mut nodes = vec![json!({"name": "body", "mesh": 0, "skin": 0,
        "translation": [4.0, 5.0, 6.0], "extras": {"author": "keep"}})];
    nodes.extend((0..JOINTS).map(|joint| json!({"name": format!("Joint {joint}")})));
    // glTF 要求一个 skin 的所有关节属于同一场景内的共同根。
    nodes.push(json!({"name": "skeleton root", "children": (1..=JOINTS).collect::<Vec<_>>() }));
    let json = json!({
        "asset": {"version": "2.0"}, "scene": 0,
        "scenes": [{"nodes": [0, JOINTS + 1]}], "nodes": nodes,
        "skins": [{"skeleton": JOINTS + 1, "joints": (1..=JOINTS).collect::<Vec<_>>() }],
        "meshes": [{"primitives": [{"attributes": {"POSITION": 0, "JOINTS_0": 1,
            "WEIGHTS_0": 2, "TEXCOORD_0": 3}, "indices": 4, "material": 0}]}],
        "materials": [{"name": "author material"}],
        "buffers": [{"byteLength": binary.len()}],
        "bufferViews": [
            {"buffer": 0, "byteOffset": 0, "byteLength": joint_offset},
            {"buffer": 0, "byteOffset": joint_offset, "byteLength": weight_offset - joint_offset},
            {"buffer": 0, "byteOffset": weight_offset, "byteLength": uv_offset - weight_offset},
            {"buffer": 0, "byteOffset": uv_offset, "byteLength": indices_offset - uv_offset},
            {"buffer": 0, "byteOffset": indices_offset, "byteLength": binary.len() - indices_offset, "target": 34963}
        ],
        "accessors": [
            {"bufferView": 0, "componentType": 5126, "count": VERTICES, "type": "VEC3",
                "min": [0, 0, 0], "max": [VERTICES - 1, 1, 0]},
            {"bufferView": 1, "componentType": 5123, "count": VERTICES, "type": "VEC4"},
            {"bufferView": 2, "componentType": 5126, "count": VERTICES, "type": "VEC4"},
            {"bufferView": 3, "componentType": 5126, "count": VERTICES, "type": "VEC2"},
            {"bufferView": 4, "componentType": 5125, "count": DRAWN_VERTICES + SHARED_FACE.len(), "type": "SCALAR"}
        ]
    });
    let mut json = serde_json::to_vec(&json).unwrap();
    json.resize(json.len().next_multiple_of(4), b' ');
    let mut bytes = b"glTF".to_vec();
    bytes.extend(2_u32.to_le_bytes());
    bytes.extend(u32::try_from(28 + json.len() + binary.len()).unwrap().to_le_bytes());
    bytes.extend(u32::try_from(json.len()).unwrap().to_le_bytes());
    bytes.extend(b"JSON");
    bytes.extend(json);
    bytes.extend(u32::try_from(binary.len()).unwrap().to_le_bytes());
    bytes.extend(b"BIN\0");
    bytes.extend(binary);
    Arc::new(bytes)
}

#[test]
fn wide_joint_weights_split_and_reopen_without_losing_vertices_or_material() {
    let cancel = AtomicBool::new(false);
    let source = wide_skin_fixture();
    if let Some(path) = std::env::var_os("FEATHRISE_WIDE_SKIN_FIXTURE_CAPTURE") {
        std::fs::write(path, source.as_ref()).expect("无法保存本轮自建 GLB 夹具");
    }
    let structure = Arc::new(GlbStructure::from_bytes(&source).unwrap());
    let document = decode(structure, &cancel).unwrap();
    assert_eq!(document.surfaces[0].info.skin.joints.len(), JOINTS);
    let mut draft = document.surfaces[0].info.original.to_vec();
    draft[JOINTS - 1].joints[0] = JOINTS - 1;
    draft[DRAWN_VERTICES].joints[0] = JOINTS - 1;
    let saved = encode_bytes(&document, &[draft.into()], &cancel).unwrap();
    let (json_chunk, _) = crate::weights::asset::chunks(&saved).unwrap();
    let metadata: serde_json::Value = serde_json::from_slice(&saved[json_chunk]).unwrap();
    assert_eq!(metadata["nodes"][0]["extras"]["author"], "keep");
    let reopened = gltf::Gltf::from_slice(&saved).unwrap();
    let root = reopened.nodes().next().unwrap();
    assert_eq!(root.transform().decomposed().0, [4.0, 5.0, 6.0]);

    // 对每个输出三角独立还原作者关节身份，验证分组不丢点、不换材质或 UV。
    let mut triangles = Vec::new();
    let mut parts = 0;
    let mut shared_vertex_copies = 0;
    for node in reopened.nodes().filter(|node| node.mesh().is_some()) {
        let joints: Vec<_> = node.skin().expect("分组网格缺少蒙皮").joints()
            .map(|joint| joint.index() - 1).collect();
        for primitive in node.mesh().unwrap().primitives() {
            parts += 1;
            assert_eq!(primitive.material().name(), Some("author material"));
            let reader = primitive.reader(|_| reopened.blob.as_deref());
            let positions: Vec<_> = reader.read_positions().unwrap().collect();
            let slots: Vec<_> = reader.read_joints(0).unwrap().into_u16().collect();
            let weights: Vec<_> = reader.read_weights(0).unwrap().into_f32().collect();
            let uvs: Vec<_> = reader.read_tex_coords(0).unwrap().into_f32().collect();
            assert_eq!((slots.len(), weights.len(), uvs.len()), (positions.len(), positions.len(), positions.len()));
            let vertices: Vec<_> = positions.iter().enumerate().map(|(local, position)| {
                let source = position[0] as usize;
                assert!(source < DRAWN_VERTICES);
                shared_vertex_copies += usize::from(source == 0);
                let expected = if source < JOINTS { source } else { 0 };
                assert_eq!(joints[usize::from(slots[local][0])], expected);
                assert_eq!(weights[local], [1.0, 0.0, 0.0, 0.0]);
                assert_eq!(uvs[local], [source as f32 / VERTICES as f32, 0.25]);
                source
            }).collect();
            let indices: Vec<_> = reader.read_indices().map(|indices| indices.into_u32().collect())
                .unwrap_or_else(|| (0..vertices.len() as u32).collect());
            triangles.extend(indices.chunks_exact(3).map(|face| [vertices[face[0] as usize],
                vertices[face[1] as usize], vertices[face[2] as usize]]));
        }
    }
    assert!(parts > 1, "实际关节影响超出单组位宽时应自动分组");
    assert!(shared_vertex_copies > 1, "不同渲染片应共享同一原作者顶点");
    let expected: Vec<_> = (0..DRAWN_VERTICES).step_by(3).map(|first| [first, first + 1, first + 2])
        .chain(std::iter::once(SHARED_FACE)).collect();
    assert_eq!(triangles, expected);

    // 重开后任一原顶点仍应能选择完整骨架，而不是只能使用首次分组里的局部关节。
    let editable = decode(Arc::new(GlbStructure::from_bytes(&saved).unwrap()), &cancel).unwrap();
    assert_eq!(editable.surfaces.len(), 1);
    let original = &editable.surfaces[0];
    assert_eq!((original.info.node, original.info.mesh, original.info.skin.index), (0, 0, 0));
    assert_eq!(original.geometry().0.len(), VERTICES);
    assert_eq!(original.info.original[DRAWN_VERTICES].joints[0], JOINTS - 1,
        "未绘制的原顶点仍须保留实际编辑的宽关节槽");
    let (surface, vertex) = editable.surfaces.iter().enumerate().find_map(|(index, surface)| {
        surface.geometry().0.iter().position(|point| point[0] == 0.0).map(|vertex| (index, vertex))
    }).expect("重开后丢失原顶点");
    let joint = editable.surfaces[surface].info.skin.joints.iter()
        .position(|joint| joint.node == JOINTS).expect("重开后原顶点不能再选择完整骨架");
    let mut next: Vec<_> = editable.surfaces.iter().map(|part| part.info.original.clone()).collect();
    let mut changed = next[surface].to_vec();
    changed[vertex].joints = [joint, 0, 0, 0];
    changed[vertex].weights = [1.0, 0.0, 0.0, 0.0];
    changed[DRAWN_VERTICES].joints[0] = 1;
    next[surface] = changed.into();
    let saved_again = encode_bytes(&editable, &next, &cancel).expect("重开后无法再次编辑并保存");
    assert_eq!(resource_sizes(&saved_again), resource_sizes(&saved), "第二次保存必须回收原派生表和 BIN 后缀");
    if let Some(path) = std::env::var_os("FEATHRISE_WIDE_SKIN_OUTPUT_CAPTURE") {
        std::fs::write(path, saved_again.as_ref()).expect("无法保存本轮自建分组输出夹具");
    }
    let again = gltf::Gltf::from_slice(&saved_again).unwrap();
    assert_eq!(again.nodes().filter(|node| node.mesh().is_some()).count(), parts);
    let mut checked = false;
    for node in again.nodes().filter(|node| node.mesh().is_some()) {
        let joints: Vec<_> = node.skin().unwrap().joints().map(|joint| joint.index()).collect();
        for primitive in node.mesh().unwrap().primitives() {
            let reader = primitive.reader(|_| again.blob.as_deref());
            let positions: Vec<_> = reader.read_positions().unwrap().collect();
            let slots: Vec<_> = reader.read_joints(0).unwrap().into_u16().collect();
            for (index, _) in positions.iter().enumerate().filter(|(_, point)| point[0] == 0.0) {
                assert_eq!(joints[usize::from(slots[index][0])], JOINTS);
                checked = true;
            }
        }
    }
    assert!(checked, "再次保存后丢失已编辑顶点");
    let reopened_again = decode(Arc::new(GlbStructure::from_bytes(&saved_again).unwrap()), &cancel).unwrap();
    assert_eq!(reopened_again.surfaces.len(), 1);
    assert_eq!(reopened_again.surfaces[0].info.original[DRAWN_VERTICES].joints[0], 1);
    let footprint = (resource_sizes(&saved_again), saved_again.len());
    let mut repeated = saved_again.clone();
    for joint in [2, 3, 4] {
        let document = decode(Arc::new(GlbStructure::from_bytes(&repeated).unwrap()), &cancel).unwrap();
        let mut rows = document.surfaces[0].info.original.to_vec();
        rows[DRAWN_VERTICES].joints[0] = joint;
        repeated = encode_bytes(&document, &[rows.into()], &cancel).unwrap();
        assert_eq!((resource_sizes(&repeated), repeated.len()), footprint);
    }
    println!("五次保存的最后总表/BIN/文件体积 {footprint:?}");

    // 外部工具可合法改动标准分片的 UV。即使原作者数据仍在，也不能用它覆盖新派生内容。
    let (_, bin) = crate::weights::asset::chunks(&saved_again).unwrap();
    let uv = again.nodes().next().unwrap().mesh().unwrap().primitives().next().unwrap()
        .get(&gltf::Semantic::TexCoords(0)).unwrap();
    let offset = bin.start + uv.view().unwrap().offset() + uv.offset() + 4;
    let mut externally_changed = saved_again.as_ref().clone();
    externally_changed[offset..offset + 4].copy_from_slice(&0.5_f32.to_le_bytes());
    let valid_glb = gltf::Gltf::from_slice(&externally_changed).unwrap();
    let primitive = valid_glb.nodes().next().unwrap().mesh().unwrap().primitives().next().unwrap();
    assert_eq!(primitive.reader(|_| valid_glb.blob.as_deref()).read_tex_coords(0).unwrap().into_f32().next().unwrap()[1], 0.5);
    let external_source = Arc::new(GlbStructure::from_bytes(&externally_changed).unwrap());
    assert!(external_source.author_skin_parts(&cancel).err().unwrap().contains("已改变"));
    let fallback = decode(external_source.clone(), &cancel).expect("外部合法编辑后仍可按标准 GLB 打开");
    assert!(fallback.fallback_reason.as_deref().unwrap().contains("已改变"));
    assert_eq!(fallback.surfaces.len(), parts);
    assert_ne!(fallback.surfaces[0].info.mesh, 0);
    let previous = reopened_again.as_ref() as &dyn feathrise_editor_glb_model::weights::WeightDocument;
    assert!(previous.verify_source_geometry_and_weights(fallback.as_ref(), &cancel).unwrap_err().contains("作者关联"));
    let mut fallback_draft: Vec<_> = fallback.surfaces.iter().map(|surface| surface.info.original.clone()).collect();
    let info = &fallback.surfaces[0].info;
    let mut rows = info.original.to_vec();
    let slot = (rows[0].joints[0] + 1) % info.skin.joints.len();
    let selected_node = info.skin.joints[slot].node;
    rows[0].joints[0] = slot;
    fallback_draft[0] = rows.into();
    let recovered = encode_bytes(&fallback, &fallback_draft, &cancel).expect("标准 GLB 草稿可以正常保存");
    let recovered = decode(Arc::new(GlbStructure::from_bytes(&recovered).unwrap()), &cancel).unwrap();
    assert!(recovered.fallback_reason.is_none());
    assert!(recovered.structure.partitioned_skin_sources().unwrap().is_empty());
    let surface = &recovered.surfaces[0].info;
    assert_eq!(surface.skin.joints[surface.original[0].joints[0]].node, selected_node);
    let recovered_bytes = recovered.structure.encode().unwrap();
    let gltf = gltf::Gltf::from_slice(&recovered_bytes).unwrap();
    let primitive = gltf.nodes().next().unwrap().mesh().unwrap().primitives().next().unwrap();
    assert_eq!(primitive.reader(|_| gltf.blob.as_deref()).read_tex_coords(0).unwrap().into_f32().next().unwrap()[1], 0.5);
    assert_eq!(external_source.encode().unwrap(), externally_changed);
    assert_eq!(source, wide_skin_fixture(), "保存失败或成功都不能原地改写冻结来源");
}
