//! 冻结真实树选区后在同一份草稿中复制，稳定编号与磁盘编号不得混用。

use crate::{
    data::{AnimationDocument, AnimationEventMarker, ContentItem, ContentKind, ContentSpan,
        tests::{animation_span as animation, append_single_copy, copied_objects::weapons, test_document}},
    request::GlbTreeSelection,
    resources::Edit,
};
use serde_json::json;
use std::{path::Path, sync::{Arc, atomic::AtomicBool}};

#[test]
fn overlapping_sparse_selection_matches_two_single_commands_and_keeps_events() {
    let mut doc = test_document();
    append_single_copy(&mut doc, 0);
    let snapshot = doc.snapshot_clip(1).unwrap();
    Edit::ClipSlot { position: 1, snapshot, insert_forward: false }.apply(&mut doc, true).unwrap();
    let event = AnimationEventMarker {
        name: "踏步".into(), start: 0.25, end: Some(0.75), params: json!({"foot": "left"}),
    };
    Edit::Event { clip: 0, id: 0, index: 0, before: None, after: Some(event.clone()) }
        .apply(&mut doc, true).unwrap();
    // 冻结范围 0..=2 后改变实时选择。1 已删除，不能把 2 当成当前页的行号。
    let mut selection = GlbTreeSelection::default();
    let path = Path::new("动作.glb");
    for (id, ctrl, shift) in [(0, false, false), (2, true, true)] {
        selection.select(path.into(), Some(ContentItem { kind: ContentKind::Animation, id }), ctrl, shift, false);
    }
    let mut spans = selection.frozen_spans(path).to_vec();
    spans.push(animation(0, 0)); // 重叠区间由公共解析器只展开一次。
    selection.select(path.into(), Some(ContentItem { kind: ContentKind::Animation, id: 0 }), true, false, false);
    assert!(!selection.contains(path, ContentItem { kind: ContentKind::Animation, id: 0 }));
    let copied = doc.duplicate_selected_clips(&spans, Some(2), &AtomicBool::new(false)).unwrap();
    assert!(doc.duplicate_selected_clips(&spans, Some(3), &AtomicBool::new(false)).is_err());
    assert_eq!(doc.clips.len(), 2);
    assert_eq!(copied.clips.iter().map(|clip| clip.source_index).collect::<Vec<_>>(), [0, 2, 3, 4]);
    let mut single = doc.clone();
    for row in [0, 1] { append_single_copy(&mut single, row); }
    let bytes = copied.encode().unwrap();
    assert_eq!(single.encode().unwrap(), bytes);
    // 逆序显示时第 0 行是源身份 2。追加顺序仍按原始号，不能把身份 2 分给另一份副本。
    let mut reversed = doc.clone();
    reversed.clips.reverse();
    let reversed = Arc::new(reversed);
    let descending = reversed.duplicate_selected_clips(&[animation(0, 2)], None, &AtomicBool::new(false)).unwrap();
    assert_eq!(descending.encode().unwrap(), bytes);
    assert_eq!(reversed.clips[0].source_index, 2);
    assert_eq!(descending.clip_position(4), Some(3));
    // Ctrl+A 后取消原始号 0，已删除的 1 不能成为新的区间边界。
    let mut all = GlbTreeSelection::default();
    let item = ContentItem { kind: ContentKind::Animation, id: 0 };
    all.select(path.into(), Some(item), false, false, false);
    all.all_in_document(&reversed, ContentKind::Animation);
    all.select(path.into(), Some(item), true, false, false);
    let frozen = all.frozen_spans(path);
    assert!(all.only_animations() && Arc::ptr_eq(&frozen, &all.frozen_spans(path)));
    assert!(matches!(&*frozen, [ContentSpan { kind: ContentKind::Animation, first: 2, last: 2 }]));
    let first = reversed.duplicate_selected_clips(&frozen, None, &AtomicBool::new(false)).unwrap();
    assert_eq!(first.clips[2].name, "挥剑 副本 副本");
    assert_eq!(first.clips[2].source_index, 3);
    drop(reversed);
    assert!(all.frozen_spans(path).is_empty());
    let reopened = AnimationDocument::from_glb_bytes(path, bytes).unwrap();
    assert_eq!(reopened.clips[2].events.as_ref(), [event]);
    assert!(reopened.clips[3].events.is_empty());
    assert_eq!(reopened.clips[2].name, "挥剑 副本 2");
    assert_eq!(reopened.clips[3].name, "挥剑 副本 副本");
    // 夹具的第三轨为作者不能编辑的权重，前两轨共用 sampler 0，不能被精简或重采样。
    for key in ["channels", "samplers"] {
        assert_eq!(reopened.source_structure().json()["animations"][2][key], doc.source_structure().json()["animations"][0][key]);
    }
}

#[test]
fn sparse_and_reverse_animation_rows_are_frozen_once_and_cancel_before_expansion() {
    use std::cell::Cell;
    let path = Path::new("reverse.glb");
    let mut doc = AnimationDocument::from_glb_bytes(path, weapons()).unwrap();
    let first = doc.clips[0].clone();
    doc.clips = (0..4096).rev().map(|i| {
        let mut clip = first.clone();
        clip.source_index = 2*i;
        clip
    }).collect();
    let ranges: Arc<[ContentSpan]> = (0..4096).map(|i| ContentSpan {
        kind:ContentKind::Animation, first:2*i, last:2*i,
    }).collect::<Vec<_>>().into();
    let mut selection = GlbTreeSelection::default();
    selection.select(path.into(), Some(ContentItem { kind:ContentKind::Animation, id:0 }), false, false, false);
    selection.begin_visible();
    assert!(selection.frozen_spans(path).is_empty());
    selection.finish_visible(ranges.clone(), ranges.len(), true);
    let frozen = selection.frozen_spans(path);
    assert!(selection.only_animations() && Arc::ptr_eq(&frozen, &ranges));
    let polls = Cell::new(0);
    assert!(doc.tree_rows_checked(&frozen, || {
        polls.set(polls.get()+1);
        polls.get() == 17
    }).is_err());
    assert_eq!(polls.get(), 17);
    selection.all_of_kind(&doc,ContentKind::Animation);
    let all = doc.tree_rows_checked(&selection.frozen_spans(path), || false).unwrap();
    assert_eq!(all.len(), 1);
    let expected = doc.resolve_content(&all).unwrap();
    let selected = doc.tree_rows_checked(&frozen, || false).unwrap();
    assert_eq!(selected[0].first,4095);
    assert_eq!(doc.clip_position(0), Some(4095));
    assert_eq!(doc.clip_position(8190), Some(0));
    assert_eq!(doc.clip_position(1), None);
    assert_eq!(doc.resolve_content(&selected).unwrap(),expected);
    assert_eq!(expected.len(),4096);
}

#[test]
fn mixed_all_and_queued_toggles_never_deliver_a_partial_snapshot() {
    let path = Path::new("mixed.glb");
    let mut doc = AnimationDocument::from_glb_bytes(path, weapons()).unwrap();
    let first = doc.clips[0].clone();
    doc.clips = (0..4096).map(|i| {
        let mut clip = first.clone();
        clip.source_index = 2*i;
        clip
    }).collect();
    let doc = Arc::new(doc);
    let animation = |id| ContentItem { kind:ContentKind::Animation, id };
    let node = ContentItem { kind:ContentKind::Node, id:0 };
    let mut pick = GlbTreeSelection::default();
    pick.select(path.into(), Some(node), false, false, false);
    pick.begin_visible();
    let mut rows = (0..4096).map(|i| ContentSpan {
        kind:ContentKind::Animation, first:2*i, last:2*i,
    }).collect::<Vec<_>>();
    rows.push(ContentSpan { kind:node.kind, first:0, last:0 });
    let frozen: Arc<[ContentSpan]> = rows.into();
    pick.finish_visible(frozen.clone(), frozen.len(), true);
    pick.all_in_document(&doc, ContentKind::Node);
    assert!(pick.projecting && pick.frozen_spans(path).is_empty());
    assert!(Arc::strong_count(&frozen) >= 2);
    for item in [animation(2), animation(4096)] {
        pick.select(path.into(), Some(item), true, false, false);
    }
    for remaining in (0..3).rev() {
        let (spans, count, valid) = pick.file_edit().unwrap()();
        assert!(valid);
        pick.finish_visible(spans, count, valid);
        assert_eq!(pick.projecting, remaining > 0);
        assert_eq!(pick.frozen_spans(path).is_empty(), remaining > 0);
    }
    assert!(pick.file_edit().is_none());
    assert!(!pick.only_animations() && pick.contains(path, node));
    assert!(pick.contains(path, animation(0)) && !pick.contains(path, animation(2)));
    assert_eq!(pick.visible_count(), Some(4094 + doc.content_count(ContentKind::Node)));
    let selected = pick.frozen_spans(path);
    assert!(Arc::ptr_eq(&selected, &pick.frozen_spans(path)));
    drop(doc);
    assert!(pick.frozen_spans(path).is_empty());
}

#[test]
fn all_minus_sparse_ids_never_invents_holes_or_drops_missing_rows() {
    let path = Path::new("gaps.glb");
    let mut doc = AnimationDocument::from_glb_bytes(path, weapons()).unwrap();
    let clip = doc.clips[0].clone();
    doc.clips = [0,2,3,4].map(|source_index| {
        let mut c = clip.clone();
        c.source_index = source_index;
        c
    }).into();
    let doc = Arc::new(doc);
    let mut pick = GlbTreeSelection::default();
    let item = |id| Some(ContentItem { kind:ContentKind::Animation, id });
    pick.select(path.into(), item(0), false, false, false);
    pick.all_in_document(&doc,ContentKind::Animation);
    for id in [0,2] { pick.select(path.into(), item(id),true,false,false); }
    let spans = pick.frozen_spans(path);
    assert!(Arc::ptr_eq(&spans, &pick.frozen_spans(path)));
    let rows = doc.tree_rows_checked(&spans, || false).unwrap();
    assert_eq!(doc.resolve_content(&rows).unwrap(), [item(3).unwrap(), item(4).unwrap()]);
    let missing = ContentSpan { kind:ContentKind::Animation, first:1, last:1 };
    assert!(doc.tree_rows_checked(&[missing, spans[0]], || false).is_err());
}
