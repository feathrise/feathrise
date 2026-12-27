//! 重排资源编号前核对普通字段。扩展和 extras 各自有专用的引用检查。

use super::{Value, resource_pointer};

/// 只允许已知的索引、结构和数值。额外说明文字不含资源指针时可原样保留。
pub(super) fn check(kind: &str, value: &Value) -> Result<(), String> {
    let known: &[&str] = match kind {
        "scenes" => &["nodes"],
        "nodes" => &["camera", "children", "skin", "matrix", "mesh", "rotation", "scale", "translation", "weights"],
        "meshes" => &["primitives", "weights"],
        "primitives" => &["attributes", "indices", "material", "mode", "targets"],
        "skins" => &["inverseBindMatrices", "skeleton", "joints"],
        "animations" => &["channels", "samplers"],
        "channels" => &["sampler", "target"],
        "target" => &["node", "path"],
        "animationSamplers" => &["input", "interpolation", "output"],
        "materials" => &["pbrMetallicRoughness", "normalTexture", "occlusionTexture", "emissiveTexture",
            "emissiveFactor", "alphaMode", "alphaCutoff", "doubleSided"],
        "pbrMetallicRoughness" => &["baseColorFactor", "baseColorTexture", "metallicFactor",
            "roughnessFactor", "metallicRoughnessTexture"],
        "textureInfo" => &["index", "texCoord", "scale", "strength"],
        "KHR_texture_transform" => &["offset", "rotation", "scale", "texCoord"],
        "KHR_animation_pointer" => &["pointer"],
        "KHR_materials_variants" => &["mappings", "variants"],
        "mappings" => &["material", "variants"],
        "KHR_texture_basisu" | "EXT_texture_webp" => &["source"],
        "textures" => &["sampler", "source"],
        "images" => &["uri", "mimeType", "bufferView"],
        "samplers" => &["magFilter", "minFilter", "wrapS", "wrapT"],
        "accessors" => &["bufferView", "byteOffset", "componentType", "normalized", "count", "type", "max", "min", "sparse"],
        "bufferViews" => &["buffer", "byteOffset", "byteLength", "byteStride", "target"],
        "buffers" => &["uri", "byteLength"],
        "sparse" => &["count", "indices", "values"],
        "indices" => &["bufferView", "byteOffset", "componentType"],
        "values" => &["bufferView", "byteOffset"],
        "perspective" => &["aspectRatio", "yfov", "zfar", "znear"],
        "orthographic" => &["xmag", "ymag", "zfar", "znear"],
        "cameras" => &["orthographic", "perspective", "type"],
        _ => return Ok(()),
    };
    let Some(fields) = value.as_object() else { return Ok(()); };
    for (key, field) in fields {
        if matches!(key.as_str(), "extras" | "extensions") || known.contains(&key.as_str())
            || field.is_null() || field.is_boolean() || field.is_string() && (key == "name" || !resource_pointer(field))
        {
            continue;
        }
        return Err(format!("无法核对 {kind}/{key} 的私有资源引用"));
    }
    Ok(())
}
