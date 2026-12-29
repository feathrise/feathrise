//! 主场景、建模和调权测试共用的真实两片 GLB；不依赖用户工程或预置二进制。

use crate::data::{GlbSkinPart, GlbSkinPartition, GlbStructure, GlbWideWeights};
use bevy::prelude::Mat4;
use serde_json::json;
use std::sync::atomic::AtomicBool;

/// 一个实际主场景作者节点、两个骨骼和两个共享顶点的三角面。
pub fn original() -> Vec<u8> {
    let mut binary = Vec::new();
    for position in [[0.0_f32, 0.0, 0.0], [1.0, 0.0, 0.0], [1.0, 1.0, 0.0], [0.0, 1.0, 0.0]] {
        for value in position { binary.extend(value.to_le_bytes()); }
    }
    for index in [0_u16, 1, 2, 0, 2, 3] { binary.extend(index.to_le_bytes()); }
    for _ in 0..4 { for joint in [0_u16, 0, 0, 0] { binary.extend(joint.to_le_bytes()); } }
    for _ in 0..4 { for weight in [1.0_f32, 0.0, 0.0, 0.0] { binary.extend(weight.to_le_bytes()); } }
    for _ in 0..2 { for value in Mat4::IDENTITY.to_cols_array() { binary.extend(value.to_le_bytes()); } }
    let mut json = serde_json::to_vec(&json!({
        "asset":{"version":"2.0"}, "scene":0, "scenes":[{"nodes":[0,3,4]}],
        "nodes":[{"mesh":0,"skin":0,"name":"作者对象", "extras":{"feathrise_id":"actor"}},
            {"name":"骨骼 0"}, {"name":"骨骼 1"}, {"name":"骨架", "children":[1,2]},
            {"extras":{"feathrise_scene_id":"EDGE-TEST",
                "feathrise_scene_version":feathrise_scene_content::SCENE_SCHEMA_VERSION}}],
        "skins":[{"skeleton":3,"joints":[1,2],"inverseBindMatrices":4}], "meshes":[{"primitives":[{
            "attributes":{"POSITION":0,"JOINTS_0":2,"WEIGHTS_0":3},"indices":1}]}],
        "buffers":[{"byteLength":binary.len()}],
        "bufferViews":[{"buffer":0,"byteOffset":0,"byteLength":48},
            {"buffer":0,"byteOffset":48,"byteLength":12},
            {"buffer":0,"byteOffset":60,"byteLength":32},
            {"buffer":0,"byteOffset":92,"byteLength":64},
            {"buffer":0,"byteOffset":156,"byteLength":128}],
        "accessors":[
            {"bufferView":0,"componentType":5126,"count":4,"type":"VEC3","min":[0,0,0],"max":[1,1,0]},
            {"bufferView":1,"componentType":5123,"count":6,"type":"SCALAR"},
            {"bufferView":2,"componentType":5123,"count":4,"type":"VEC4"},
            {"bufferView":3,"componentType":5126,"count":4,"type":"VEC4"},
            {"bufferView":4,"componentType":5126,"count":2,"type":"MAT4"}]
    })).unwrap();
    json.resize(json.len().next_multiple_of(4), b' ');
    let mut glb = b"glTF".to_vec();
    glb.extend(2_u32.to_le_bytes());
    glb.extend(((28 + json.len() + binary.len()) as u32).to_le_bytes());
    glb.extend((json.len() as u32).to_le_bytes());
    glb.extend(b"JSON");
    glb.extend(json);
    glb.extend((binary.len() as u32).to_le_bytes());
    glb.extend(b"BIN\0");
    glb.extend(binary);
    glb
}

pub fn partitioned() -> Result<Vec<u8>, String> {
    partitioned_with_second_vertices(&[0, 2, 3])
}

/// 输入仅用于校验公共编码器对错误顶点映射的拒绝。
pub fn partitioned_with_second_vertices(second_vertices: &[u32]) -> Result<Vec<u8>, String> {
    let mut structure = GlbStructure::from_bytes(&original())?;
    let mut rows = Vec::new();
    for _ in 0..4 {
        for joint in [0_u32, 0, 0, 0] { rows.extend(joint.to_le_bytes()); }
        for weight in [1.0_f32, 0.0, 0.0, 0.0] { rows.extend(weight.to_le_bytes()); }
    }
    let weights = [GlbWideWeights { primitive: 0, count: 4, influence_sets: 1, bytes: &rows }];
    let local_joints = [0_u16; 12];
    let parts = [
        GlbSkinPart { primitive: 0, mode: 4, vertices: &[0,1,2], indices: &[0,1,2],
            elements: &[0], joints: &[0,1], local_joints: &local_joints },
        GlbSkinPart { primitive: 0, mode: 4, vertices: second_vertices, indices: &[0,1,2],
            elements: &[1], joints: &[0,1], local_joints: &local_joints },
    ];
    let partition = GlbSkinPartition { node: 0, mesh: 0, skin: 0,
        inverse_bindposes: &[Mat4::IDENTITY, Mat4::IDENTITY], weights: &weights, parts: &parts };
    structure.replace_partitioned_skin_weights(&[partition], &AtomicBool::new(false))?;
    structure.encode()
}
