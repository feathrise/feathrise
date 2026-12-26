//! 核对外部扩展没有借用将被重新分片的节点或资源，不能只信任自身摘要。

use super::{GlbSkinParts, GlbStructure, active, index_value, list};
use crate::data::bone_collections::KEY as BONE_COLLECTIONS;
use serde_json::Value;
use std::{collections::BTreeSet, sync::atomic::AtomicBool};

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

#[derive(Clone, Copy)]
enum Location { Root, Node, Other }

/// extras 可用任意编码引用节点、网格或缓冲，不能仅识别数字和 JSON 指针。
pub(super) fn opaque_extras(json: &Value, cancel: &AtomicBool) -> Result<Option<String>, String> {
    let mut stack = vec![(json, Location::Root)];
    let mut visited = 0usize;
    while let Some((value, location)) = stack.pop() {
        visited = visited.wrapping_add(1);
        if visited % 256 == 0 { active(cancel)?; }
        match value {
            Value::Object(fields) => for (index, (key, child)) in fields.iter().enumerate() {
                if index % 256 == 0 { active(cancel)?; }
                if key == "extras" {
                    if let Some(field) = opaque_extra_field(child, location, json) {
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

fn opaque_extra_field<'a>(extras: &'a Value, location: Location, json: &Value) -> Option<&'a str> {
    match extras {
        Value::Null => None,
        Value::Array(items) if items.is_empty() => None,
        Value::Object(fields) => fields.iter().find_map(|(key, value)| {
            // 上游已排除派生片兼作蒙皮关节或携带手工骨标记。仅有效顶层集合可证明只引用保留的关节。
            let safe = match (location, key.as_str()) {
                (Location::Root, BONE_COLLECTIONS) => GlbStructure::check_bone_collection_indices(json).is_ok(),
                (Location::Node, "feathrise_id" | "feathrise_scene_id" | "feathrise_geometry_hash") => value.is_string(),
                (Location::Node, "feathrise_scene_version") => value.as_u64().is_some(),
                (Location::Node, "feathrise_folder") => value.is_boolean(),
                _ => false,
            };
            (!safe).then_some(key.as_str())
        }),
        _ => Some("extras"),
    }
}

pub(super) fn check_external_references(json: &Value, parts: &GlbSkinParts<'_>,
    cancel: &AtomicBool) -> Result<(), String> {
    use crate::data::structure::extensions::{check_extensions, known_extension};
    check_extensions(json, |name| {
        if known_extension(name) { Ok(()) }
        else { Err(format!("无法确认扩展 {name} 是否引用了派生片，保留标准节点")) }
    }, || active(cancel))?;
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
