//! 通过原 GLB 编码器验收多个动画片段、草稿、历史和未知片段。

use feathrise_editor_scene_glb::motion::SceneMotionGlb;
use super::*;
use std::path::Path;
use serde_json::{Value, json};
use bevy::math::Vec3;
use feathrise_editor_animation_model::data::{AnimationDocument, Clip};
use feathrise_scene_content::{SceneMotionMaterialTrack, ScenePlacementsAsset};
use bevy::gltf::gltf::binary::Glb;
use feathrise_scene_glb::write_scene_placements_glb;

const PATH: &str = "scenes/TEST/scene.glb";

#[test]
fn motion_save_snapshots_share_input_and_publish_independently_editable_clips() {
    let path = Path::new(PATH);
    let (placements, bytes) = scene();
    let mut motion = SceneMotionDocument::from_glb(path, bytes.clone(), &placements).unwrap();
    motion.create("保留片段").unwrap();
    let first = motion.active_clip_id().unwrap().to_owned();
    motion.create("改名片段").unwrap();
    let second = motion.active_clip_id().unwrap().to_owned();
    let frozen = motion.clone();
    let first_name = motion.clip_name_for(&first).unwrap().as_ptr();
    assert_eq!(first_name, frozen.clip_name_for(&first).unwrap().as_ptr(), "保存启动只共享原片段表");

    let (saved, encoded) = frozen.encode_glb(path, bytes, &placements, false).unwrap();
    assert_ne!(first_name, encoded.clip_name_for(&first).unwrap().as_ptr());
    let mut refreshed = encoded.refresh_file(path, &saved, &placements).unwrap();
    let refreshed_name = refreshed.clip_name_for(&first).unwrap().as_ptr();
    assert_ne!(refreshed_name, encoded.clip_name_for(&first).unwrap().as_ptr());
    refreshed.rename(&second, "保存后改名").unwrap();
    assert_eq!(refreshed_name, refreshed.clip_name_for(&first).unwrap().as_ptr(), "旧回执仍存活时改名也无需复制其它片段");
    assert_eq!(encoded.clip_name_for(&second), Some("改名片段"));
    assert_eq!(frozen.clip_name_for(&second), Some("改名片段"));

    let added = refreshed.create("撤销重做片段").unwrap();
    refreshed.apply_clip_history(&added, true).unwrap();
    assert_eq!(refreshed.tree_clip_count(), 2);
    refreshed.apply_clip_history(&added, false).unwrap();
    assert_eq!(refreshed.tree_clip_count(), 3);
    assert_eq!(refreshed.clip_name_for(&second), Some("保存后改名"));
}

#[test]
fn scene_sampler_and_tangent_only_edits_round_trip_through_standard_glb() {
    let path = Path::new(PATH);
    let (placements, bytes) = scene();
    let id = &placements.placements[0].id;
    let mut motion = SceneMotionDocument::from_glb(path, bytes.clone(), &placements).unwrap();
    motion.create("摆放曲线").unwrap();
    let channel = |start, end| vec![SceneMotionKey { time: 0.0, value: start }, SceneMotionKey { time: 2.0, value: end }];
    let mut track = SceneMotionTrack {
        placement_id: id.clone(), duration_seconds: 2.0, playback: SceneMotionPlayback::Once,
        position: channel([0.0; 3], [2.0; 3]), rotation: channel([0.0; 3], [0.0, 45.0, 0.0]),
        scale: channel([1.0; 3], [2.0; 3]), material: Default::default(), curves: Default::default(),
        supports_material: false, collider: None,
    };
    let position = track.edit_curve("translation").unwrap();
    position.set_interpolation("CUBICSPLINE").unwrap();
    position.keys[0].out_tangent[0] = 2.0;
    let rotation = track.edit_curve("rotation").unwrap();
    rotation.set_interpolation("CUBICSPLINE").unwrap();
    for key in &mut rotation.keys { for v in &mut key.value { *v = -*v; } }
    rotation.keys[1].in_tangent[0] = -0.5;
    track.edit_curve("scale").unwrap().set_interpolation("STEP").unwrap();
    motion.replace(id, Some(track));
    let (bytes, _) = motion.encode_glb(path, bytes, &placements, false).unwrap();
    let mut reopened = SceneMotionDocument::from_glb(path, bytes.clone(), &placements).unwrap();
    let mut track = reopened.get(id).unwrap().clone();
    let (position, _, scale) = track.sample(1.0, [0.0; 3], [0.0; 3], [1.0; 3]);
    assert_eq!(position, [1.5, 1.0, 1.0]);
    assert_eq!(scale, [1.0; 3]);
    assert_eq!(track.curve("rotation").unwrap().keys[0].value[3], -1.0);
    // 保持所有投影值完全不变，单独改手柄。旧的按键值比较逻辑会吞掉此改动。
    track.edit_curve("translation").unwrap().keys[0].out_tangent[0] = 3.0;
    reopened.replace(id, Some(track));
    let (bytes, _) = reopened.encode_glb(path, bytes, &placements, false).unwrap();
    let standard = AnimationDocument::from_glb_bytes(path, bytes).unwrap();
    let lookup = |path: &str| standard.clips[0].channels.iter().find(|c| c.path == path).unwrap();
    assert_eq!(lookup("translation").keys[0].out_tangent[0], 3.0);
    assert_eq!(lookup("translation").sample(1.0)[0], 1.75);
    assert_eq!(lookup("rotation").keys[1].in_tangent[0], -0.5);
    assert!(lookup("rotation").keys[1].value[3] < 0.0);
    assert_eq!(lookup("scale").interpolation, "STEP");
}

#[test]
fn retiming_keeps_material_boundaries_tangents_history_and_unowned_channels() {
    let path = Path::new(PATH);
    let (mut placements, _) = scene();
    placements.placements[0].asset_target = feathrise_scene_content::ScenePlacementAssetTarget::DEFAULT_CUBOID;
    let id = &placements.placements[0].id;
    let bytes = write_scene_placements_glb(&placements, PATH, None).unwrap();
    let mut motion = SceneMotionDocument::from_glb(path, bytes.clone(), &placements).unwrap();
    motion.create("电梯").unwrap();
    let base = motion.active_clip_id().unwrap().to_owned();
    let keys = |end| vec![SceneMotionKey { time: 0.0, value: [0.0; 3] }, SceneMotionKey { time: 2.0, value: end }];
    let mut track = SceneMotionTrack {
        placement_id: id.clone(), duration_seconds: 2.0, playback: SceneMotionPlayback::Once,
        position: keys([2.0; 3]), rotation: Vec::new(), scale: Vec::new(), curves: Default::default(),
        material: SceneMotionMaterialTrack { color: keys([1.0; 3]), roughness: keys([1.0, 0.0, 0.0]) },
        supports_material: true, collider: None,
    };
    let channel = track.edit_curve("translation").unwrap();
    channel.set_interpolation("CUBICSPLINE").unwrap();
    channel.keys[0].out_tangent[0] = 2.0;
    motion.replace(id, Some(track));
    let (bytes, _) = motion.encode_glb(path, bytes, &placements, false).unwrap();
    // 加入一条不属于任何场景摆放的轨道。裁剪不能删掉它或让它覆盖新片段时长。
    let standard = AnimationDocument::from_glb_bytes(path, bytes).unwrap();
    let empty = Clip { name: String::new(), source_index: 0, channels: Vec::new(), events: Default::default() };
    let bytes = standard.encode_owned_clip(None, &empty, Value::Null, |json, _| {
        let node = json["nodes"].as_array().unwrap().len();
        json["nodes"].as_array_mut().unwrap().push(json!({"name":"外部骨骼"}));
        let channels = json["animations"][0]["channels"].as_array_mut().unwrap();
        let mut other = channels[0].clone();
        other["target"]["node"] = json!(node);
        channels.push(other);
        Ok(())
    }).unwrap();
    let mut motion = SceneMotionDocument::from_glb(path, bytes.clone(), &placements).unwrap();
    let (_, original) = motion.track_snapshot().unwrap();
    let scaled = SceneMotionDocument::scaled_tracks(&original, 2.0, 4.0).unwrap();
    assert_eq!(scaled[0].curve("translation").unwrap().keys[0].out_tangent[0], 1.0);
    assert_eq!(scaled[0].material.roughness[1].time, 4.0);
    motion.replace_tracks(&base, &original, &scaled, Some((2.0, 4.0))).unwrap();
    assert_eq!(motion.timing().duration_seconds, 4.0);
    assert!(motion.replace_tracks(&base, &scaled, &original, Some((3.0, 2.0))).is_err());
    motion.replace_tracks(&base, &scaled, &original, Some((4.0, 2.0))).unwrap();
    assert_eq!(motion.timing().duration_seconds, 2.0);
    assert!(motion.trimmed_clip(1.0, 3.0).is_err());
    let change = motion.trimmed_clip(0.5, 1.5).unwrap();
    motion.apply_clip_history(&change, false).unwrap();
    motion.apply_clip_history(&change, true).unwrap();
    assert_eq!(motion.clip_count(), 1);
    motion.apply_clip_history(&change, false).unwrap();
    let trimmed = motion.clip_at(1).unwrap().0.to_owned();
    assert_eq!(motion.get_for(&base, id), Some(original[0].as_ref()));
    let (bytes, _) = motion.encode_glb(path, bytes, &placements, false).unwrap();
    let reopened = SceneMotionDocument::from_glb(path, bytes.clone(), &placements).unwrap();
    assert_eq!(reopened.timing_for(&trimmed).unwrap().duration_seconds, 1.0);
    let result = reopened.get_for(&trimmed, id).unwrap();
    assert_eq!(result.material.color[0].value, [0.25; 3]);
    assert_eq!(result.material.roughness[1].value[0], 0.75);
    assert_eq!(result.curve("translation").unwrap().sample(0.5)[0], 1.5);
    let standard = AnimationDocument::from_glb_bytes(path, bytes).unwrap();
    assert!(standard.clips[1].channels.iter().any(|c| c.node_name == "外部骨骼" && c.keys[1].time == 2.0));
}

#[test]
fn material_clip_round_trips_without_and_with_standard_channels() {
    use feathrise_scene_content::{SCENE_MOTION_MATERIAL_TRACKS_EXTRA, ScenePlacementAssetTarget};

    let path = Path::new(PATH);
    let (mut placements, _) = scene();
    placements.placements[0].asset_target = ScenePlacementAssetTarget::DEFAULT_CUBOID;
    let id = &placements.placements[0].id;
    let bytes = write_scene_placements_glb(&placements, PATH, None).unwrap();
    let mut motion = SceneMotionDocument::from_glb(path, bytes.clone(), &placements).unwrap();
    motion.create("材质变化").unwrap();
    let clip = motion.active_clip_id().unwrap().to_owned();
    let channels = |motion: &SceneMotionDocument| motion.tree_properties_for(&clip).unwrap().1.fields
        .into_iter().find(|(label, _)| *label == "通道").unwrap().1;
    let mut track = SceneMotionTrack {
        placement_id: id.clone(), duration_seconds: 2.0, playback: SceneMotionPlayback::Once,
        position: Vec::new(), rotation: Vec::new(), scale: Vec::new(), collider: None, curves: Default::default(), supports_material: true,
        material: SceneMotionMaterialTrack {
            color: vec![SceneMotionKey { time: 1.0, value: [0.2, 0.4, 0.8] }],
            roughness: vec![SceneMotionKey { time: 2.0, value: [0.25, 0.0, 0.0] }],
        },
    };
    motion.replace(id, Some(track.clone()));
    let (bytes, _) = motion.encode_glb(path, bytes, &placements, false).unwrap();
    let glb = Glb::from_slice(&bytes).unwrap();
    let json: Value = serde_json::from_slice(&glb.json).unwrap();
    assert!(json.get("animations").is_none());
    assert_eq!(json["nodes"][0]["extras"][SCENE_ANIMATION_DRAFT_EXTRA]
        [SCENE_MOTION_MATERIAL_TRACKS_EXTRA][id], json!(track.material));
    let mut motion = SceneMotionDocument::from_glb(path, bytes.clone(), &placements).unwrap();
    assert_eq!(motion.active_clip_id(), Some(clip.as_str()));
    assert_eq!(motion.get(id), Some(&track));
    assert!(!motion.has_transform_track(id));
    assert_eq!(channels(&motion), "2 条");

    track.position.push(SceneMotionKey { time: 0.0, value: [1.0, 2.0, 3.0] });
    motion.replace(id, Some(track.clone()));
    let (bytes, _) = motion.encode_glb(path, bytes, &placements, false).unwrap();
    let glb = Glb::from_slice(&bytes).unwrap();
    let json: Value = serde_json::from_slice(&glb.json).unwrap();
    assert!(json["nodes"][0]["extras"].get(SCENE_ANIMATION_DRAFT_EXTRA).is_none());
    assert_eq!(json["animations"][0]["channels"][0]["target"]["path"], "translation");
    assert_eq!(json["animations"][0]["extras"][SCENE_MOTION_MATERIAL_TRACKS_EXTRA][id], json!(track.material));
    let mut motion = SceneMotionDocument::from_glb(path, bytes.clone(), &placements).unwrap();
    assert_eq!(motion.active_clip_id(), Some(clip.as_str()));
    assert_eq!(motion.get(id), Some(&track));
    assert_eq!(channels(&motion), "3 条");

    track.position.clear();
    motion.replace(id, Some(track.clone()));
    let (bytes, _) = motion.encode_glb(path, bytes, &placements, false).unwrap();
    let motion = SceneMotionDocument::from_glb(path, bytes, &placements).unwrap();
    assert_eq!(motion.clip_count(), 1);
    assert_eq!(motion.active_clip_id(), Some(clip.as_str()));
    assert_eq!(motion.get(id), Some(&track));
}

#[test]
fn region_survives_empty_and_keyed_clip_saves_and_stays_on_its_original_clip() {
    let path = Path::new(PATH);
    let (placements, bytes) = scene();
    let mut motion = SceneMotionDocument::from_glb(path, bytes.clone(), &placements).unwrap();
    motion.create("城门").unwrap();
    let clip = motion.active_clip_id().unwrap().to_owned();
    let area = MotionRegion { center: Vec3::new(3.0, 1.0, -2.0), half_extents: Vec3::new(2.0, 1.0, 0.5),
        enter: MotionRegionAction::Play, exit: MotionRegionAction::Reverse };
    motion.change_region(&clip, 0, None, Some(area)).unwrap();
    let (saved, _) = motion.encode_glb(path, bytes, &placements, false).unwrap();
    let mut motion = SceneMotionDocument::from_glb(path, saved.clone(), &placements).unwrap();
    assert_eq!(motion.regions(&clip), Some([area].as_slice()));
    let target = &placements.placements[0].id;
    motion.select_clip(&clip);
    motion.replace(target,Some(SceneMotionTrack { placement_id: target.clone(), duration_seconds: 2.0,
        playback: SceneMotionPlayback::Once, position: vec![SceneMotionKey { time: 0.0, value: [0.0;3] }],
        rotation: Vec::new(),scale: Vec::new(),material: Default::default(), curves: Default::default(), supports_material: false, collider: None }));
    motion.duplicate(&clip).unwrap();
    let copy = motion.active_clip_id().unwrap().to_owned();
    let (saved, _) = motion.encode_glb(path, saved, &placements, false).unwrap();
    let mut motion = SceneMotionDocument::from_glb(path, saved, &placements).unwrap();
    assert_eq!(motion.regions(&copy),Some([].as_slice()));
    assert_eq!(motion.regions(&clip),Some([area].as_slice()));
    motion.change_region(&clip,0,Some(area),None).unwrap();
    motion.change_region(&clip,0,None,Some(area)).unwrap();
    assert_eq!(motion.regions(&clip),Some([area].as_slice()));
}

fn scene() -> (ScenePlacementsAsset, Vec<u8>) {
    let mut draft = crate::authoring::test_heightfield_draft(vec![0; 121].into());
    let record = crate::viewport::placement_move::interaction_tests::record();
    draft.placements.placements.push(record);
    let bytes = write_scene_placements_glb(&draft.placements, PATH, None).unwrap();
    (draft.placements, bytes)
}

#[test]
fn deleting_named_scene_motion_draft_removes_its_saved_metadata() {
    let path = Path::new(PATH);
    let (placements, bytes) = scene();
    let mut motion = SceneMotionDocument::from_glb(path, bytes.clone(), &placements).unwrap();
    motion.create("空草稿").unwrap();
    let clip_id = motion.active_clip_id().unwrap().to_owned();
    motion.set_timing(SceneMotionTiming { auto_play: true, ..Default::default() });
    let (bytes, mut motion) = motion.encode_glb(path, bytes, &placements, false).unwrap();

    let removed = motion.remove(&clip_id).unwrap();
    assert!(motion.clip_name().is_none());
    motion.apply_clip_history(&removed, true).unwrap();
    assert_eq!(motion.clip_name(), Some("空草稿"));
    assert!(motion.timing().auto_play);
    motion.apply_clip_history(&removed, false).unwrap();
    let (bytes, _) = motion.encode_glb(path, bytes, &placements, false).unwrap();
    let reopened = SceneMotionDocument::from_glb(path, bytes, &placements).unwrap();
    assert!(reopened.clip_name().is_none());
    assert_eq!(reopened.clip_count(), 0);
    assert_eq!(reopened.timing(), SceneMotionTiming::default());
}

#[test]
fn deleting_saved_scene_motion_preserves_the_other_glb_animation() {
    let path = Path::new(PATH);
    let (placements, bytes) = scene();
    let id = &placements.placements[0].id;
    let mut motion = SceneMotionDocument::from_glb(path, bytes.clone(), &placements).unwrap();
    motion.create("待删除片段").unwrap();
    let track = SceneMotionTrack {
        placement_id: id.clone(),
        duration_seconds: 2.0,
        playback: SceneMotionPlayback::Once,
        position: vec![SceneMotionKey { time: 0.0, value: [1.0, 2.0, 3.0] }],
        rotation: Vec::new(),
        scale: Vec::new(),
        material: Default::default(), curves: Default::default(), supports_material: false,
        collider: None,
    };
    motion.replace(id, Some(track.clone()));
    let (bytes, _) = motion.encode_glb(path, bytes, &placements, false).unwrap();
    let standard = AnimationDocument::from_glb_bytes(path, bytes).unwrap();
    let empty = Clip { name: String::new(), source_index: 0, channels: Vec::new(), events: Default::default() };
    let bytes = standard.encode_owned_clip(None, &empty, Value::Null, |json, _| {
        // 没有所有权标记的旧场景打开第一个可编辑片段，第二个虽共用访问器仍需完整保留。
        json["nodes"][0]["extras"].as_object_mut().unwrap().remove(OWNER);
        json["animations"][0]["extras"].as_object_mut().unwrap().remove(OWNER);
        let mut other = json["animations"][0].clone();
        other["name"] = json!("保留片段");
        json["animations"].as_array_mut().unwrap().push(other);
        Ok(())
    }).unwrap();
    let mut motion = SceneMotionDocument::from_glb(path, bytes.clone(), &placements).unwrap();
    let clip_id = motion.active_clip_id().unwrap().to_owned();
    let removed = motion.remove(&clip_id).unwrap();
    assert_eq!(motion.clip_count(), 0);
    assert!(motion.get(id).is_none());
    motion.apply_clip_history(&removed, true).unwrap();
    assert_eq!(motion.active_clip_id(), Some(clip_id.as_str()));
    assert_eq!(motion.get(id), Some(&track));
    motion.apply_clip_history(&removed, false).unwrap();
    let (saved, published) = motion.encode_glb(path, bytes.clone(), &placements, false).unwrap();
    assert_eq!(published.foreign_clip_count(), 1);
    assert_eq!(published.foreign_clip_by_source(0), Some("保留片段"));

    let saved_glb = Glb::from_slice(&saved).unwrap();
    let original_glb = Glb::from_slice(&bytes).unwrap();
    let saved_json: Value = serde_json::from_slice(&saved_glb.json).unwrap();
    let original_json: Value = serde_json::from_slice(&original_glb.json).unwrap();
    assert_eq!(saved_glb.bin, original_glb.bin);
    assert_eq!(saved_json["animations"], json!([original_json["animations"][1]]));
    let reopened = SceneMotionDocument::from_glb(path, saved, &placements).unwrap();
    assert!(reopened.has_saved_animation());
    assert!(reopened.clip_name().is_none());
    assert_eq!(reopened.foreign_clip_by_source(0), Some("保留片段"));
}

#[test]
fn multiple_scene_clips_keep_identity_tracks_and_empty_drafts_through_save_and_rename() {
    let path = Path::new(PATH);
    let (placements, bytes) = scene();
    let target = &placements.placements[0].id;
    let track = |y| SceneMotionTrack {
        placement_id: target.clone(), duration_seconds: 2.0, playback: SceneMotionPlayback::Once,
        position: vec![SceneMotionKey { time: 0.0, value: [0.0, y, 0.0] }],
        rotation: Vec::new(), scale: Vec::new(), material: Default::default(), curves: Default::default(), supports_material: false, collider: None,
    };
    let mut motion = SceneMotionDocument::from_glb(path, bytes.clone(), &placements).unwrap();
    motion.create("开门").unwrap();
    let opening = motion.active_clip_id().unwrap().to_owned();
    motion.replace(target, Some(track(5.0)));
    motion.create("关门").unwrap();
    let closing = motion.active_clip_id().unwrap().to_owned();
    motion.replace(target, Some(track(0.0)));
    motion.create("待机").unwrap();
    let idle = motion.active_clip_id().unwrap().to_owned();
    motion.create("停靠").unwrap();
    let stopped = motion.active_clip_id().unwrap().to_owned();
    assert!(motion.get(target).is_none());
    assert!(motion.has_transform_track(target));
    let (bytes, _) = motion.encode_glb(path, bytes, &placements, false).unwrap();

    let mut reopened = SceneMotionDocument::from_glb(path, bytes.clone(), &placements).unwrap();
    assert_eq!(reopened.clip_count(), 4);
    assert!(reopened.select_clip(&closing));
    assert!(!reopened.dirty, "切换当前时间轴无需重写 GLB");
    assert_eq!(reopened.get(target), Some(&track(0.0)));
    reopened.rename(&opening, "开启城门").unwrap();
    assert_eq!(reopened.active_clip_id(), Some(closing.as_str()));
    reopened.duplicate(&opening).unwrap();
    let copied = reopened.active_clip_id().unwrap().to_owned();
    assert_ne!(opening, copied);
    let (saved, _) = reopened.encode_glb(path, bytes.clone(), &placements, false).unwrap();
    let source = Glb::from_slice(&bytes).unwrap();
    let output = Glb::from_slice(&saved).unwrap();
    assert_eq!(source.bin, output.bin, "改名与复制可复用原曲线缓冲");
    let result = SceneMotionDocument::from_glb(path, saved, &placements).unwrap();
    assert_eq!(result.clip_name_for(&opening), Some("开启城门"));
    assert_eq!(result.clip_name_for(&copied), Some("开启城门 副本"));
    assert_eq!(result.get_for(&opening, target), Some(&track(5.0)));
    assert_eq!(result.get_for(&copied, target), Some(&track(5.0)));
    assert_eq!(result.get_for(&closing, target), Some(&track(0.0)));
    assert_eq!(result.clip_name_for(&idle), Some("待机"));
    assert_eq!(result.clip_name_for(&stopped), Some("停靠"));
}

#[test]
fn scene_clip_overview_indexes_only_keyed_tracks_across_history_and_reopen() {
    let path = Path::new(PATH);
    let (mut placements, _) = scene();
    let template = placements.placements[0].clone();
    placements.placements = ["overview-z", "overview-a", "overview-m"].map(|id| {
        let mut record = template.clone();
        record.id = id.into();
        record
    }).into();
    let bytes = write_scene_placements_glb(&placements, PATH, None).unwrap();
    let mut motion = SceneMotionDocument::from_glb(path, bytes.clone(), &placements).unwrap();
    let keyed = |motion: &SceneMotionDocument| {
        motion.tracks().map(|track| track.placement_id.clone())
            .collect::<Vec<_>>()
    };
    assert_eq!(motion.tracks().count(), 0);
    assert!(motion.tracks().next().is_none());
    motion.create("总览").unwrap();
    let first = motion.active_clip_id().unwrap().to_owned();

    let track = |id: &str| SceneMotionTrack {
        placement_id: id.into(), duration_seconds: 2.0, playback: SceneMotionPlayback::Once,
        position: vec![SceneMotionKey { time: 0.0, value: [1.0, 2.0, 3.0] }],
        rotation: Vec::new(), scale: Vec::new(), material: Default::default(), curves: Default::default(), supports_material: false, collider: None,
    };
    motion.replace("overview-z", Some(track("overview-z")));
    motion.replace("overview-a", Some(track("overview-a")));
    motion.replace("overview-m", Some(SceneMotionTrack { position: Vec::new(), ..track("overview-m") }));
    assert_eq!(keyed(&motion), ["overview-a", "overview-z"]);
    assert!(motion.tracks().nth(2).is_none());

    motion.duplicate(&first).unwrap();
    let copy = motion.active_clip_id().unwrap().to_owned();
    motion.replace("overview-a", None);
    assert_eq!(keyed(&motion), ["overview-z"]);
    assert!(motion.get_for(&first, "overview-a").is_some());
    assert!(std::ptr::eq(
        motion.get_for(&first, "overview-z").unwrap(),
        motion.tracks().next().unwrap(),
    ), "片段历史共享未改的轨道");
    let removed = motion.remove(&copy).unwrap();
    motion.apply_clip_history(&removed, true).unwrap();
    assert!(motion.select_clip(&copy));
    assert_eq!(keyed(&motion), ["overview-z"]);

    let (saved, _) = motion.encode_glb(path, bytes, &placements, false).unwrap();
    let mut reopened = SceneMotionDocument::from_glb(path, saved, &placements).unwrap();
    assert!(reopened.select_clip(&first));
    assert_eq!(keyed(&reopened), ["overview-a", "overview-z"]);
    assert!(reopened.select_clip(&copy));
    assert_eq!(keyed(&reopened), ["overview-z"]);
}
