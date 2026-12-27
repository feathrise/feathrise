//! 设计中的大输入只在获得独占测量时段后手动运行。计时从载入开始，夹具构造不计作产品耗时。
use super::*;
use std::{sync::atomic::AtomicBool, time::Instant};

const SIZE: usize = 256 << 20;
const JSON: usize = 16 << 20;
const BIN: usize = SIZE - JSON - 28; // GLB 头 12 字节，JSON 与 BIN 各有 8 字节块头。
const VERTICES: usize = 500_000;
const TRIANGLES: usize = 1_000_000;
const PRIMITIVES: usize = 128;
const CHANNELS: usize = 32_768;
const KEYS: usize = 2_000_000;

fn sample() -> Vec<u8> {
    let mut accessors = vec![];
    let mut primitives = vec![];
    let mut binary = Vec::with_capacity(BIN);
    let mut indices = Vec::with_capacity(TRIANGLES * 12);
    for i in 0..PRIMITIVES {
        let count = VERTICES * (i + 1) / PRIMITIVES - VERTICES * i / PRIMITIVES;
        let triangles = TRIANGLES * (i + 1) / PRIMITIVES - TRIANGLES * i / PRIMITIVES;
        let position = accessors.len();
        accessors.push(json!({"bufferView":0,"byteOffset":binary.len(),"componentType":5126,
            "type":"VEC3","count":count,"min":[0,0,0],"max":[1,1,0]}));
        accessors.push(json!({"bufferView":1,"byteOffset":indices.len(),"componentType":5125,
            "type":"SCALAR","count":triangles * 3}));
        primitives.push(json!({"attributes":{"POSITION":position},"indices":position+1,"material":1}));
        for v in 0..count {
            let xyz = [[0.,0.,0.],[1.,0.,0.],[0.,1.,0.]][v % 3];
            binary.extend(xyz.into_iter().flat_map(f32::to_le_bytes));
        }
        for v in 0..triangles * 3 {
            indices.extend_from_slice(&((v % (count / 3 * 3)) as u32).to_le_bytes());
        }
    }
    binary.append(&mut indices);
    // 各轨道输出独立，只有两种长度的时间轴共享。逐通道整除分配，余数不会被截掉。
    let time = accessors.len();
    let times = binary.len();
    for n in [KEYS / CHANNELS, KEYS.div_ceil(CHANNELS)] {
        accessors.push(json!({"bufferView":2,"componentType":5126,"type":"SCALAR","count":n,"min":[0],"max":[n-1]}));
    }
    for i in 0..KEYS.div_ceil(CHANNELS) { binary.extend_from_slice(&(i as f32).to_le_bytes()); }
    let output = binary.len();
    let mut nodes = vec![json!({}); CHANNELS];
    nodes[0]["mesh"] = json!(0);
    let mut channels = vec![];
    let mut samplers = vec![];
    for i in 0..CHANNELS {
        let start = KEYS * i / CHANNELS;
        let n = KEYS * (i + 1) / CHANNELS - start;
        channels.push(json!({"sampler":i,"target":{"node":i,"path":"translation"}}));
        samplers.push(json!({"input":time + n - KEYS / CHANNELS,"output":accessors.len()}));
        accessors.push(json!({"bufferView":3,"byteOffset":start*12,"componentType":5126,"type":"VEC3","count":n}));
    }
    // 零位移与其余保留的二进制库内容一起写入。清理四张表不应压缩或改写 BIN。
    binary.resize(BIN, 0);
    let roots: Vec<_> = (0..CHANNELS).collect();
    let mut json = json!({
        "asset":{"version":"2.0","copyright":""}, "scenes":[{"nodes":roots}], "nodes":nodes,
        "meshes":[{"primitives":primitives}], "materials":[{"name":"移除"},{"name":"保留"}],
        "animations":[{"channels":channels,"samplers":samplers}],
        "accessors":accessors, "buffers":[{"byteLength":BIN}],
        "bufferViews":[{"buffer":0,"byteLength":VERTICES*12,"byteStride":12,"target":34962},
            {"buffer":0,"byteOffset":VERTICES*12,"byteLength":TRIANGLES*12,"target":34963},
            {"buffer":0,"byteOffset":times,"byteLength":output-times},
            {"buffer":0,"byteOffset":output,"byteLength":KEYS*12}]
    });
    let remaining = JSON.checked_sub(serde_json::to_vec(&json).unwrap().len()).unwrap();
    json["asset"]["copyright"] = Value::String("x".repeat(remaining));
    let chunks = [JSON_CHUNK, BIN_CHUNK].map(|kind| Chunk { kind, bytes: Arc::from([]) });
    encode_chunks(&chunks, &json, &binary).unwrap()
}

#[test]
#[ignore = "大文件与内存峰值需要独占测量，样本数不构成产品限制"]
fn cleanup_scale_preserves_all_channels_and_rewrites_every_primitive() {
    let bytes = sample();
    assert_eq!(bytes.len(), SIZE);
    let begin = Instant::now();
    let original = AnimationDocument::from_glb_bytes(Path::new("规模清理.glb"), bytes).unwrap();
    let loaded = Instant::now();
    let preview = original.preview_unused_resources(None, &AtomicBool::new(false)).unwrap();
    let ready = Instant::now();
    assert_eq!(preview.removed.len(), 1);
    let candidate = preview.candidate.unwrap();
    let encoded = candidate.encode().unwrap();
    eprintln!("读取 {:?}，预览 {:?}，编码 {:?}，输出 {} 字节", loaded - begin, ready - loaded, ready.elapsed(), encoded.len());
    assert_eq!(candidate.clips[0].channels.len(), CHANNELS);
    assert_eq!(candidate.clips[0].channels.iter().map(|c| c.keys.len()).sum::<usize>(), KEYS);
    assert!(candidate.source_structure().binary == original.source_structure().binary);
    let primitives = candidate.source_structure().json()["meshes"][0]["primitives"].as_array().unwrap();
    assert_eq!(primitives.len(), PRIMITIVES);
    assert!(primitives.iter().all(|p| p["material"] == 0));
    assert_eq!(original.material_count(), 2);
}
