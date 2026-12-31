//! 主场景片段写入。只重建作者接管的通道，保留来源骨骼、形态键和外部扩展。

use super::*;
use feathrise_editor_scene_model::motion::SceneMotionInput;
use feathrise_scene_glb::references::{inspect_glb_references, repair_document, validate_document};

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
    // 原访问器越界等错误必须在追加新采样器之前暴露，不能恰好命中新编号。
    let repair = !inspect_glb_references(glb.disk_bytes())?.missing_bindings.is_empty();
    let bindings = bindings(input.original, structure.json(), nodes, placements_changed)?;
    let original_slots: BTreeMap<_, _> =
        bindings.iter().map(|(&id, &index)| (index, id)).collect();

    let clips = input.clips;
    let retained: HashSet<_> = clips.iter().map(SceneClip::id).collect();
    for (id, old) in input.original {
        if !retained.contains(id.as_str()) && old.channels.iter().any(|(target, _)| target.is_none()) {
            return Err(format!("片段 {id} 含其他场景、骨骼或扩展的只读轨道，删除整段会丢失数据，请先撤销删除"));
        }
    }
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
            // 仅修复原文件已有的孤立目标。即使原片段将被删除，也必须先核验旧引用。
            if repair { repair_document(json)?; }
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
                // 显式删除摆放时，材质轨道由场景批次在确认删除意图后统一处理。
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

            validate_document(json)?;
            saved_original = json["animations"]
                .as_array()
                .into_iter()
                .flatten()
                .enumerate()
                .filter(|(_, entry)| entry["extras"][OWNER].as_bool() == Some(true))
                .filter_map(|(index, entry)| {
                    let id = entry["extras"][CLIP_ID].as_str()?;
                    retained.contains(id).then(|| (id.to_owned(), read_binding(json, index, nodes)))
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
) -> Result<BTreeMap<&'a str, usize>, String> {
    let clips = json["animations"].as_array().map_or(&[][..], Vec::as_slice);
    let mut explicit = BTreeMap::new();
    for (index, clip) in clips.iter().enumerate() {
        if clip["extras"][OWNER].as_bool() == Some(true)
            && let Some(id) = clip["extras"][CLIP_ID].as_str()
            && explicit.insert(id, index).is_some()
        {
            return Err(format!("场景动画片段 ID {id} 重复，无法安全合并"));
        }
    }
    let mut bound = BTreeMap::new();
    let mut used = HashSet::new();
    for (id, old) in original {
        let matches = |index: usize| {
            if old.owned && clips[index]["extras"][CLIP_ID].as_str().is_some_and(|current|
                valid_clip_text(current) && current != id)
            {
                return false;
            }
            let current = read_binding(json, index, nodes);
            current.name == old.name && current.owned == old.owned
                && current.samplers == old.samplers && current.channels == old.channels
        };
        let index = match explicit.get(id.as_str()) {
            Some(&index) => matches(index).then_some(index),
            None if placements_changed => {
                let mut found = (0..clips.len()).filter(|&index| matches(index));
                found.next().filter(|_| found.next().is_none())
            }
            None => (old.source_index < clips.len() && matches(old.source_index)).then_some(old.source_index),
        };
        let index = index.filter(|&slot| used.insert(slot))
            .ok_or_else(|| format!("场景动画片段 {id} 的来源、目标或采样器已改变，无法安全重绑，请检查引用后重新打开"))?;
        bound.insert(id.as_str(), index);
    }
    Ok(bound)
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
    // 只复用原摆放独占的槽。只读轨道的采样器索引、共享关系和附加字段必须保持原样。
    let samplers = fields
        .get_mut("samplers")
        .and_then(Value::as_array_mut)
        .ok_or("场景动画原采样器无效")?;
    let mut reusable = vec![false; samplers.len()];
    let mut protected = HashSet::new();
    let mut metadata = BTreeMap::new();
    for channel in &channels {
        let index = channel["sampler"]
            .as_u64()
            .and_then(|value| usize::try_from(value).ok())
            .filter(|&index| index < samplers.len())
            .ok_or("场景动画原采样器索引无效")?;
        if let Some(key) = placement_channel(channel, nodes) {
            reusable[index] = true;
            // 拆分共享采样器时，附加数据跟随原目标属性，不能跟随被复用的槽号。
            for (name, value) in samplers[index].as_object().ok_or("场景动画采样器无效")? {
                if !matches!(name.as_str(), "input" | "output" | "interpolation") {
                    metadata.entry(key).or_insert_with(serde_json::Map::new).insert(name.clone(), value.clone());
                }
            }
        } else {
            protected.insert(index);
        }
    }
    for index in protected { reusable[index] = false; }
    let mut free = (0..samplers.len()).filter(|&index| reusable[index]);
    let mut updates = BTreeMap::new();
    if let Some(encoded) = encoded {
        let mut slots = Vec::new();
        for sampler in encoded["samplers"].as_array().ok_or("动画采样器无效")? {
            let slot = free.next().unwrap_or(samplers.len());
            if slot == samplers.len() { samplers.push(sampler.clone()); }
            else { samplers[slot] = sampler.clone(); }
            slots.push(slot);
        }
        for mut channel in encoded["channels"].as_array().ok_or("动画通道无效")?.iter().cloned() {
            let index = channel["sampler"].as_u64().ok_or("动画采样器索引无效")?;
            let slot = *slots.get(index as usize).ok_or("动画采样器索引越界")?;
            channel["sampler"] = json!(slot);
            let key = placement_channel(&channel, nodes).ok_or("新场景动画通道丢失目标")?;
            if let Some(extra) = metadata.remove(&key) {
                samplers[slot].as_object_mut().ok_or("新场景动画采样器无效")?.extend(extra);
            }
            if updates.insert(key, channel).is_some() { return Err("场景动画变换通道重复".into()); }
        }
    }
    for index in free.rev() {
        if index + 1 != samplers.len() { break; }
        samplers.pop();
    }
    // 改已有键时只替换采样器引用。保留原通道的额外字段、顺序以及只读通道的原位置。
    channels.retain_mut(|channel| {
        let Some(key) = placement_channel(channel, nodes) else { return true; };
        let Some(mut updated) = updates.remove(&key) else { return false; };
        channel["sampler"] = updated["sampler"].take();
        true
    });
    channels.extend(updates.into_values());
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
