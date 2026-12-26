//! 裁剪与时长缩放通过真实 GLB 重读取样，覆盖三次切线、场景时长、原始通道和跨保存历史。

use super::*;
use crate::{resources::Edit, types::PoseProperty};
use bevy::math::Vec4;

fn timed_glb() -> Vec<u8> {
    let (mut json, binary) = fixture_parts();
    let clip = &mut json["animations"][0];
    clip["channels"].as_array_mut().unwrap().pop(); // 标准 TRS 场景片段，显式时长包括末帧后的一秒静止。
    clip["extras"] = json!({"feathrise_scene_animation":true, "feathrise_clip_id":"source",
        "feathriseEvents":[{"name":"挥剑","start":0.5,"end":2.5},{"name":"收剑","start":2.75}],
        "feathrise_autoplay":true, "feathrise_duration":3.0, "custom":42});
    let mut doc =
        AnimationDocument::from_bytes(Path::new("timing.glb"), glb(&json, &binary)).unwrap();
    let mut rotation = doc
        .create_pose_tracks(&doc.clips[0], &[(0, PoseProperty::Rotation)])
        .unwrap()
        .remove(0);
    rotation.interpolation = "CUBICSPLINE".into();
    rotation.keys = vec![
        Keyframe {
            time: 0.0,
            value: vec![0., 0., 0., 1.],
            in_tangent: vec![0.; 4],
            out_tangent: vec![1., 2., -0.4, 0.2],
        },
        Keyframe {
            time: 2.0,
            value: vec![0., 1., 0., 0.],
            in_tangent: vec![0.3, -1., 1., 0.8],
            out_tangent: vec![0.; 4],
        },
    ];
    let clip = &mut doc.clips[0];
    clip.channels[0] = cubic();
    clip.channels[0].keys[0].time = 0.5;
    clip.channels[0].keys[0].in_tangent = vec![2.; 3];
    clip.channels[0].keys[1].time = 1.5;
    clip.channels[0].keys[1].out_tangent = vec![3.; 3];
    clip.channels[1].interpolation = "STEP".into();
    clip.channels[1].keys.insert(
        1,
        Keyframe {
            time: 1.,
            value: vec![1.; 3],
            in_tangent: vec![],
            out_tangent: vec![],
        },
    );
    clip.channels.push(rotation);
    doc.encode().unwrap()
}

fn assert_pose(original: &Clip, before: f32, changed: &Clip, after: f32) {
    assert_eq!(original.channels.len(), changed.channels.len());
    for (from, to) in original.channels.iter().zip(&changed.channels) {
        let a = from.sample(before);
        let b = to.sample(after);
        if from.path == "rotation" {
            let (p, q) = (Vec4::from_slice(&a), Vec4::from_slice(&b));
            let radians = 4.0 * ((p - q).length().min((p + q).length()) * 0.5).asin();
            assert!(
                radians.to_degrees() < 0.002,
                "源 {before} / 目标 {after}，角差 {}°",
                radians.to_degrees()
            );
        } else {
            assert!(
                a.iter().zip(b).all(|(x, y)| (x - y).abs() < 0.00001),
                "源 {before} / 目标 {after}"
            );
        }
    }
}

#[test]
fn trim_saves_independent_clip_and_preserves_pose_at_boundaries_and_between_keys() {
    let temp = TemporaryDirectory::new();
    let path = temp.0.join("裁剪.glb");
    std::fs::write(&path, timed_glb()).unwrap();
    let mut doc = AnimationDocument::load(&path).unwrap();
    let source = doc.clips[0].clone();
    let raw = doc.source.json["animations"][0].clone();
    let snapshot = doc.trim_clip(0, 0.25, 1.75).unwrap();
    let copied_id = snapshot.clip.source_index;
    let edit = Edit::ClipSlot {
        position: 2,
        snapshot,
        insert_forward: true,
    };
    edit.apply(&mut doc, true).unwrap();
    assert_eq!(
        doc.trim_clip(0, 0.25, 1.75).unwrap().clip.name,
        "挥剑-裁剪 2"
    );
    let mut saved = doc.save_rebased(&path).unwrap();
    let reopened = AnimationDocument::load(&path).unwrap();
    let result = &reopened.clips[2];
    assert_eq!(reopened.source.json["animations"][0], raw);
    assert_eq!(
        (result.name.as_str(), result.duration()),
        ("挥剑-裁剪", 1.5)
    );
    let extras = &reopened.source.json["animations"][2]["extras"];
    assert_eq!(extras["custom"], 42);
    assert_eq!(extras["feathrise_duration"], 1.5);
    assert_eq!(extras["feathrise_autoplay"], false);
    assert_ne!(extras["feathrise_clip_id"], "source");
    assert_eq!(result.channels[2].interpolation, "CUBICSPLINE");
    for i in 0..=2048 {
        let seconds = i as f32 * 1.5 / 2048.;
        assert_pose(&source, seconds + 0.25, result, seconds);
    }
    edit.apply(&mut saved, false).unwrap();
    let mut undone = saved.save_rebased(&path).unwrap();
    assert_eq!(AnimationDocument::load(&path).unwrap().clips.len(), 2);
    edit.apply(&mut undone, true).unwrap();
    assert_eq!(undone.clips[2].source_index, copied_id);
    undone.save(&path).unwrap();
    assert_eq!(
        AnimationDocument::load(&path).unwrap().clips[2].channels,
        result.channels
    );
}

#[test]
fn scale_accounts_for_scene_hold_and_restores_original_glb_timing_after_save() {
    let temp = TemporaryDirectory::new();
    let path = temp.0.join("时长.glb");
    std::fs::write(&path, timed_glb()).unwrap();
    let mut doc = AnimationDocument::load(&path).unwrap();
    let source = doc.clips[0].clone();
    let duration = doc.duration_change(&source, 1.5).unwrap();
    assert_eq!(duration.before, 3.);
    let values = source
        .channels
        .iter()
        .enumerate()
        .map(|(i, track)| {
            let mut after = track.clone();
            after.scale_times(duration.before, duration.after).unwrap();
            (i, track.keys.clone(), after.keys)
        })
        .collect();
    let edit = Edit::Channels {
        clip: 0,
        duration: Some(duration),
        preserve_pose_bone: false,
        values: Arc::new(values),
        first_appended: source.channels.len(),
        appended: Arc::from([]),
    };
    edit.apply(&mut doc, true).unwrap();
    let mut saved = doc.save_rebased(&path).unwrap();
    let reopened = AnimationDocument::load(&path).unwrap();
    assert_eq!(reopened.clip_duration(&reopened.clips[0]), 1.5);
    assert_eq!(reopened.clips[0].duration(), 1.);
    let events = &reopened.clips[0].events;
    assert_eq!((events[0].start, events[0].end, events[1].start), (0.25, Some(1.25), 1.375));
    for i in 0..=128 {
        let seconds = i as f32 * 3.0 / 128.;
        assert_pose(&source, seconds, &reopened.clips[0], seconds / 2.);
    }
    edit.apply(&mut saved, false).unwrap();
    saved.save(&path).unwrap();
    let restored = AnimationDocument::load(&path).unwrap();
    assert_eq!(restored.clips[0].channels, source.channels);
    assert_eq!(restored.clips[0].events, source.events);
    assert_eq!(restored.clip_duration(&restored.clips[0]), 3.);
}

#[test]
fn clip_end_keeps_unknown_extras_and_never_overwrites_non_objects() {
    let (mut source, binary) = fixture_parts();
    let path = Path::new("片段元数据.glb");
    for extras in [json!(null), json!(17), json!(["外部数据"]), json!({}), json!({"other": 17})] {
        source["animations"][1]["extras"] = extras.clone();
        let mut doc = AnimationDocument::from_bytes(path, glb(&source, &binary)).unwrap();
        let change = doc.end_change(&doc.clips[1], 4.0);
        if !extras.is_object() {
            assert!(change.is_err());
            continue;
        }
        let change = change.unwrap();
        change.apply_duration(&mut doc, 1, true);
        let mut reopened = AnimationDocument::from_bytes(path, doc.encode().unwrap()).unwrap();
        assert_eq!(reopened.clip_duration(&reopened.clips[1]), 4.0);
        assert_eq!(reopened.clip_extra(1, "other"), extras.get("other"));
        change.apply_duration(&mut reopened, 1, false);
        let undone = AnimationDocument::from_bytes(path, reopened.encode().unwrap()).unwrap();
        assert_eq!(undone.source.json["animations"][1]["extras"], extras);
    }
}

#[test]
fn reject_partial_tracks_invalid_ranges_and_unrepresentable_curves() {
    let doc = fixture();
    assert!(doc.trim_clip(0, 0., 1.).unwrap_err().contains("只读"));
    assert!(doc.duration_change(&doc.clips[0], 3.).is_err());
    for (start, end) in [(-1., 1.), (0., 3.), (1., 1.), (f32::NAN, 2.)] {
        assert!(doc.trim_clip(1, start, end).is_err());
    }
    for after in [0., f32::INFINITY, 2.] {
        assert!(doc.duration_change(&doc.clips[1], after).is_err());
    }
    let mut doc = AnimationDocument::from_bytes(Path::new("退化旋转.glb"), timed_glb()).unwrap();
    let rotation = &mut doc.clips[0].channels[2];
    rotation.keys[0].out_tangent.fill(0.);
    rotation.keys[1].value = vec![0., 0., 0., -1.];
    rotation.keys[1].in_tangent.fill(0.);
    assert!(doc.trim_clip(0, 1., 2.).unwrap_err().contains("四元数"));
}
