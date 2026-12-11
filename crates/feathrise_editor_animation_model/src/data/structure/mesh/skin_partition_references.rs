//! 核对外部扩展没有借用将被重新分片的节点或资源，不能只信任自身摘要。

use super::{GlbSkinParts, active, index_value, list};
use serde_json::Value;
use std::{collections::BTreeSet, sync::atomic::AtomicBool};

fn known_extension(name: &str) -> bool {
    // 这些扩展的标准字段只引用材质、纹理、图像、灯光或缓冲；另外三种在下方核验。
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

fn check_extensions(json: &Value, cancel: &AtomicBool) -> Result<(), String> {
    let mut stack = vec![json];
    let mut visited = 0usize;
    while let Some(value) = stack.pop() {
        visited = visited.wrapping_add(1);
        if visited % 256 == 0 { active(cancel)?; }
        match value {
            Value::Object(fields) => for (key, child) in fields {
                if key == "extras" { continue; } // extras 不属于 glTF 扩展声明。
                if key == "extensions" {
                    let extensions = child.as_object().ok_or("GLB 扩展表无效")?;
                    for (name, extension) in extensions {
                        if !known_extension(name) {
                            return Err(format!("无法确认扩展 {name} 是否引用了派生片，保留标准节点"));
                        }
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
    active(cancel)
}

fn part_pointer(pointer: &str, meshes: &BTreeSet<usize>, skins: &BTreeSet<usize>) -> bool {
    let Some(path) = pointer.strip_prefix('/') else { return false; };
    let mut segments = path.split('/');
    let Some(kind) = segments.next() else { return false; };
    let Some(index) = segments.next().and_then(|part| part.parse::<usize>().ok()) else { return false; };
    match kind {
        "meshes" => meshes.contains(&index),
        "skins" => skins.contains(&index),
        _ => false,
    }
}

/// extras 可用任意编码引用节点、网格或缓冲，不能仅识别数字和 JSON 指针。
pub(super) fn opaque_extras(json: &Value, cancel: &AtomicBool) -> Result<Option<String>, String> {
    #[derive(Clone, Copy)]
    enum Location { Root, Node, Other }

    let mut stack = vec![(json, Location::Root)];
    let mut visited = 0usize;
    while let Some((value, location)) = stack.pop() {
        visited = visited.wrapping_add(1);
        if visited % 256 == 0 { active(cancel)?; }
        match value {
            Value::Object(fields) => for (index, (key, child)) in fields.iter().enumerate() {
                if index % 256 == 0 { active(cancel)?; }
                if key == "extras" {
                    if let Some(field) = opaque_extra_field(child, matches!(location, Location::Node)) {
                        return Ok(Some(field.to_owned()));
                    }
                } else if matches!(location, Location::Root) && key == "nodes" {
                    for (index, node) in child.as_array().ok_or("GLB 节点表无效")?.iter().enumerate() {
                        if index % 256 == 0 { active(cancel)?; }
                        stack.try_reserve(1).map_err(|_| "无法分配附加数据引用检查空间")?;
                        stack.push((node, Location::Node));
                    }
                } else if matches!(child, Value::Object(_) | Value::Array(_)) {
                    stack.try_reserve(1).map_err(|_| "无法分配附加数据引用检查空间")?;
                    stack.push((child, Location::Other));
                }
            },
            Value::Array(items) => for (index, child) in items.iter().enumerate() {
                if index % 256 == 0 { active(cancel)?; }
                if matches!(child, Value::Object(_) | Value::Array(_)) {
                    stack.try_reserve(1).map_err(|_| "无法分配附加数据引用检查空间")?;
                    stack.push((child, Location::Other));
                }
            },
            _ => {}
        }
    }
    active(cancel)?;
    Ok(None)
}

fn opaque_extra_field(extras: &Value, node: bool) -> Option<&str> {
    match extras {
        Value::Null => None,
        Value::Array(items) if items.is_empty() => None,
        Value::Object(fields) if fields.is_empty() => None,
        Value::Object(fields) if node => fields.iter().find_map(|(key, value)| {
            // 只放行已知语义和类型的场景标记；同名字段位于其他资源时不作此假设。
            let safe = match key.as_str() {
                "feathrise_id" | "feathrise_scene_id" | "feathrise_geometry_hash" => value.is_string(),
                "feathrise_scene_version" => value.as_u64().is_some(),
                "feathrise_folder" => value.is_boolean(),
                _ => false,
            };
            (!safe).then_some(key.as_str())
        }),
        Value::Object(fields) => fields.keys().next().map(String::as_str),
        _ => Some("extras"),
    }
}

pub(super) fn check_external_references(json: &Value, parts: &GlbSkinParts<'_>,
    cancel: &AtomicBool) -> Result<(), String> {
    check_extensions(json, cancel)?;
    for (index, node) in list(json, "nodes")?.iter().enumerate() {
        if index % 256 == 0 { active(cancel)?; }
        if let Some(lod) = node.pointer("/extensions/MSFT_lod") {
            for target in list(lod, "ids")? {
                if parts.generated_nodes.contains(&index_value(target)?) {
                    return Err("外部 LOD 引用了派生分片节点".into());
                }
            }
        }
    }
    let meshes = parts.nodes.values().flat_map(|author| author.parts.iter().map(|part| part.mesh))
        .collect::<BTreeSet<_>>();
    let skins = parts.nodes.values().flat_map(|author| author.parts.iter().map(|part| part.skin))
        .collect::<BTreeSet<_>>();
    for animation in list(json, "animations")? {
        active(cancel)?;
        for channel in list(animation, "channels")? {
            if channel.pointer("/target/extensions/KHR_animation_pointer/pointer")
                .and_then(Value::as_str).is_some_and(|path| part_pointer(path, &meshes, &skins)) {
                return Err("外部动画指针引用了派生分片资源".into());
            }
        }
    }
    if let Some(interactivity) = json.pointer("/extensions/KHR_interactivity") {
        for graph in list(interactivity, "graphs")? {
            active(cancel)?;
            if list(graph, "declarations")?.iter().any(|declaration| declaration.get("extension").is_some()) {
                return Err("交互图含无法核验节点归属的扩展操作".into());
            }
            for node in list(graph, "nodes")? {
                if let Some(pointer) = node.pointer("/configuration/pointer/value") {
                    let [pointer] = pointer.as_array().ok_or("交互图指针配置无效")?.as_slice() else {
                        return Err("交互图指针配置无效".into());
                    };
                    let path = pointer.as_str().ok_or("交互图指针配置无效")?;
                    // 节点可由运行时参数或父子关系间接访问；图中涉及节点表时保守保留标准视图。
                    if ["/nodes", "/meshes", "/skins", "/accessors", "/bufferViews", "/buffers"]
                        .iter().any(|prefix| path.strip_prefix(*prefix).is_some_and(|rest|
                            rest.is_empty() || rest.starts_with('/') || rest.starts_with('.'))) {
                        return Err("交互图可能访问被重新分片的节点或资源".into());
                    }
                }
            }
        }
    }
    Ok(())
}
