//! 压缩视图与未压缩回退必须指向相同字节，才能无损地改写其中的访问器。

use super::{GlbStructure, index_field, index_value, object_at};
use serde_json::Value;

pub(super) fn verify_fallback(glb: &GlbStructure, view: &Value, fallback: &[u8]) -> Result<(), String> {
    let ext = view.pointer("/extensions/EXT_meshopt_compression");
    let khr = view.pointer("/extensions/KHR_meshopt_compression");
    let (name, extension) = match (ext, khr) {
        (None, None) => return Ok(()),
        (Some(_), Some(_)) => return Err("同一缓冲视图不能同时使用两种 meshopt 扩展".into()),
        (Some(extension), None) => ("EXT_meshopt_compression", extension),
        (None, Some(extension)) => ("KHR_meshopt_compression", extension),
    };
    if let Some(required) = glb.json.get("extensionsRequired") {
        let required = required.as_array().ok_or("必需扩展列表无效")?;
        if required.iter().any(|item| item.as_str().is_none()) {
            return Err("必需扩展列表无效".into());
        }
        if required.iter().any(|item| item.as_str() == Some(name)) {
            return Err(format!("{name} 是必需扩展，不能把回退数据当作原始几何"));
        }
    }
    if cfg!(target_endian = "big") {
        return Err("当前平台暂不能校验 meshopt 回退字节序".into());
    }
    let count = index_field(extension, "count")?;
    let stride = index_field(extension, "byteStride")?;
    if count == 0 || count.checked_mul(stride) != Some(fallback.len()) {
        return Err("meshopt 回退缓冲长度与压缩布局不一致".into());
    }
    if name == "EXT_meshopt_compression" && view.get("byteStride")
        .map(index_value).transpose()?.is_some_and(|value| value != stride)
    {
        return Err("meshopt 回退缓冲步长不一致".into());
    }
    let mode = extension.get("mode").and_then(Value::as_str).ok_or("meshopt 压缩模式无效")?;
    let filter = extension.get("filter").map(|value| value.as_str().ok_or("meshopt 滤波模式无效"))
        .transpose()?.unwrap_or("NONE");
    let valid_layout = match mode {
        "ATTRIBUTES" => (4..=256).contains(&stride) && stride % 4 == 0,
        "TRIANGLES" => matches!(stride, 2 | 4) && count % 3 == 0 && filter == "NONE",
        "INDICES" => matches!(stride, 2 | 4) && filter == "NONE",
        _ => false,
    };
    let valid_filter = match filter {
        "NONE" => true,
        "OCTAHEDRAL" => matches!(stride, 4 | 8),
        "QUATERNION" => stride == 8,
        "EXPONENTIAL" => stride % 4 == 0,
        "COLOR" => name == "KHR_meshopt_compression" && matches!(stride, 4 | 8),
        _ => false,
    };
    if !valid_layout || !valid_filter {
        return Err("meshopt 压缩模式、滤波或步长无效".into());
    }
    let buffer_index = index_field(extension, "buffer")?;
    let buffer = glb.buffer(buffer_index)?;
    let offset = extension.get("byteOffset").map(index_value).transpose()?.unwrap_or(0);
    let length = index_field(extension, "byteLength")?;
    let end = offset.checked_add(length).ok_or("meshopt 压缩数据偏移溢出")?;
    let declared = index_field(object_at(&glb.json, "buffers", buffer_index)?, "byteLength")?;
    if length == 0 || end > declared || end > buffer.len() {
        return Err("meshopt 压缩数据超出缓冲边界".into());
    }
    let compressed = &buffer[offset..end];
    let words = fallback.len().checked_add(7).ok_or("meshopt 回退长度溢出")? / 8;
    let mut decoded = Vec::<u64>::new();
    decoded.try_reserve_exact(words).map_err(|_| "无法为 meshopt 回退校验分配缓冲")?;
    decoded.resize(words, 0);
    let target = decoded.as_mut_ptr().cast();
    // SAFETY：输出缓冲经 u64 对齐且容量不少于 count * stride；上述检查保证
    // meshoptimizer 的各模式和滤波步长符合其约束，压缩数据也位于有效切片内。
    // 解码器支持不可信输入并以返回值报告损坏，不会写入声明范围之外。
    let status = unsafe {
        let status = match mode {
            "ATTRIBUTES" => ::meshopt::ffi::meshopt_decodeVertexBuffer(target, count, stride, compressed.as_ptr(), compressed.len()),
            "TRIANGLES" => ::meshopt::ffi::meshopt_decodeIndexBuffer(target, count, stride, compressed.as_ptr(), compressed.len()),
            "INDICES" => ::meshopt::ffi::meshopt_decodeIndexSequence(target, count, stride, compressed.as_ptr(), compressed.len()),
            _ => unreachable!(),
        };
        if status == 0 {
            match filter {
                "OCTAHEDRAL" => ::meshopt::ffi::meshopt_decodeFilterOct(target, count, stride),
                "QUATERNION" => ::meshopt::ffi::meshopt_decodeFilterQuat(target, count, stride),
                "EXPONENTIAL" => ::meshopt::ffi::meshopt_decodeFilterExp(target, count, stride),
                "COLOR" => ::meshopt::ffi::meshopt_decodeFilterColor(target, count, stride),
                _ => (),
            }
        }
        status
    };
    if status != 0 { return Err("meshopt 压缩数据无法解码".into()); }
    // SAFETY：decoded 在此作用域内存活，u64 无填充；前面已按字节长度向上分配。
    let decoded = unsafe { std::slice::from_raw_parts(decoded.as_ptr().cast::<u8>(), fallback.len()) };
    if decoded != fallback {
        return Err("meshopt 压缩结果与回退数据不同，无法无损编辑".into());
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::data::structure::mesh::{
        PrimitivePositionEdit, PrimitiveTopologyEdit, VertexSource,
        position::tests::fixture,
    };
    use bevy::math::Vec3;
    use serde_json::json;
    use std::sync::Arc;

    fn attach(glb: &mut GlbStructure, view: usize, name: &str, mode: &str, stride: usize, count: usize, compressed: &[u8]) {
        let offset = glb.binary.len();
        let mut binary = glb.binary.to_vec();
        binary.extend_from_slice(compressed);
        glb.binary = binary.into();
        glb.json["buffers"][0]["byteLength"] = json!(glb.binary.len());
        glb.json["extensionsUsed"] = json!([name]);
        glb.json["bufferViews"][view]["extensions"][name] = json!({
            "buffer":0,"byteOffset":offset,"byteLength":compressed.len(),
            "byteStride":stride,"count":count,"mode":mode
        });
    }

    fn compressed_positions(name: &str) -> GlbStructure {
        let mut glb = fixture();
        let vertices = glb.binary[..48].chunks_exact(12)
            .map(|chunk| <[u8; 12]>::try_from(chunk).unwrap()).collect::<Vec<_>>();
        let compressed = ::meshopt::encode_vertex_buffer(&vertices).unwrap();
        attach(&mut glb, 0, name, "ATTRIBUTES", 12, 4, &compressed);
        glb
    }

    #[test]
    fn meshopt_optional_fallback_supports_position_and_topology_without_rewriting_source() {
        for name in ["EXT_meshopt_compression", "KHR_meshopt_compression"] {
            let mut position = compressed_positions(name);
            let source = position.binary.to_vec();
            let original_mesh = position.json["meshes"][0].clone();
            let original_view = position.json["bufferViews"][0].clone();
            let (old, indices) = position.primitive_geometry(0, 0).unwrap();
            let shifted = old.iter().map(|point| *point + Vec3::Y).collect::<Vec<_>>();
            assert!(position.replace_mesh_positions(0, 0, &[PrimitivePositionEdit {
                primitive: 0, expected_positions: &old, expected_indices: &indices, positions: &shifted,
            }]).unwrap());
            let reopened = GlbStructure::from_bytes(&position.encode().unwrap()).unwrap();
            assert_eq!(reopened.primitive_geometry(0, 0).unwrap().0, shifted);
            assert_eq!(reopened.primitive_geometry(1, 0).unwrap().0, old);
            assert_eq!(reopened.json["meshes"][0], original_mesh);
            assert_eq!(reopened.json["bufferViews"][0], original_view);
            assert!(reopened.binary.starts_with(&source));
            let accessor = reopened.json["meshes"][1]["primitives"][0]["attributes"]["POSITION"].as_u64().unwrap() as usize;
            let view = reopened.json["accessors"][accessor]["bufferView"].as_u64().unwrap() as usize;
            assert!(reopened.json["bufferViews"][view].get("extensions").is_none());

            let mut topology = compressed_positions(name);
            let (old, indices) = topology.primitive_geometry(0, 0).unwrap();
            let vertices = [VertexSource::Original(0), VertexSource::Original(1), VertexSource::Original(2),
                VertexSource::Original(3), VertexSource::Interpolated(vec![(0, 0.5), (1, 0.5)])];
            let mut next = old.clone();
            next.push((old[0] + old[1]) * 0.5);
            let next_indices = [0, 4, 2, 4, 1, 2];
            assert!(topology.replace_mesh_topology(0, 0, &[PrimitiveTopologyEdit {
                primitive: 0, expected_positions: &old, expected_indices: &indices,
                vertices: &vertices, positions: &next, indices: &next_indices,
            }]).unwrap());
            let reopened = GlbStructure::from_bytes(&topology.encode().unwrap()).unwrap();
            assert_eq!(reopened.primitive_geometry(0, 0).unwrap(), (next, next_indices.to_vec()));
            assert_eq!(reopened.primitive_geometry(1, 0).unwrap(), (old, indices));
            assert_eq!(reopened.json["bufferViews"][0], original_view);
            assert!(reopened.binary.starts_with(&source));
            bevy::gltf::gltf::Gltf::from_slice(&topology.encode().unwrap()).unwrap();
        }
    }

    #[test]
    fn meshopt_checks_real_index_modes_and_rejects_required_or_different_fallback() {
        for mode in ["TRIANGLES", "INDICES"] {
            let indices = [0_u32, 1, 2];
            let compressed = if mode == "TRIANGLES" {
                ::meshopt::encode_index_buffer(&indices, 4).unwrap()
            } else {
                // SAFETY：输出大小由库计算，indices 和输出切片在调用期间均有效。
                unsafe {
                    let capacity = ::meshopt::ffi::meshopt_encodeIndexSequenceBound(indices.len(), 4);
                    let mut bytes = vec![0; capacity];
                    let length = ::meshopt::ffi::meshopt_encodeIndexSequence(bytes.as_mut_ptr(), bytes.len(), indices.as_ptr(), indices.len());
                    assert!(length > 0);
                    bytes.truncate(length);
                    bytes
                }
            };
            let mut glb = fixture();
            attach(&mut glb, 8, "EXT_meshopt_compression", mode, 2, 3, &compressed);
            assert_eq!(glb.primitive_geometry(0, 0).unwrap().1, indices);
        }
        for name in ["EXT_meshopt_compression", "KHR_meshopt_compression"] {
            let mut required = compressed_positions(name);
            required.json["extensionsRequired"] = json!([name]);
            assert!(required.primitive_geometry(0, 0).unwrap_err().contains("必需扩展"));

            let mut changed = compressed_positions(name);
            Arc::make_mut(&mut changed.binary)[0] ^= 1;
            let before = changed.encode().unwrap();
            assert!(changed.primitive_geometry(0, 0).unwrap_err().contains("回退数据不同"));
            assert_eq!(changed.encode().unwrap(), before);

            let mut malformed = compressed_positions(name);
            malformed.json["bufferViews"][0]["extensions"][name]["byteStride"] = json!(8);
            assert!(malformed.primitive_geometry(0, 0).unwrap_err().contains("长度"));

            let mut filtered = compressed_positions(name);
            filtered.json["bufferViews"][0]["extensions"][name]["filter"] = json!("EXPONENTIAL");
            assert!(filtered.primitive_geometry(0, 0).unwrap_err().contains("回退数据不同"));
        }
    }
}
