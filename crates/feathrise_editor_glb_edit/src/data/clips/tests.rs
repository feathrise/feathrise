//! 选区冻结和原片段副本命令对照。用真实编码和重读检查共享采样器、事件与稀疏身份。

use super::*;
use crate::{
    data::{AnimationEventMarker, tests::{TemporaryDirectory, test_document, write_directory_clip_fixture}},
    resources::Edit,
};
use serde_json::json;
use std::path::Path;

use crate::data::tests::{animation_span as animation, append_single_copy};

#[test]
fn mixed_disk_retained_and_new_drafts_match_single_copies_after_save_and_reopen() {
    let directory = TemporaryDirectory::new();
    let path = directory.0.join("混合草稿.glb");
    // 未选中的磁盘片段占用序号 2，未保存的旧副本占用无序号名称。
    write_directory_clip_fixture(&path, "挥剑 副本 2");
    let mut doc = AnimationDocument::load(&path).unwrap();
    append_single_copy(&mut doc, 0);
    doc.clips[2].channels[0].insert_key(0.5, vec![7.0, 8.0, 9.0]).unwrap();
    let generated = doc.create_clip().unwrap();
    Edit::AppendClip(Arc::new(generated)).apply(&mut doc, true).unwrap();
    doc.end_change(&doc.clips[3], 3.0).unwrap().apply_duration(&mut doc, 3, true);

    // 一次选入磁盘原片段、带原 JSON 的修改稿和无原 JSON 的新建片段。
    let spans = [animation(2, 3), animation(0, 0)];
    let copied = doc.duplicate_selected_clips(&spans, Some(3), &AtomicBool::new(false)).unwrap();
    assert_eq!(std::fs::read(&path).unwrap(), doc.disk_bytes().as_ref());
    let mut single = doc.clone();
    for row in [0, 2, 3] { append_single_copy(&mut single, row); }
    copied.save_rebased(&path).unwrap();
    let reopened = AnimationDocument::load(&path).unwrap();
    assert_eq!(reopened.disk_bytes().as_ref(), single.encode().unwrap());
    assert_eq!(reopened.clips, single.clips);
    assert_eq!(reopened.clips[4].name, "挥剑 副本 3");
    assert_eq!(reopened.clips[5].channels, doc.clips[2].channels);
    assert_eq!(reopened.clip_duration(&reopened.clips[6]), 3.0);

    // 改键只拆出对应的共享采样器。只读权重、原采样器和拆出采样器的附加字段都要保留。
    let original = &doc.source.json["animations"][0];
    let edited = &reopened.source.json["animations"][5];
    assert_eq!(edited["channels"][2], original["channels"][2]);
    assert_eq!(edited["samplers"][1], original["samplers"][1]);
    assert_eq!(edited["channels"][1], original["channels"][1]);
    let sampler = edited["channels"][0]["sampler"].as_u64().unwrap() as usize;
    assert_ne!(sampler, 0);
    assert_eq!(edited["samplers"][sampler]["extras"], original["samplers"][0]["extras"]);
}

#[test]
fn copied_draft_preserves_events_beyond_the_last_key_and_skips_a_deleted_tail_id() {
    let mut doc = test_document();
    let deleted = doc.duplicate_clip(1).unwrap();
    doc.insert_clip(2, &deleted.clip, Some(&deleted)).unwrap();
    doc.remove_clip(2, 2).unwrap();
    // 原末键为 2 秒。新事件只有继承尚未保存的结束帧才可通过写入、重读校验。
    doc.end_change(&doc.clips[1], 4.0).unwrap().apply_duration(&mut doc, 1, true);
    let event = AnimationEventMarker {
        name: "结束".into(), start: 3.5, end: Some(4.0), params: json!({"signal": 7}),
    };
    doc.edit_event(1, 1, 0, None, Some(&event)).unwrap();
    let before = doc.encode().unwrap();
    let copied = doc.duplicate_selected_clips(&[animation(0, 1)], Some(2), &AtomicBool::new(false)).unwrap();
    assert_eq!(doc.encode().unwrap(), before);
    assert!(Arc::ptr_eq(&doc.source, &copied.source));
    assert_eq!(copied.clips.iter().map(|clip| clip.source_index).collect::<Vec<_>>(), [0, 1, 3, 4]);
    let reopened = AnimationDocument::from_glb_bytes(doc.source_path(), copied.encode().unwrap()).unwrap();
    assert_eq!(reopened.clip_extra(2, "retain"), doc.clip_extra(0, "retain"));
    for index in [1, 3] {
        let clip = &reopened.clips[index];
        assert_eq!(reopened.clip_duration(clip), 4.0);
        assert_eq!(clip.events.as_ref(), std::slice::from_ref(&event));
    }
}

#[test]
fn scene_copies_get_distinct_identities_and_never_inherit_autoplay() {
    let path = Path::new("场景动作.glb");
    let mut structure = test_document().source_structure().clone();
    for index in 0..2 {
        structure.json["animations"][index]["extras"] = json!({
            "feathrise_scene_animation": true, "feathrise_clip_id": format!("scene-{index}"),
            "feathrise_autoplay": index == 0,
        });
    }
    let doc = AnimationDocument::from_glb_bytes(path, structure.encode().unwrap()).unwrap();
    let copied = doc.duplicate_selected_clips(&[animation(0, 1)], None, &AtomicBool::new(false)).unwrap();
    let reopened = AnimationDocument::from_glb_bytes(path, copied.encode().unwrap()).unwrap();
    let ids: HashSet<_> = (0..4).map(|i| reopened.clip_extra(i, "feathrise_clip_id").unwrap().as_str().unwrap()).collect();
    assert_eq!(ids.len(), 4);
    assert!(ids.contains("scene-0") && ids.contains("scene-1"));
    for index in 0..4 {
        assert_eq!(reopened.clip_extra(index, "feathrise_autoplay").unwrap(), &(index == 0));
    }
}

#[test]
fn repeated_names_across_the_whole_selection_use_each_free_suffix_once() {
    let mut doc = test_document();
    let seed = doc.clips[1].clone();
    for id in 2..1024 {
        let clip = Clip { source_index: id, ..seed.clone() };
        doc.insert_clip(id, &clip, None).unwrap();
    }
    doc.clips[0].name = "待机 副本 2".into();
    let copied = doc.duplicate_selected_clips(&[animation(1, 1023)], Some(1023), &AtomicBool::new(false)).unwrap();
    assert_eq!(copied.clips[1024].name, "待机 副本");
    assert_eq!(copied.clips[1025].name, "待机 副本 3");
    assert_eq!(copied.clips.last().unwrap().name, "待机 副本 1024");
    let names: HashSet<_> = copied.clips[1024..].iter().map(|clip| clip.name.as_str()).collect();
    assert_eq!(names.len(), 1023);
}

#[test]
fn empty_mixed_missing_readonly_or_cancelled_input_leaves_the_original_intact() {
    let mut doc = test_document();
    let before = doc.encode().unwrap();
    let node = ContentSpan { kind: ContentKind::Node, first: 0, last: 0 };
    for selection in [vec![], vec![animation(0, 0), node], vec![animation(0, 0), animation(7, 7)]] {
        assert!(doc.duplicate_selected_clips(&selection, None, &AtomicBool::new(false)).is_err());
    }
    assert!(doc.duplicate_selected_clips(&[animation(0, 1)], None, &AtomicBool::new(true)).unwrap_err().contains("取消"));
    assert_eq!(doc.encode().unwrap(), before);
    doc.read_only = true;
    assert!(doc.duplicate_selected_clips(&[animation(0, 1)], None, &AtomicBool::new(false)).is_err());
    assert_eq!(doc.clips.len(), 2);
}
