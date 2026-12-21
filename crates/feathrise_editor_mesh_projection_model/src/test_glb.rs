//! 场景与文件共用的最小模型文档和 GLB 字节夹具。

use feathrise_editor_animation_model::data::AnimationDocument;
use std::sync::Arc;

pub fn document() -> Arc<AnimationDocument> {
    let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../feathrise_editor_animation/tests/fixtures/animation_preview/skinned_rig.glb");
    Arc::new(AnimationDocument::load(&path).unwrap())
}

pub fn glb(value: serde_json::Value) -> Vec<u8> {
    let mut json = serde_json::to_vec(&value).unwrap();
    json.resize(json.len().next_multiple_of(4), b' ');
    let mut bytes = Vec::new();
    bytes.extend_from_slice(b"glTF");
    bytes.extend_from_slice(&2_u32.to_le_bytes());
    bytes.extend_from_slice(&(20_u32 + json.len() as u32).to_le_bytes());
    bytes.extend_from_slice(&(json.len() as u32).to_le_bytes());
    bytes.extend_from_slice(b"JSON");
    bytes.extend_from_slice(&json);
    bytes
}
