//! GLB 权重编码。原二进制整段保留，只重指向有修改的图元的权重和关节索引。

use super::{asset::Document, influences::checked};
use crate::files::active;
use feathrise_editor_glb_model::weights::VertexWeights;
use serde_json::{Value, json};
use std::{
    io::Write,
    sync::{Arc, atomic::AtomicBool},
};

struct Encoded {
    json: Vec<u8>,
    weights: Vec<u8>,
}

/// GLB 文件头和块长度都是 u32；超过格式表示范围时必须报错，不能截断成另一份文件。
fn lengths(json: usize, binary: usize, weights: usize, trailing: usize) -> Result<(u32, u32, u32), String> {
    let binary = binary.checked_add(weights).ok_or("GLB 二进制块长度溢出")?;
    let total = 28_usize.checked_add(json).and_then(|size| size.checked_add(binary))
        .and_then(|size| size.checked_add(trailing)).ok_or("GLB 文件长度溢出")?;
    Ok((u32::try_from(total).map_err(|_| "GLB 文件超过格式可表示长度")?,
        u32::try_from(json).map_err(|_| "GLB JSON 块超过格式可表示长度")?,
        u32::try_from(binary).map_err(|_| "GLB 二进制块超过格式可表示长度")?))
}

fn append(array: &mut Value, value: Value) -> Result<usize, String> {
    let list = array.as_array_mut().ok_or("GLB 缺少标准访问器列表")?;
    let index = list.len();
    list.push(value);
    Ok(index)
}

fn encode(
    doc: &Document,
    draft: &[Arc<[VertexWeights]>],
    cancel: &AtomicBool,
) -> Result<Encoded, String> {
    if draft.len() != doc.surfaces.len() {
        return Err("草稿与蒙皮图元数量不一致".into());
    }
    let mut json = doc.json.clone();
    let mut weights = Vec::new();
    for (surface, draft) in doc.surfaces.iter().zip(draft) {
        if Arc::ptr_eq(&surface.info.original, draft) {
            continue;
        }
        active(cancel)?;
        if draft.len() != surface.info.original.len() {
            return Err("草稿顶点数改变，无法另存权重".into());
        }
        let offset = doc.binary.len().checked_add(weights.len()).ok_or("GLB 权重偏移溢出")?;
        let byte_length = draft.len().checked_mul(24).ok_or("GLB 权重长度溢出")?;
        let view = append(
            &mut json["bufferViews"],
            json!({
                "buffer": 0, "byteOffset": offset, "byteLength": byte_length,
                "byteStride": 24, "target": 34962
            }),
        )?;
        let joints = append(
            &mut json["accessors"],
            json!({
                "bufferView": view, "componentType": 5123, "count": draft.len(), "type": "VEC4"
            }),
        )?;
        let influence = append(
            &mut json["accessors"],
            json!({
                "bufferView": view, "byteOffset": 8, "componentType": 5126,
                "count": draft.len(), "type": "VEC4"
            }),
        )?;
        for block in draft.chunks(4096) {
            active(cancel)?;
            for row in block {
                let sum: f32 = row.weights.iter().sum();
                if checked(row.joints, row.weights, surface.info.skin.joints.len()).is_none()
                    || (sum - 1.0).abs() > 1e-4
                {
                    return Err("草稿含无效关节或非归一化权重".into());
                }
                for joint in row.joints {
                    weights.extend(joint.to_le_bytes());
                }
                for weight in row.weights {
                    weights.extend(weight.to_le_bytes());
                }
            }
        }
        let attributes = &mut json["meshes"][surface.info.mesh]["primitives"]
            [surface.info.primitive]["attributes"];
        attributes["JOINTS_0"] = json!(joints);
        attributes["WEIGHTS_0"] = json!(influence);
    }
    if weights.is_empty() {
        return Err("当前模型没有待保存的权重修改".into());
    }
    let binary_length = doc.binary.len().checked_add(weights.len()).ok_or("GLB 二进制块长度溢出")?;
    json["buffers"][0]["byteLength"] = json!(binary_length);
    let mut json = serde_json::to_vec(&json).map_err(|error| error.to_string())?;
    let padded = json.len().checked_add(3).ok_or("GLB JSON 块长度溢出")? & !3;
    json.resize(padded, b' ');
    lengths(json.len(), doc.binary.len(), weights.len(), doc.source.len() - doc.binary.end)?;
    Ok(Encoded { json, weights })
}

/// 编码保留未修改的二进制与尾随块，文件保存由作者文档事务负责。
fn write_to(doc: &Document, encoded: &Encoded, writer: &mut impl Write, cancel: &AtomicBool) -> Result<(), String> {
    let binary = &doc.source[doc.binary.clone()];
    let trailing = &doc.source[doc.binary.end..];
    let (size, json_size, binary_size) = lengths(encoded.json.len(), binary.len(), encoded.weights.len(), trailing.len())?;
    for bytes in [
        b"glTF".as_slice(),
        &2_u32.to_le_bytes(),
        &size.to_le_bytes(),
        &json_size.to_le_bytes(),
        b"JSON",
        &encoded.json,
        &binary_size.to_le_bytes(),
        b"BIN\0",
        binary,
        &encoded.weights,
        trailing,
    ] {
        for chunk in bytes.chunks(64 * 1024) {
            active(cancel)?;
            writer
                .write_all(chunk)
                .map_err(|error| format!("写入权重 GLB 失败：{error}"))?;
        }
    }
    Ok(())
}

pub(super) fn encode_bytes(doc: &Document, draft: &[Arc<[VertexWeights]>], cancel: &AtomicBool) -> Result<Arc<Vec<u8>>, String> {
    let encoded = encode(doc, draft, cancel)?;
    let (size, _, _) = lengths(encoded.json.len(), doc.binary.len(), encoded.weights.len(), doc.source.len() - doc.binary.end)?;
    let mut bytes = Vec::with_capacity(size as usize);
    write_to(doc, &encoded, &mut bytes, cancel)?;
    Ok(Arc::new(bytes))
}

#[cfg(test)]
mod tests {
    use super::*;
    use super::super::asset::decode;
    use std::sync::atomic::AtomicBool;

    fn fixture(extra_influences: bool, morph: bool) -> Arc<Vec<u8>> {
        let mut bin = Vec::new();
        for position in [[0.0_f32, 0.0, 0.0], [1.0, 0.0, 0.0], [0.0, 1.0, 0.0]] {
            for value in position { bin.extend(value.to_le_bytes()); }
        }
        for index in [0_u16, 1, 2, 0] { bin.extend(index.to_le_bytes()); }
        for _ in 0..3 { for index in [0_u16, 1, 0, 0] { bin.extend(index.to_le_bytes()); } }
        for _ in 0..3 { for value in [1.0_f32, 0.0, 0.0, 0.0] { bin.extend(value.to_le_bytes()); } }
        let mut primitive = json!({"attributes": {"POSITION": 0, "JOINTS_0": 2, "WEIGHTS_0": 3}, "indices": 1});
        if extra_influences {
            primitive["attributes"]["JOINTS_1"] = json!(2);
            primitive["attributes"]["WEIGHTS_1"] = json!(3);
        }
        if morph { primitive["targets"] = json!([{"POSITION": 0}]); }
        let json = json!({
            "asset": {"version": "2.0"}, "scene": 0,
            "scenes": [{"nodes": [0, 1, 2]}],
            "nodes": [{"mesh": 0, "skin": 0, "extras": {"author": "preserved"}}, {"name": "left"}, {"name": "right"}],
            "skins": [{"joints": [1, 2]}], "meshes": [{"primitives": [primitive]}],
            "buffers": [{"byteLength": bin.len()}],
            "bufferViews": [
                {"buffer": 0, "byteOffset": 0, "byteLength": 36},
                {"buffer": 0, "byteOffset": 36, "byteLength": 6},
                {"buffer": 0, "byteOffset": 44, "byteLength": 24},
                {"buffer": 0, "byteOffset": 68, "byteLength": 48}
            ],
            "accessors": [
                {"bufferView": 0, "componentType": 5126, "count": 3, "type": "VEC3", "min": [0,0,0], "max": [1,1,0]},
                {"bufferView": 1, "componentType": 5123, "count": 3, "type": "SCALAR"},
                {"bufferView": 2, "componentType": 5123, "count": 3, "type": "VEC4"},
                {"bufferView": 3, "componentType": 5126, "count": 3, "type": "VEC4"}
            ]
        });
        let mut json = serde_json::to_vec(&json).unwrap();
        json.resize(json.len().next_multiple_of(4), b' ');
        let mut bytes = Vec::new();
        bytes.extend(b"glTF"); bytes.extend(2_u32.to_le_bytes());
        bytes.extend(((28 + json.len() + bin.len()) as u32).to_le_bytes());
        bytes.extend((json.len() as u32).to_le_bytes()); bytes.extend(b"JSON"); bytes.extend(json);
        bytes.extend((bin.len() as u32).to_le_bytes()); bytes.extend(b"BIN\0"); bytes.extend(bin);
        Arc::new(bytes)
    }

    #[test]
    fn scene_snapshot_round_trips_weights_and_preserves_source_metadata() {
        let cancel = AtomicBool::new(false);
        let bytes = fixture(false, false);
        let doc = decode(bytes.clone(), &cancel).unwrap();
        assert!(Arc::ptr_eq(&bytes, &doc.source));
        let mut edited = doc.surfaces[0].info.original.to_vec();
        edited[0].weights = [0.4, 0.6, 0.0, 0.0];
        let result = encode_bytes(&doc, &[edited.into()], &cancel).unwrap();
        let (json, _) = super::super::asset::chunks(&result).unwrap();
        let json: Value = serde_json::from_slice(&result[json]).unwrap();
        assert_eq!(json["nodes"][0]["extras"]["author"], "preserved");
        let decoded = decode(result, &cancel).unwrap();
        assert_eq!(decoded.surfaces[0].info.original[0].weights, [0.4, 0.6, 0.0, 0.0]);
        assert_eq!(decoded.surfaces[0].geometry().0[1], [1.0, 0.0, 0.0]);
    }

    #[test]
    fn unsupported_extra_influences_and_morphs_leave_source_untouched() {
        let cancel = AtomicBool::new(false);
        for (extra, morph, expected) in [(true, false, "骨骼影响"), (false, true, "形态键")] {
            let bytes = fixture(extra, morph);
            let original = bytes.clone();
            let error = decode(bytes, &cancel).err().unwrap();
            assert!(error.contains(expected), "{error}");
            assert_eq!(*original, *fixture(extra, morph));
        }
    }

    #[test]
    fn many_valid_nodes_and_surfaces_are_not_rejected_by_fixed_budgets() {
        let source = fixture(false, false);
        let (json_chunk, binary) = super::super::asset::chunks(&source).unwrap();
        let mut json: Value = serde_json::from_slice(&source[json_chunk]).unwrap();
        let primitive = json["meshes"][0]["primitives"][0].clone();
        json["meshes"][0]["primitives"] = Value::Array(vec![primitive; 129]);
        json["nodes"].as_array_mut().unwrap().extend((0..8192).map(|_| json!({})));
        let mut json = serde_json::to_vec(&json).unwrap();
        json.resize(json.len().next_multiple_of(4), b' ');
        let bin = &source[binary];
        let (size, json_size, binary_size) = lengths(json.len(), bin.len(), 0, 0).unwrap();
        let mut bytes = Vec::new();
        bytes.extend(b"glTF"); bytes.extend(2_u32.to_le_bytes()); bytes.extend(size.to_le_bytes());
        bytes.extend(json_size.to_le_bytes()); bytes.extend(b"JSON"); bytes.extend(json);
        bytes.extend(binary_size.to_le_bytes()); bytes.extend(b"BIN\0"); bytes.extend(bin);
        let doc = decode(Arc::new(bytes), &AtomicBool::new(false)).unwrap();
        assert_eq!(doc.surfaces.len(), 129);
    }

    #[test]
    fn glb_lengths_use_format_limits_without_truncating() {
        // 无须分配大块内存，直接核对以往的 16 MiB JSON 和 256 MiB 文件门槛已消失。
        assert!(lengths(16 * 1024 * 1024 + 4, 256 * 1024 * 1024, 0, 0).is_ok());
        assert!(lengths(u32::MAX as usize, 4, 0, 0).is_err());
        assert!(lengths(0, usize::MAX, 4, 0).is_err());
    }
}
