//! 绑骨暂存到正式标准蒙皮的回归，另可复查真实 Blender 高槽和宽分片证据。

use super::*;
use crate::files::Stage;
use sha2::{Digest, Sha256};
use std::{
    collections::{BTreeSet, HashSet},
    fs,
    io::Write,
    path::PathBuf,
};

fn sidecars(stage: &Stage, ordinal: usize, vertices: [u32; 3]) -> Value {
    let mut mapping = b"FMP1".to_vec();
    for index in [1, 1, 0, 3].into_iter().chain(vertices) {
        mapping.extend(index.to_le_bytes());
    }
    let mut weights = b"FRW1".to_vec();
    for field in [4_u32, 2, 4] {
        weights.extend(field.to_le_bytes());
    }
    for joint in [0_u32, 0, 1] {
        for slot in [joint, 0, 0, 0] {
            weights.extend(slot.to_le_bytes());
        }
        for weight in [1.0_f32, 0.0, 0.0, 0.0] {
            weights.extend(weight.to_le_bytes());
        }
    }
    // 最后一个 Blender 作者顶点未进入官方图元，保留空权重行且不改变其他顶点编号。
    weights.extend([0_u8; 32]);
    fs::write(stage.path(&format!("mesh-{ordinal}.fmap")), &mapping).unwrap();
    fs::write(stage.path(&format!("mesh-{ordinal}.fwr")), &weights).unwrap();
    json!({
        "meshOrdinal": ordinal, "vertexCount": 4, "skin": 0,
        "mappingSha256": stage::hex(Sha256::digest(mapping).into()),
        "weightSha256": stage::hex(Sha256::digest(weights).into())
    })
}

fn fixture(stage: &Stage, mapping: [u32; 3]) -> (serde_json::Value, Vec<u8>) {
    let mut bytes = Vec::new();
    for value in [
        0_f32, 0., 0., 1., 0., 0., 0., 1., 0., 0., 0., 1., 0., 0., 1.,
    ] {
        bytes.extend(value.to_le_bytes());
    }
    for _ in 0..2 {
        for value in bevy::prelude::Mat4::IDENTITY.to_cols_array() {
            bytes.extend(value.to_le_bytes());
        }
    }
    let first = sidecars(stage, 0, mapping);
    let second = sidecars(stage, 1, [0, 2, 1]);
    let extension = stage::EXTENSION;
    let document = json!({
        "asset":{"version":"2.0"},
        "extensionsUsed":[extension],
        "scene":0,"scenes":[{"nodes":[0,1,2]}],
        "nodes":[
            {"name":"对象 A","mesh":0,"translation":[1.,0.,0.],"extensions":{(extension):first}},
            {"name":"对象 B","mesh":0,"translation":[2.,0.,0.],"extensions":{(extension):second}},
            {"name":"joint-main","children":[3]},{"name":"joint-other"}
        ],
        "meshes":[{"name":"共享作者网格","primitives":[{"attributes":{"POSITION":0,"TEXCOORD_0":1},"material":0}]}],
        "materials":[{"name":"作者材质"}],
        "skins":[{"joints":[2,3],"inverseBindMatrices":2,"skeleton":2}],
        "accessors":[
            {"bufferView":0,"componentType":5126,"count":3,"type":"VEC3","min":[0.,0.,0.],"max":[1.,1.,0.]},
            {"bufferView":1,"componentType":5126,"count":3,"type":"VEC2"},
            {"bufferView":2,"componentType":5126,"count":2,"type":"MAT4"}
        ],
        "bufferViews":[
            {"buffer":0,"byteLength":36,"target":34962},
            {"buffer":0,"byteOffset":36,"byteLength":24,"target":34962},
            {"buffer":0,"byteOffset":60,"byteLength":128}
        ],
        "buffers":[{"byteLength":bytes.len()}],
    });
    (document, bytes)
}

fn write_stage(stage: &Stage, document: Value, binary: Vec<u8>, cancel: &AtomicBool) {
    let length = binary.len();
    GlbOutput::assemble(
        Arc::new(binary),
        0..length,
        document,
        Vec::new(),
        None,
        cancel,
    )
    .unwrap()
    .write(&stage.path("bridge.glb"), cancel)
    .unwrap();
}

#[test]
fn blender_stage_keeps_shared_objects_and_reopens_exact_author_weights() {
    let cancel = AtomicBool::new(false);
    let stage = Stage::new(&std::env::temp_dir().join("assets")).unwrap();
    let (source, binary) = fixture(&stage, [2, 0, 1]);
    write_stage(&stage, source.clone(), binary, &cancel);
    let staged = stage.path("bridge.glb");
    let output = stage.path("final.glb");
    let names = HashSet::from(["joint-main".into(), "joint-other".into()]);
    assert!(files::check_output_model(&staged, &names, &cancel).is_err());
    finish_blender_skin(&staged, &output, &cancel).unwrap();
    files::check_output_model(&output, &names, &cancel).unwrap();
    let bytes = fs::read(output).unwrap();
    let (document, _) = container(&bytes, &cancel).unwrap();
    assert!(document.get("extensionsUsed").is_none());
    assert_eq!(document["materials"], source["materials"]);
    assert_eq!(document["scenes"], source["scenes"]);
    let glb = gltf::Gltf::from_slice(&bytes).unwrap();
    let payload = glb.blob.as_deref().unwrap();
    let mut meshes = HashSet::new();
    for (node, expected) in glb.nodes().take(2).zip([[1, 0, 0], [0, 1, 0]]) {
        assert!(document["nodes"][node.index()].get("extensions").is_none());
        assert_eq!(
            document["nodes"][node.index()]["translation"],
            source["nodes"][node.index()]["translation"]
        );
        let mesh = node.mesh().unwrap();
        meshes.insert(mesh.index());
        let primitive = mesh.primitives().next().unwrap();
        assert_eq!(primitive.material().index(), Some(0));
        let reader = primitive.reader(|_| Some(payload));
        assert_eq!(reader.read_tex_coords(0).unwrap().into_f32().count(), 3);
        assert!(
            reader
                .read_joints(0)
                .unwrap()
                .into_u16()
                .map(|row| row[0])
                .eq(expected)
        );
        assert!(
            reader
                .read_weights(0)
                .unwrap()
                .into_f32()
                .all(|row| row == [1., 0., 0., 0.])
        );
    }
    assert_eq!(meshes.len(), 2);
}

#[test]
fn blender_stage_rejects_a_valid_hash_with_a_wrong_vertex_and_keeps_source() {
    let cancel = AtomicBool::new(false);
    let stage = Stage::new(&std::env::temp_dir().join("assets")).unwrap();
    let (source, binary) = fixture(&stage, [4, 0, 1]);
    write_stage(&stage, source, binary, &cancel);
    let input = stage.path("bridge.glb");
    let output = stage.path("final.glb");
    let original = fs::read(&input).unwrap();
    let error = finish_blender_skin(&input, &output, &cancel).unwrap_err();
    assert!(error.contains("不存在的作者顶点"), "{error}");
    assert_eq!(fs::read(&input).unwrap(), original);
    assert!(!output.exists());
    let cancelled = AtomicBool::new(true);
    assert!(finish_blender_skin(&input, &output, &cancelled).is_err());
    assert!(!output.exists());
}

#[test]
fn blender_stage_rejects_an_exported_vertex_that_needs_a_neutral_joint() {
    let cancel = AtomicBool::new(false);
    let stage = Stage::new(&std::env::temp_dir().join("assets")).unwrap();
    let (source, binary) = fixture(&stage, [3, 0, 1]);
    write_stage(&stage, source, binary, &cancel);
    let output = stage.path("final.glb");
    let error = finish_blender_skin(&stage.path("bridge.glb"), &output, &cancel).unwrap_err();
    assert!(error.contains("中性关节"), "{error}");
    assert!(!output.exists());
}

#[test]
fn blender_stage_rejects_a_corrupted_weight_file() {
    let cancel = AtomicBool::new(false);
    let stage = Stage::new(&std::env::temp_dir().join("assets")).unwrap();
    let (source, binary) = fixture(&stage, [2, 0, 1]);
    write_stage(&stage, source, binary, &cancel);
    let sidecar = stage.path("mesh-0.fwr");
    let mut contents = fs::read(&sidecar).unwrap();
    contents[16] ^= 1;
    fs::write(sidecar, contents).unwrap();
    let output = stage.path("final.glb");
    let error = finish_blender_skin(&stage.path("bridge.glb"), &output, &cancel).unwrap_err();
    assert!(error.contains("SHA-256"), "{error}");
    assert!(!output.exists());
}

#[test]
#[ignore = "需要本轮独占 Blender 夹具的实际证据目录"]
fn blender_stage_reopens_real_over_and_wide_glb_evidence() {
    let cancel = AtomicBool::new(false);
    let evidence = std::env::var_os("FEATHRISE_BLENDER_WIDE_EVIDENCE")
        .expect("指定包含 over、wide 的证据根目录");
    let final_evidence =
        std::env::var_os("FEATHRISE_BLENDER_WIDE_FINAL_EVIDENCE").map(PathBuf::from);
    if let Some(directory) = &final_evidence {
        assert!(directory.is_absolute(), "最终 GLB 证据目录需要绝对路径");
        assert!(!directory.exists(), "最终 GLB 证据目录必须是新目录");
    }
    let mut products = Vec::new();
    for (case, expected_vertices, expected_influences) in [("over", 6, 2), ("wide", 21_846, 65_538)]
    {
        let root = Path::new(&evidence).join(format!("blender-wide-weight-bridge-20261211-{case}"));
        let stage = Stage::new(&std::env::temp_dir().join("assets")).unwrap();
        for name in ["bridge.glb", "mesh-0.fmap", "mesh-0.fwr"] {
            fs::copy(root.join(name), stage.path(name)).unwrap();
        }
        let input = stage.path("bridge.glb");
        let output = stage.path("final.glb");
        let staged = fs::read(&input).unwrap();
        let (source, _) = container(&staged, &cancel).unwrap();
        let names: HashSet<_> = list(&source["skins"][0], "joints")
            .unwrap()
            .iter()
            .map(|joint| {
                source["nodes"][index(joint).unwrap()]["name"]
                    .as_str()
                    .unwrap()
                    .to_owned()
            })
            .collect();
        assert_eq!(names.len(), 65_796);
        assert!(files::check_output_model(&input, &names, &cancel).is_err());
        finish_blender_skin(&input, &output, &cancel).unwrap();
        files::check_output_model(&output, &names, &cancel).unwrap();
        assert_eq!(staged, fs::read(&input).unwrap());
        let bytes = fs::read(output).unwrap();
        let (doc, _) = container(&bytes, &cancel).unwrap();
        assert_eq!(doc["materials"], source["materials"]);
        assert_eq!(doc["scenes"], source["scenes"]);
        let structure = GlbStructure::from_bytes(&bytes).unwrap();
        let verified = structure.author_skin_parts(&cancel).unwrap();
        assert_eq!(verified.nodes.len(), usize::from(case == "wide"));
        let glb = gltf::Gltf::from_slice(&bytes).unwrap();
        let payload = glb.blob.as_deref().unwrap();
        let mut actual = BTreeSet::new();
        let mut vertices = 0;
        for node in glb.nodes() {
            let Some(mesh) = node.mesh() else {
                continue;
            };
            let skin = node.skin().unwrap();
            let joints: Vec<_> = skin.joints().map(|joint| joint.name().unwrap()).collect();
            for primitive in mesh.primitives() {
                assert!(primitive.material().index().is_some());
                let reader = primitive.reader(|_| Some(payload));
                assert!(reader.read_tex_coords(0).is_some());
                let weights: Vec<_> = reader
                    .read_joints(0)
                    .unwrap()
                    .into_u16()
                    .zip(reader.read_weights(0).unwrap().into_f32())
                    .collect();
                let referenced: HashSet<_> = reader.read_indices().unwrap().into_u32().collect();
                vertices += referenced.len();
                for vertex in referenced {
                    let (slots, weights) = weights[vertex as usize];
                    for (slot, weight) in slots.into_iter().zip(weights) {
                        if weight > 0.0 {
                            actual.insert(joints[usize::from(slot)]);
                        }
                    }
                }
            }
        }
        assert_eq!(vertices, expected_vertices);
        assert_eq!(actual.len(), expected_influences);
        if case == "wide" {
            assert!(
                (0..expected_influences)
                    .all(|id| actual.contains(format!("WideProbeJoint{id:05}").as_str()))
            );
        } else {
            assert_eq!(
                actual,
                BTreeSet::from(["WideProbeRoot", "WideProbeBranch255"])
            );
        }
        if final_evidence.is_some() {
            products.push((case, bytes));
        }
    }
    if let Some(directory) = final_evidence {
        // 两档完成正式写出与独立读回后才保留证据。目录和文件均以新建方式占用。
        fs::create_dir(&directory).expect("新建最终 GLB 证据目录");
        let write_new = |path: &Path, bytes: &[u8]| {
            let mut file = fs::OpenOptions::new()
                .write(true)
                .create_new(true)
                .open(path)
                .expect("新建最终 GLB 证据");
            file.write_all(bytes).expect("写入最终 GLB 证据");
            file.sync_all().expect("提交最终 GLB 证据");
        };
        let mut files = Vec::new();
        for (case, bytes) in products {
            let name = format!("{case}.glb");
            write_new(&directory.join(&name), &bytes);
            files.push(json!({
                "path": name,
                "bytes": bytes.len(),
                "sha256": stage::hex(Sha256::digest(bytes).into()),
            }));
        }
        let report = serde_json::to_vec_pretty(&json!({"files": files})).unwrap();
        write_new(&directory.join("evidence-sha256.json"), &report);
    }
}
