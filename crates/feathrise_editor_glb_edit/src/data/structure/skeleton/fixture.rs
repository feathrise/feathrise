//! GLB 骨架往返和动画会话的锁定回归复用同一蒙皮与共享动作。

use super::*;
use crate::data::writer::append_accessor;
use std::path::Path;

pub fn source(weighted: bool, animated: bool) -> AnimationDocument {
    let mut doc = json!({
        "asset":{"version":"2.0"}, "scene":0,"scenes":[{"nodes":[0,3,4]}],
        "nodes":[{"name":"Root","children":[1]},
            {"name":"Arm","translation":[0.,1.,0.],"children":[2]},
            {"name":"Palm","translation":[1.,0.,0.]},{"name":"Body","mesh":0,"skin":0},{"name":"Other","mesh":0}],
        "meshes":[{"primitives":[{"attributes":{"POSITION":0,"JOINTS_0":1,"WEIGHTS_0":2}}]}],
        "skins":[{"skeleton":0,"joints":[0,1,2],"inverseBindMatrices":3}],
        "buffers":[{"byteLength":0}],
        "animations":[{"name":"Action",
            "samplers":[{"input":4,"output":5,"interpolation":"CUBICSPLINE"},{"input":4,"output":6}],
            "channels":[{"target":{"node":2,"path":"translation"},"sampler":0},
                {"target":{"node":2,"path":"rotation"},"sampler":1}]}]
    });
    let mut output = AppendBuffer::attributes(&doc, Arc::default()).unwrap();
    append_accessor(&mut doc, &mut output.bytes, &[0.,0.,0., 1.,0.,0., 0.,1.,0.], 3, false).unwrap();
    doc["accessors"][0]["min"] = json!([0.,0.,0.]);
    doc["accessors"][0]["max"] = json!([1.,1.,0.]);
    let mut bytes = Vec::new();
    for _ in 0..3 {
        bytes.extend([0u16,1,2,0].into_iter().flat_map(u16::to_le_bytes));
        let w = if weighted { 0.25f32 } else { 0. };
        bytes.extend([0.5-w, w, 0.5, 0.].into_iter().flat_map(f32::to_le_bytes));
    }
    weights::append_weight_set(&mut doc, &mut output, &bytes, 3, &AtomicBool::new(false)).unwrap();
    let matrices = [Mat4::IDENTITY, Mat4::from_translation(-Vec3::Y), Mat4::from_translation(-Vec3::X - Vec3::Y)];
    weights::append_inverses(&mut doc, &mut output, None, matrices.into_iter(), &AtomicBool::new(false)).unwrap();
    append_accessor(&mut doc, &mut output.bytes, &[0.,1.], 1, true).unwrap();
    append_accessor(&mut doc, &mut output.bytes, &[
        0.,0.,0., 1.,0.,0., 0.,1.,0., 0.,-1.,0., 1.,0.,1., 0.,0.,0.], 3, false).unwrap();
    append_accessor(&mut doc, &mut output.bytes, &[0.,0.,0.,1., 0.,0.,1.,0.], 4, false).unwrap();
    if animated {
        push(&mut doc["animations"][0], "channels", json!({"target":{"node":1,"path":"rotation"},"sampler":1}));
    }
    let (binary, _) = output.finish(&mut doc).unwrap();
    let bytes = encode_chunks(&[Chunk {kind: JSON_CHUNK, bytes: Arc::default()}], &doc, &binary).unwrap();
    load(bytes)
}

pub(super) fn load(bytes: Vec<u8>) -> AnimationDocument {
    bevy::gltf::gltf::Gltf::from_slice(&bytes).unwrap();
    AnimationDocument::from_glb_bytes(Path::new("skeleton.glb"), bytes).unwrap()
}
