//! 材质槽隔离、跨文件导入和会话换代共用一份带纹理的源夹具。

use super::*;
use crate::data::{ContentItem, ContentKind, GlbStructure, MaterialSlot};
use std::sync::atomic::AtomicBool;

pub const ROOF: MaterialSlot = MaterialSlot { node: 0, primitive: 1 };
pub const TILE: ContentItem = ContentItem { kind: ContentKind::Material, id: 0 };

pub fn document(name: &str, json: Value, binary: &[u8]) -> AnimationDocument {
    let bytes = encode_chunks(&[Chunk { kind: JSON_CHUNK, bytes: Arc::default() }], &json, binary).unwrap();
    AnimationDocument::from_glb_bytes(Path::new(name), bytes).unwrap()
}

pub fn inn(local: bool) -> AnimationDocument {
    let mut primitive = json!({"attributes":{"POSITION":0,"TEXCOORD_0":1}});
    if local { primitive["material"] = json!(0); }
    let mut file = json!({
        "asset":{"version":"2.0"},"scene":0,"scenes":[{"nodes":[0,1]}],
        "nodes":[{"mesh":0,"name":"客栈"},{"mesh":0,"name":"分店"}],
        "meshes":[{"primitives":[primitive,primitive]}],
        "buffers":[{"byteLength":60}],"bufferViews":[{"buffer":0,"byteLength":36},{"buffer":0,"byteOffset":36,"byteLength":24}],
        "accessors":[{"bufferView":0,"componentType":5126,"count":3,"type":"VEC3","min":[0,0,0],"max":[1,1,0]},
                     {"bufferView":1,"componentType":5126,"count":3,"type":"VEC2"}]
    });
    if local { file["materials"] = json!([{"name":"青瓦"},{"name":"原墙面"}]); }
    let values = [0_f32,0.,0., 1.,0.,0., 0.,1.,0., 0.,0.,1.,0.,0.,1.];
    document("inn.glb", file, &values.into_iter().flat_map(f32::to_le_bytes).collect::<Vec<_>>())
}

pub fn library() -> GlbStructure {
    // 1×1 RGBA PNG，颜色与金粗纹理共用图像，采样器不同。
    const PNG: &[u8] = &[137,80,78,71,13,10,26,10,0,0,0,13,73,72,68,82,0,0,0,1,0,0,0,1,8,6,0,0,0,31,21,196,137,0,0,0,13,73,68,65,84,120,156,99,80,110,152,255,31,0,4,78,2,66,236,7,34,80,0,0,0,0,73,69,78,68,174,66,96,130];
    let doc = document("tiles.glb", json!({
        "asset":{"version":"2.0"},
        "buffers":[{"byteLength":PNG.len()}],"bufferViews":[{"buffer":0,"byteLength":PNG.len()}],
        "images":[{"mimeType":"image/png","bufferView":0}],
        "samplers":[{"magFilter":9728,"wrapS":10497},{"magFilter":9729,"wrapS":33071}],
        "textures":[{"source":0,"sampler":0},{"source":0,"sampler":1},{"source":0}],
        "materials":[{"name":"青瓦","doubleSided":true,"pbrMetallicRoughness":{
            "baseColorTexture":{"index":0},"metallicRoughnessTexture":{"index":1},
            "metallicFactor":0.21,"roughnessFactor":0.73
        }},{"name":"不应导入"}]
    }), PNG);
    doc.structure_snapshot().unwrap().as_ref().clone()
}

pub fn import(doc: &AnimationDocument, source: &GlbStructure, item: ContentItem, slot: MaterialSlot, cancel: bool)
    -> Result<AnimationDocument, String>
{
    doc.edit_structure(|target| target.import_material_slot(source, item, slot, Path::new("."), &AtomicBool::new(cancel)))
}
