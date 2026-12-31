//! 将主场景 GLB 的自有片段和旧草稿读入作者模型。只读片段仍由主文件目录呈现。

use super::*;

pub(super) fn read(file: Arc<MountedFile>, glb: &AnimationDocument, placements: &ScenePlacementsAsset,
    external: GlbExternalSnapshot) -> Result<SceneMotionDocument, String> {
    let ids = placements
        .placements
        .iter()
        .map(|record| record.id.as_str())
        .collect();
    let nodes = placement_nodes(glb.source_structure().json(), &ids);
    let material_targets = material_targets(glb.source_structure().json(), &nodes, placements);
    let file = MainFile::new(file, &nodes);
    let mut clips = Vec::new();
    let mut original = BTreeMap::new();
    let owned: Vec<_> = glb
        .clips
        .iter()
        .filter(|clip| {
            glb.clip_extra(clip.source_index, OWNER)
                .and_then(Value::as_bool)
                == Some(true)
        })
        .collect();
    // 旧文件保持原来的首个可编辑片段选择。新保存明确标记全部归属片段。
    let candidates = if owned.is_empty() {
        legacy_clip(glb, &nodes).into_iter().collect()
    } else {
        owned
    };
    for clip in candidates {
        let index = clip.source_index;
        let id = glb
            .clip_extra(index, CLIP_ID)
            .and_then(Value::as_str)
            .filter(|id| valid_clip_text(id))
            .map_or_else(|| format!("scene-clip-{index}"), str::to_owned);
        check_material_fields(glb.clip_extra(index, MATERIALS))?;
        let materials = glb.clip_extra(index, MATERIALS).map(SceneMotionMaterialTracks::deserialize)
            .transpose().map_err(|error| format!("场景动画材质无效：{error}"))?.unwrap_or_default();
        let binding = read_binding(glb.source_structure().json(), index, &nodes);
        // 旧文件可能给仅包含其他场景轨道的片段也打了作者标记。只在文件目录显示，整段原样保留。
        if materials.is_empty() && !binding.channels.is_empty()
            && binding.channels.iter().all(|(target, _)| target.is_none())
        {
            continue;
        }
        let duration_seconds = glb
            .clip_extra(index, DURATION)
            .and_then(Value::as_f64)
            .map(|value| value as f32)
            .filter(|value| value.is_finite() && *value > 0.0)
            .unwrap_or(0.0)
            // 与运行时一样只计算参与当前场景的摆放轨道；未接管的骨骼等通道
            // 保留原数据，但不能在裁剪片段重开时把时长重新拉长。
            .max(clip.channels.iter().filter(|c| nodes.contains_key(&c.node)
                && matches!(c.path.as_str(), "translation" | "rotation" | "scale"))
                .filter_map(|c| c.keys.last()).map(|key| key.time).fold(0.0, f32::max))
            .max(material_end(&materials, &material_targets)?);
        let duration_seconds = if duration_seconds > 0.0 { duration_seconds } else { 1.0 / 30.0 };
        let playback = glb
            .clip_extra(index, PLAYBACK)
            .cloned()
            .and_then(|value| serde_json::from_value(value).ok())
            .unwrap_or_default();
        let auto_play = glb
            .clip_extra(index, AUTO_PLAY)
            .and_then(Value::as_bool)
            .unwrap_or_default();
        let timing = SceneMotionTiming {
            duration_seconds,
            playback,
            auto_play,
        };
        let regions = if let Some(raw) = glb.clip_extra(index, TRIGGERS) {
            let regions: Vec<MotionRegion> = serde_json::from_value(raw.clone()).map_err(|e| format!("动画触发区域无效：{e}"))?;
            if regions.iter().any(|r| !r.valid()) { return Err("动画触发区域的坐标或尺寸无效".into()); }
            regions
        } else {
            Vec::new()
        };
        let tracks = read_tracks(glb, Some(clip), &nodes, timing, materials, &material_targets);
        if original.insert(id.clone(), binding).is_some() {
            return Err("主场景 GLB 的动画片段 ID 重复".into());
        }
        clips.push(SceneClip::decoded(id, clip.name.clone(), timing, tracks, regions));
    }
    let empty = load_drafts(glb.source_structure().json(), placements.scene_id.as_str())?;
    for (index, empty) in empty.into_iter().enumerate() {
        let id = empty
            .id
            .filter(|id| valid_clip_text(id))
            .unwrap_or_else(|| format!("scene-draft-{index}"));
        if clips.iter().any(|clip| clip.id() == id) {
            return Err("主场景的空动画片段 ID 重复".into());
        }
        let mut timing = empty.timing;
        timing.duration_seconds = timing.duration_seconds.max(material_end(&empty.feathrise_material_tracks, &material_targets)?);
        if empty.regions.iter().any(|r| !r.valid()) { return Err("动画草稿含无效触发区域".into()); }
        let tracks = read_tracks(glb, None, &nodes, timing, empty.feathrise_material_tracks, &material_targets);
        clips.push(SceneClip::decoded(id, empty.name, timing, tracks, empty.regions));
    }
    Ok(SceneMotionDocument::from_decoded(file, external, original, clips))
}

fn legacy_clip<'a>(glb: &'a AnimationDocument, nodes: &BTreeMap<usize, String>) -> Option<&'a Clip> {
    // 删除最后一键后仍以场景根标记为准，重开时保留空的时间轴。
    if (0..glb.nodes.len()).any(|node| {
        glb.node_extra(node, SCENE_ID).and_then(Value::as_str).is_some()
            && glb.node_extra(node, OWNER).and_then(Value::as_bool) == Some(true)
    }) {
        return None;
    }
    glb.clips.iter().find(|clip| clip.channels.iter().any(|channel|
        nodes.contains_key(&channel.node) && matches!(channel.path.as_str(), "translation" | "rotation" | "scale"))
        && !glb.clip_extra(clip.source_index, MATERIALS).and_then(Value::as_object)
            .is_some_and(|tracks| tracks.keys().any(|id| SceneMotionMaterialTrack::is_model_target(id))))
}

// 场景保存会重建已接管的材质通道。未知属性不能被反序列化忽略后再覆盖写回。
fn check_material_fields(value: Option<&Value>) -> Result<(), String> {
    if let Some(tracks) = value.and_then(Value::as_object) {
        for (id, track) in tracks {
            let Some(channels) = track.as_object() else { continue; };
            if channels.iter().any(|(name, keys)| !matches!(name.as_str(), "color" | "roughness")
                || keys.as_array().is_some_and(|keys| keys.iter().any(|key| key.as_object().is_some_and(|fields|
                    fields.keys().any(|name| !matches!(name.as_str(), "time" | "value"))))))
            {
                return Err(format!("摆放 {id} 的材质动画含未知字段，无法无损重存"));
            }
        }
    }
    Ok(())
}

fn load_drafts(json: &Value, scene_id: &str) -> Result<Vec<EmptySceneAnimation>, String> {
    let Some(marker) = scene_marker(json, scene_id) else { return Ok(Vec::new()); };
    let extras = &json["nodes"][marker]["extras"];
    // 纯材质片段没有标准动画通道，全部关键帧都可能只在这里。损坏时不能当作空时间轴重存。
    let entries: &[Value] = match (extras.get(DRAFTS), extras.get(SCENE_ANIMATION_DRAFT_EXTRA)) {
        (Some(_), Some(_)) => return Err("场景动画草稿同时存在单条和列表两种来源".into()),
        (Some(list), None) => list.as_array().ok_or("场景动画草稿列表无效")?,
        (None, Some(entry)) => std::slice::from_ref(entry),
        _ => &[],
    };
    entries.iter().map(|value| {
        check_material_fields(value.get(MATERIALS))?;
        let entry = EmptySceneAnimation::deserialize(value).map_err(|error| format!("场景动画草稿无效：{error}"))?;
        let duration = entry.timing.duration_seconds;
        if !valid_clip_text(&entry.name) || !duration.is_finite() || duration <= 0.0 {
            return Err("场景动画草稿的名称或时长无效".into());
        }
        Ok(entry)
    }).collect()
}

fn material_end(materials: &SceneMotionMaterialTracks, targets: &HashSet<&str>) -> Result<f32, String> {
    let mut end: f32 = 0.0;
    for (id, track) in materials {
        check_material(id, track, targets)?;
        end = end.max(track.end_seconds());
    }
    Ok(end)
}

fn read_tracks(
    glb: &AnimationDocument,
    clip: Option<&Clip>,
    nodes: &BTreeMap<usize, String>,
    timing: SceneMotionTiming,
    materials: SceneMotionMaterialTracks,
    material_targets: &HashSet<&str>,
) -> Vec<Arc<SceneMotionTrack>> {
    let new_track = |id: &str| SceneMotionTrack {
        placement_id: id.to_owned(),
        duration_seconds: timing.duration_seconds,
        playback: timing.playback,
        position: Vec::new(),
        rotation: Vec::new(),
        scale: Vec::new(),
        material: Default::default(),
        curves: Default::default(),
        supports_material: material_targets.contains(id),
        collider: None,
    };
    let mut tracks: BTreeMap<_, _> = materials.into_iter().filter_map(|(id, material)| {
        (!material.is_empty()).then(|| (id.clone(), SceneMotionTrack { material, ..new_track(&id) }))
    }).collect();
    for channel in clip.into_iter().flat_map(|clip| &clip.channels) {
        let Some(id) = nodes
            .get(&channel.node)
            .filter(|_| matches!(channel.path.as_str(), "translation" | "rotation" | "scale"))
        else {
            continue;
        };
        let track = tracks
            .entry(id.clone())
            .or_insert_with(|| new_track(id));
        if !track.has_transform_keys() {
            track.collider = glb.node_extra(channel.node, COLLIDER)
                .and_then(|value| SceneMotionCollider::deserialize(value).ok());
        }
        let (path, keys) = match channel.path.as_str() {
            "rotation" => ("rotation", &mut track.rotation),
            "scale" => ("scale", &mut track.scale),
            _ => ("translation", &mut track.position),
        };
        *keys = project_channel(channel);
        // 欧拉角无法还原原始四元数的符号，插值和切线也不在 XYZ 投影中。
        if path == "rotation" || channel.interpolation != "LINEAR" {
            track.curves.insert(path, Arc::new(channel.clone()));
        }
    }
    tracks
        .into_values()
        .filter(|track| !track.is_empty())
        .map(Arc::new)
        .collect()
}
