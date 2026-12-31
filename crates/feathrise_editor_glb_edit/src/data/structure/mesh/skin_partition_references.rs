//! 核对外部扩展没有借用将被重新分片的节点或资源，不能只信任自身摘要。

use super::{GlbSkinParts, GlbStructure, active, index_value, list};
use crate::data::bone_collections::KEY as BONE_COLLECTIONS;
use feathrise_scene_content::{SCENE_MOTION_MATERIAL_TRACKS_EXTRA as TRACKS, SceneMotionMaterialTrack, humanoid::retarget, rig::RigDefinition};
use serde::Deserialize;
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
enum Location { Root, Asset, Owner(&'static str), Other }

/// extras 可用任意编码引用节点、网格或缓冲，不能仅识别数字和 JSON 指针。
pub(super) fn opaque_extras(json: &Value, retired: &BTreeSet<usize>, cancel: &AtomicBool) -> Result<Option<String>, String> {
    let nodes = list(json, "nodes")?;
    let placements = nodes.iter().enumerate().filter(|(i, _)| !retired.contains(i))
        .filter_map(|(_, obj)| obj["extras"]["feathrise_id"].as_str()).collect::<BTreeSet<_>>();
    // 摆放 ID 与模型 node:编号属于不同命名空间。只拒绝本次实际退役的目标和无法核实的引用。
    let tracks = |raw: &Value| raw.as_object().is_some_and(|table| table.iter().all(|(key, track)| {
        let valid = placements.contains(key.as_str()) || key.strip_prefix("node:").and_then(|v| v.parse::<usize>().ok())
            .is_some_and(|i| !retired.contains(&i) && nodes.get(i).is_some_and(|n| n.get("mesh").is_some()));
        valid && track.as_object().is_some_and(|fields| fields.keys().all(|k| matches!(k.as_str(), "color" | "roughness")))
            && SceneMotionMaterialTrack::deserialize(track).is_ok_and(|record| record.validate().is_ok())
    }));
    let mut stack = vec![(json, Location::Root)];
    let mut visited = 0usize;
    while let Some((value, location)) = stack.pop() {
        visited = visited.wrapping_add(1);
        if visited % 256 == 0 { active(cancel)?; }
        match value {
            Value::Object(fields) => for (index, (key, child)) in fields.iter().enumerate() {
                if index % 256 == 0 { active(cancel)?; }
                if key == "extras" {
                    if let Some(field) = opaque_extra_field(child, location, json, retired, &tracks) {
                        return Ok(Some(field.to_owned()));
                    }
                } else if matches!(location, Location::Root) && key == "asset" {
                    stack.push((child, Location::Asset));
                } else if matches!(location, Location::Root)
                    && let Some(kind) = ["scenes", "nodes", "meshes", "animations", "materials"].into_iter().find(|&kind| kind == key) {
                    for (index, node) in child.as_array().ok_or("GLB 资源表无效")?.iter().enumerate() {
                        if index % 256 == 0 { active(cancel)?; }
                        stack.try_reserve(1).map_err(|_| "无法分配附加数据引用检查空间")?;
                        stack.push((node, Location::Owner(kind)));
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

fn opaque_extra_field<'a>(extras: &'a Value, location: Location, json: &Value,
    retired: &BTreeSet<usize>, tracks: &impl Fn(&Value) -> bool) -> Option<&'a str> {
    let draft = |value: &Value| value.is_object() && value.get(TRACKS).is_none_or(tracks);
    match extras {
        Value::Null => None,
        Value::Array(items) if items.is_empty() => None,
        Value::Object(fields) => fields.iter().find_map(|(key, value)| {
            // 上游已排除派生片兼作蒙皮关节或携带手工骨标记。仅有效顶层集合可证明只引用保留的关节。
            let safe = match (location, key.as_str()) {
                (Location::Root, BONE_COLLECTIONS) => GlbStructure::check_bone_collection_indices(json).is_ok(),
                // 方案只保存骨名。约束和碰撞体保存节点编号，另由 check_external_references 核对退役片引用。
                (Location::Asset, retarget::MAPPINGS_KEY) => value.as_object().is_some_and(|entries|
                    entries.keys().all(|key| retarget::humanoid_profile(value, key).is_ok())),
                (Location::Root, "feathriseRig") => RigDefinition::decode(json).is_ok(),
                (Location::Root, "feathrise_object_folders") => value.as_array().is_some_and(|v| v.iter().all(Value::is_string)),
                (Location::Root, "feathrise_object_folder_parents") => value.as_object().is_some_and(|v| v.values().all(Value::is_string)),
                (Location::Owner("nodes"), "feathrise_id" | "feathrise_scene_id" | "feathrise_geometry_hash") => value.is_string(),
                (Location::Owner("nodes"), "feathrise_scene_version") => value.as_u64().is_some(),
                (Location::Owner("nodes"), "feathrise_folder") => value.is_boolean(),
                (Location::Owner("nodes"), "feathrise_detached_anchor") => index_value(value)
                    .is_ok_and(|i| !retired.contains(&i) && json["nodes"].get(i).is_some()),
                (Location::Owner("meshes"), "targetNames") => value.as_array()
                    .is_some_and(|names| names.iter().all(Value::is_string)),
                (Location::Owner("nodes"), "feathrise_scene_animation_draft") => draft(value),
                (Location::Owner("nodes"), "feathrise_scene_animation_drafts") => value.as_array().is_some_and(|a| a.iter().all(draft)),
                (Location::Owner("animations"), TRACKS) => tracks(value),
                (Location::Owner("animations"), "feathrise_motion_triggers") => value.as_array().is_some_and(|regions|
                    regions.iter().all(|r| r.as_object().is_some_and(|o| o.keys().all(|k|
                        matches!(k.as_str(), "center" | "half_extents" | "enter" | "exit"))))),
                // 同一份清单按字段判断，不能让同对象的轨道或触发区使其他可保留的字段被当成未知引用。
                (Location::Owner(kind), name) if name.starts_with("feathrise") => {
                    let rule = crate::data::structure::transfer::transfer_rule(kind, name);
                    let known = rule["versions"].as_array().is_none_or(|versions|
                        value.get("version").is_some_and(|v| versions.contains(v)));
                    known && match rule["transfer"].as_str() {
                        Some("local" | "scene") => true,
                        Some("bool") => value.is_boolean(),
                        _ => false,
                    }
                }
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
    let rig = RigDefinition::decode(json)?;
    let invalid = |i: usize| i >= json["nodes"].as_array().map_or(0, Vec::len) || parts.generated_nodes.contains(&i);
    if rig.references(invalid) || rig.controllers.iter().copied().any(invalid) {
        return Err("控制骨骼、约束或碰撞体引用了无效节点或派生分片".into());
    }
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
