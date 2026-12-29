//! 主场景片段写入。只重建作者接管的通道，保留来源骨骼、形态键和外部扩展。

use super::*;
use feathrise_editor_scene_model::motion::SceneMotionInput;

pub(super) struct EncodedMotion {
    pub bytes: Vec<u8>,
    pub original: BTreeMap<String, EditableClip>,
    pub has_saved_animation: bool,
}

pub(super) fn encode(
    glb: &AnimationDocument, scene_id: &str, input: SceneMotionInput<'_>,
    nodes: &BTreeMap<usize, String>, ids: &HashSet<&str>, placements_changed: bool,
) -> Result<EncodedMotion, String> {
    let target_nodes: BTreeMap<_, _> = nodes
        .iter()
        .map(|(&node, id)| (id.as_str(), node))
        .collect();
    let structure = glb.source_structure();
    let marker = scene_marker(structure.json(), scene_id).ok_or("场景 GLB 根身份已变化")?;
    let retain_geometry = structure.trusted_geometry(marker)?;
    let bindings = bindings(input.original, structure.json(), nodes, placements_changed);
    let original_slots: BTreeMap<_, _> =
        bindings.iter().map(|(&id, &index)| (index, id)).collect();

    let clips = input.clips;
    let mut encoded = Vec::new();
    let mut plan = Vec::with_capacity(clips.len());
    let mut colliders = BTreeMap::new();
    for item in clips {
        let source = item.source_id()
            .and_then(|id| bindings.get(id).copied());
        let slot = bindings.get(item.id()).copied();
        let last_material = item.tracks().iter().filter(|track| ids.contains(track.placement_id.as_str()))
            .map(|track| track.material.end_seconds()).fold(0.0, f32::max);
        let duration = item.timing().duration_seconds;
        if !duration.is_finite() || duration <= 0.0 || duration + 1e-6 < last_material {
            return Err("场景动画结束帧必须容纳所有关键帧".into());
        }
        let rebuilt = if item.keys_changed() || source.is_none() {
            let mut clip = Clip {
                name: item.name().to_owned(),
                events: Default::default(),
                source_index: 0,
                channels: Vec::new(),
            };
            for track in item.tracks() {
                if let Some(&node) = target_nodes.get(track.placement_id.as_str()) {
                    append_track(&mut clip, glb, node, track)?;
                }
            }
            if duration + 1e-6 < clip.duration() {
                return Err("场景动画结束帧必须容纳所有关键帧".into());
            }
            if !clip.channels.is_empty() {
                encoded.push(clip);
                true
            } else {
                false
            }
        } else {
            false
        };
        for track in item.tracks() {
            if let Some(&node) = target_nodes.get(track.placement_id.as_str()) {
                let collider = colliders.entry(node).or_insert(None);
                if collider.is_none() && track.has_transform_keys() {
                    *collider = track.collider;
                }
            }
        }
        plan.push((slot, source, item.keys_changed(), rebuilt));
    }

    let mut saved_original = BTreeMap::new();
    let mut has_saved_animation = false;
    let bytes = glb.encode_scene_clips(
        encoded.iter().map(|clip| (clip, json!({}))),
        |json, bin, encoded| {
            let root = json.as_object_mut().ok_or("场景 GLB 结构无效")?;
            let original = root
                .remove("animations")
                .and_then(|value| match value {
                    Value::Array(entries) => Some(entries),
                    _ => None,
                })
                .unwrap_or_default();
            let mut replacements = BTreeMap::new();
            let mut appended = Vec::new();
            let mut empty = Vec::new();
            let mut encoded = encoded.into_iter();
            for (item, (slot, source, edited, rebuilt)) in clips.iter().zip(plan) {
                // 借用只读草稿，已删除摆放的轨道只在最终回执中移除。此处使用同一组有效 ID。
                let materials: BTreeMap<_, _> = item.tracks().iter()
                    .filter(|track| !track.material.is_empty() && ids.contains(track.placement_id.as_str()))
                    .map(|track| (track.placement_id.as_str(), &track.material)).collect();
                let raw = source.and_then(|index| original.get(index)).cloned();
                let entry = if edited || source.is_none() {
                    merge_channels(
                        raw,
                        rebuilt.then(|| encoded.next().expect("已编码片段顺序匹配")),
                        nodes,
                    )?
                } else {
                    raw
                };
                if let Some(mut entry) = entry {
                    update_entry(&mut entry, item)?;
                    if materials.is_empty() {
                        entry["extras"].as_object_mut().expect("已准备动画属性").remove(MATERIALS);
                    } else {
                        entry["extras"][MATERIALS] = json!(materials);
                    }
                    if let Some(slot) = slot {
                        replacements.insert(slot, entry);
                    } else {
                        appended.push(entry);
                    }
                } else {
                    // 纯材质片段也由自身片段 ID 标识。没有节点通道时写入原场景根片段目录。
                    let mut draft = json!(EmptySceneAnimation {
                        id: Some(item.id().to_owned()),
                        name: item.name().to_owned(),
                        timing: item.timing(),
                        regions: item.regions().to_vec(),
                        feathrise_material_tracks: SceneMotionMaterialTracks::new(),
                    });
                    if !materials.is_empty() { draft[MATERIALS] = json!(materials); }
                    empty.push(draft);
                }
            }
            let animations: Vec<_> = original
                .into_iter()
                .enumerate()
                .filter_map(|(slot, entry)| {
                    replacements
                        .remove(&slot)
                        .or_else(|| (!original_slots.contains_key(&slot)).then_some(entry))
                })
                .chain(appended)
                .collect();
            has_saved_animation = !animations.is_empty()
                || empty.iter().any(|entry| entry.get(MATERIALS).is_some());
            if !animations.is_empty() {
                root.insert("animations".into(), Value::Array(animations));
            }

            for (node, collider) in colliders {
                if let Some(extras) = json["nodes"][node]["extras"].as_object_mut() {
                    if let Some(collider) = collider {
                        extras.insert(COLLIDER.into(), json!(collider));
                    } else {
                        extras.remove(COLLIDER);
                    }
                }
            }
            if retain_geometry {
                refresh_geometry_hash(json, bin, marker);
            }
            let extras = json["nodes"][marker]["extras"]
                .as_object_mut()
                .ok_or("场景 GLB 根属性无效")?;
            extras.insert(OWNER.into(), json!(true));
            extras.remove(SCENE_ANIMATION_DRAFT_EXTRA);
            extras.remove(DRAFTS);
            if empty.len() == 1 {
                extras.insert(SCENE_ANIMATION_DRAFT_EXTRA.into(), json!(&empty[0]));
            } else if !empty.is_empty() {
                extras.insert(DRAFTS.into(), json!(empty));
            }

            saved_original = json["animations"]
                .as_array()
                .into_iter()
                .flatten()
                .enumerate()
                .filter(|(_, entry)| entry["extras"][OWNER].as_bool() == Some(true))
                .filter_map(|(index, entry)| {
                    Some((
                        entry["extras"][CLIP_ID].as_str()?.to_owned(),
                        read_binding(json, index, nodes),
                    ))
                })
                .collect();
            Ok(())
        },
    )?;
    Ok(EncodedMotion { bytes, original: saved_original, has_saved_animation })
}

fn bindings<'a>(
    original: &'a BTreeMap<String, EditableClip>,
    json: &Value,
    nodes: &BTreeMap<usize, String>,
    placements_changed: bool,
) -> BTreeMap<&'a str, usize> {
    let explicit: BTreeMap<_, _> = json["animations"]
        .as_array()
        .into_iter()
        .flatten()
        .enumerate()
        .filter(|(_, clip)| clip["extras"][OWNER].as_bool() == Some(true))
        .filter_map(|(index, clip)| Some((clip["extras"][CLIP_ID].as_str()?, index)))
        .collect();
    let ids = nodes.values().map(String::as_str).collect();
    original
        .iter()
        .filter_map(|(id, old)| {
            let index = explicit.get(id.as_str()).copied().or_else(|| {
                if !placements_changed {
                    return Some(old.source_index);
                }
                rebind(old, json, nodes, &ids)
                    .map(|clip| clip.source_index)
            })?;
            Some((id.as_str(), index))
        })
        .collect()
}

fn rebind(old: &EditableClip, json: &Value, nodes: &BTreeMap<usize, String>, ids: &HashSet<&str>) -> Option<EditableClip> {
    let kept = old.channels.iter().filter(|(id, _)| id.as_deref().is_none_or(|id| ids.contains(id)));
    if kept.clone().next().is_none() { return None; }
    let clips = json["animations"].as_array()?;
    clips.iter().enumerate()
        .filter(|(_, entry)| entry["name"].as_str() == old.name.as_deref())
        .map(|(index, _)| read_binding(json, index, nodes)).find(|candidate| {
            candidate.owned == old.owned && candidate.samplers == old.samplers
                && candidate.channels.iter().eq(kept.clone())
        })
}

fn refresh_geometry_hash(json: &mut Value, bin: &[u8], marker: usize) {
    let digest = GlbStructure::scene_geometry_hash(json, bin);
    json["nodes"][marker]["extras"]["feathrise_geometry_hash"] = json!(digest);
}

fn append_track(
    clip: &mut Clip,
    glb: &AnimationDocument,
    node: usize,
    track: &SceneMotionTrack,
) -> Result<(), String> {
    track.validate()?;
    for (path, keys) in [
        ("translation", &track.position),
        ("rotation", &track.rotation),
        ("scale", &track.scale),
    ] {
        if keys.is_empty() {
            continue;
        }
        // 以当前作者通道为准，不能按投影键值相同推断切线或插值未变。
        let mut channel = track.curve(path).cloned().unwrap_or_else(|| SceneMotionTrack::linear_curve(path, keys));
        channel.node = node;
        channel.node_name.clone_from(&glb.nodes[node].name);
        clip.push_existing_channel(channel)?;
    }
    Ok(())
}

/// 合并作者轨道时只替换摆放的 TRS，原片段的骨骼、形态键及扩展通道仍指向原采样器。
fn merge_channels(
    mut raw: Option<Value>,
    encoded: Option<Value>,
    nodes: &BTreeMap<usize, String>,
) -> Result<Option<Value>, String> {
    let Some(mut original) = raw.take() else {
        return Ok(encoded);
    };
    let fields = original.as_object_mut().ok_or("场景动画源片段无效")?;
    let mut channels = fields
        .remove("channels")
        .and_then(|value| match value {
            Value::Array(entries) => Some(entries),
            _ => None,
        })
        .unwrap_or_default();
    channels.retain(|channel| {
        let target = &channel["target"];
        let node = target["node"]
            .as_u64()
            .and_then(|node| usize::try_from(node).ok());
        !node.is_some_and(|node| nodes.contains_key(&node))
            || !matches!(
                target["path"].as_str(),
                Some("translation" | "rotation" | "scale")
            )
    });
    // 只保留未改轨道实际使用的原采样器，连续保存不会重复累积失去通道的条目。
    let samplers = fields
        .get_mut("samplers")
        .and_then(Value::as_array_mut)
        .ok_or("场景动画原采样器无效")?;
    let previous = std::mem::take(samplers);
    let mut remap = BTreeMap::new();
    for channel in &mut channels {
        let index = channel["sampler"]
            .as_u64()
            .and_then(|value| usize::try_from(value).ok())
            .filter(|&index| index < previous.len())
            .ok_or("场景动画原采样器索引无效")?;
        let mapped = remap.entry(index).or_insert_with(|| {
            let next = samplers.len();
            samplers.push(previous[index].clone());
            next
        });
        channel["sampler"] = json!(*mapped);
    }
    if let Some(encoded) = encoded {
        let offset = samplers.len();
        samplers.extend(
            encoded["samplers"]
                .as_array()
                .into_iter()
                .flatten()
                .cloned(),
        );
        for mut channel in encoded["channels"]
            .as_array()
            .into_iter()
            .flatten()
            .cloned()
        {
            let index = channel["sampler"].as_u64().ok_or("动画采样器索引无效")?;
            channel["sampler"] = json!(index + offset as u64);
            channels.push(channel);
        }
    }
    if channels.is_empty() {
        return Ok(None);
    }
    fields.insert("channels".into(), Value::Array(channels));
    Ok(Some(original))
}

fn update_entry(entry: &mut Value, item: &SceneClip) -> Result<(), String> {
    let fields = entry.as_object_mut().ok_or("场景动画条目无效")?;
    fields.insert("name".into(), json!(item.name()));
    let previous = fields.entry("extras").or_insert_with(|| json!({}));
    if !previous.is_object() {
        let preserved = std::mem::take(previous);
        *previous = json!({"feathrise_source_extras": preserved});
    }
    let SceneMotionTiming {
        duration_seconds,
        playback,
        auto_play,
    } = item.timing();
    let extras = previous
        .as_object_mut()
        .expect("已确保动画属性是 JSON 对象");
    for (key, value) in [
        (OWNER, json!(true)),
        (CLIP_ID, json!(item.id())),
        (DURATION, json!(duration_seconds)),
        (PLAYBACK, json!(playback)),
        (AUTO_PLAY, json!(auto_play)),
    ] {
        extras.insert(key.into(), value);
    }
    if item.regions().is_empty() { extras.remove(TRIGGERS); }
    else { extras.insert(TRIGGERS.into(), json!(item.regions())); }
    Ok(())
}
