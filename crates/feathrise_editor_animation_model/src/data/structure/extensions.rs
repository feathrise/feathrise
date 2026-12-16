//! 遍历文档实际使用的 glTF 扩展，不能仅信任 extensionsUsed 声明。

use serde_json::Value;

pub(super) fn known_extension(name: &str) -> bool {
    // 具体操作再核对这些扩展中与其目标有关的资源引用。
    matches!(name,
        "FEATHRISE_skin_partitions" | "KHR_animation_pointer" | "KHR_interactivity" | "MSFT_lod"
        | "KHR_lights_punctual" | "KHR_materials_variants" | "KHR_materials_unlit"
        | "KHR_materials_ior" | "KHR_materials_pbrSpecularGlossiness" | "KHR_materials_specular"
        | "KHR_materials_clearcoat" | "KHR_materials_transmission" | "KHR_materials_volume"
        | "KHR_materials_emissive_strength" | "KHR_materials_anisotropy" | "KHR_materials_iridescence"
        | "KHR_materials_sheen" | "KHR_materials_dispersion" | "KHR_materials_diffuse_transmission"
        | "KHR_texture_transform" | "KHR_texture_basisu" | "EXT_texture_webp" | "EXT_texture_avif"
        | "MSFT_texture_dds" | "KHR_mesh_quantization" | "KHR_draco_mesh_compression"
        | "EXT_meshopt_compression" | "KHR_meshopt_compression" | "EXT_mesh_gpu_instancing")
}

/// 清理节点和材质都要检查声明及实际扩展。分片摘要、交互图和 LOD 可能另存资源序号。
pub(super) fn check_cleanup_extensions(json: &Value) -> Result<(), String> {
    let check = |name: &str| {
        if !known_extension(name) || matches!(name, "FEATHRISE_skin_partitions" | "KHR_interactivity" | "MSFT_lod") {
            return Err(format!("无法核对扩展 {name} 的资源引用，已取消清理"));
        }
        Ok(())
    };
    for key in ["extensionsUsed", "extensionsRequired"] {
        for name in super::list(json, key)? {
            check(name.as_str().ok_or("GLB 扩展名无效")?)?;
        }
    }
    check_extensions(json, check, || Ok(()))
}

pub(super) fn check_extensions(
    json: &Value, check: impl Fn(&str) -> Result<(), String>, poll: impl Fn() -> Result<(), String>,
) -> Result<(), String> {
    let mut stack = vec![json];
    let mut visited = 0usize;
    while let Some(value) = stack.pop() {
        visited = visited.wrapping_add(1);
        if visited % 256 == 0 { poll()?; }
        match value {
            Value::Object(fields) => for (key, child) in fields {
                if key == "extras" { continue; } // extras 不属于 glTF 扩展声明。
                if key == "extensions" {
                    let extensions = child.as_object().ok_or("GLB 扩展表无效")?;
                    for (name, extension) in extensions {
                        check(name)?;
                        if name != "FEATHRISE_skin_partitions" {
                            stack.try_reserve(1).map_err(|_| "无法分配扩展引用检查空间")?;
                            stack.push(extension);
                        }
                    }
                } else if matches!(child, Value::Object(_) | Value::Array(_)) {
                    stack.try_reserve(1).map_err(|_| "无法分配扩展引用检查空间")?;
                    stack.push(child);
                }
            },
            Value::Array(items) => for child in items {
                if matches!(child, Value::Object(_) | Value::Array(_)) {
                    stack.try_reserve(1).map_err(|_| "无法分配扩展引用检查空间")?;
                    stack.push(child);
                }
            },
            _ => {}
        }
    }
    poll()
}
