//! 在真实 GLB 上验证通知的增删、片段裁剪、撤销历史以及其他 extras 保留。

use super::*;
use crate::{data::AnimationEventMarker, resources::Edit};

fn event(start: f32, end: Option<f32>) -> AnimationEventMarker {
    AnimationEventMarker { name: "踏步".into(), start, end, params: json!({"foot":"left","index":7,"visible":true}) }
}

#[test]
fn animation_events_save_reopen_remove_undo_and_keep_source_metadata() {
    let temp = TemporaryDirectory::new();
    let path = temp.0.join("事件测试.glb");
    let (mut source, binary) = fixture_parts();
    source["animations"][0]["extras"]["feathriseEvents"] = json!([event(0.7, Some(1.9))]);
    std::fs::write(&path, glb(&source, &binary)).unwrap();
    let mut doc = AnimationDocument::load(&path).unwrap();
    let item = event(0.3, None);
    let insert = Edit::Event { clip: 0, id: 0, index: 1, before: None, after: Some(item.clone()) };
    insert.apply(&mut doc, true).unwrap();
    let mut saved = doc.save_rebased(&path).unwrap();
    let reopened = AnimationDocument::load(&path).unwrap();
    assert_eq!(reopened.clips[0].events.as_ref(), [event(0.7, Some(1.9)), item.clone()]);
    assert_eq!(reopened.source.json["animations"][0]["extras"]["retain"], "clip");
    assert_eq!(reopened.source.json["animations"][0]["channels"], source["animations"][0]["channels"]);
    assert_eq!(reopened.source.json["animations"][1], source["animations"][1]);
    let change = Edit::Event { clip: 0, id: 0, index: 1, before: Some(item.clone()), after: Some(event(0.3, Some(0.9))) };
    change.apply(&mut saved, true).unwrap();
    assert!(change.apply(&mut saved, true).is_err(), "过期事件不能覆盖新值");
    change.apply(&mut saved, false).unwrap();
    insert.apply(&mut saved, false).unwrap();
    let delete = Edit::Event { clip: 0, id: 0, index: 0, before: Some(event(0.7, Some(1.9))), after: None };
    delete.apply(&mut saved, true).unwrap();
    saved.save(&path).unwrap();
    let clean = AnimationDocument::load(&path).unwrap();
    assert!(clean.source.json["animations"][0]["extras"].get("feathriseEvents").is_none());
    assert_eq!(clean.source.json["animations"][0]["extras"]["retain"], "clip");
}

#[test]
fn animation_events_malformed_track_is_preserved_without_blocking_other_clips() {
    let (mut source, binary) = fixture_parts();
    source["animations"][0]["extras"]["feathriseEvents"] = json!([event(0.6, Some(0.1))]);
    let mut doc = AnimationDocument::from_bytes(Path::new("events.glb"), glb(&source, &binary)).unwrap();
    assert!(doc.warnings.iter().any(|w| w.contains("动画事件只读保留")));
    assert!(doc.trim_clip(0, 0., 0.5).is_err());
    let add = |clip| Edit::Event { clip, id: clip, index: 0, before: None, after: Some(event(0., None)) };
    assert!(add(0).apply(&mut doc, true).is_err());
    add(1).apply(&mut doc, true).unwrap();
    let saved = AnimationDocument::from_bytes(Path::new("events.glb"), doc.encode().unwrap()).unwrap();
    assert_eq!(saved.source.json["animations"][0], source["animations"][0]);
    assert_eq!(saved.clips[1].events.as_ref(), [event(0., None)]);
}

#[test]
fn animation_events_trim_intersects_ranges_and_rejects_invalid_edits() {
    let mut doc = test_document();
    let events = vec![event(0., Some(0.5)), event(0.5, None), event(0.2, Some(1.8)),
        event(0.75, Some(1.)), event(1.5, None), event(1.5, Some(2.))];
    doc.clips[1].events = events.clone().into();
    let copy = doc.trim_clip(1, 0.5, 1.5).unwrap();
    assert_eq!(copy.clip.events.as_ref(), [event(0., None), event(0., Some(1.)),
        event(0.25, Some(0.5)), event(1., None)]);
    for item in [event(-1., None), event(2., Some(3.)), event(0.1, Some(0.1))] {
        let edit = Edit::Event { clip: 1, id: 1, index: 0, before: Some(events[0].clone()), after: Some(item) };
        assert!(edit.apply(&mut doc, true).is_err());
        assert_eq!(doc.clips[1].events.as_ref(), events);
    }
}
