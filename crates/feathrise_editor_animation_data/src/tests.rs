//! 仅用公开入口核对原轨编号、共享选区、事件和烘焙时间，避免测试依赖 GLB 文件或会话。

use crate::data::{AnimationEventMarker, Channel, Clip, KeySelection, Keyframe, key_edit, material_animation};
use std::sync::atomic::AtomicBool;

fn key(time: f32) -> Keyframe {
    Keyframe { time, value: vec![time; 3], in_tangent: vec![1.; 3], out_tangent: vec![2.; 3] }
}

fn clip() -> Clip {
    let channel = Channel::from_source(
        4, 1, "根".into(), "translation", "CUBICSPLINE", vec![key(0.), key(0.25), key(1.)],
    );
    Clip { name: "起势".into(), source_index: 9, channels: vec![channel], events: Default::default() }
}

#[test]
fn material_rows_and_preview_do_not_renumber_sparse_source_channels() {
    let mut clip = clip();
    let preview = clip.channels[0].key_neighbors(1).unwrap();
    assert_eq!(preview.source_index(), 4);
    clip.push_existing_channel(Channel::transform(material_animation::ROUGHNESS, vec![])).unwrap();
    clip.push_transform_channel(1, "根", "scale", vec![key(1.)]).unwrap();
    assert!(clip.push_transform_channel(1, "根", "rotation", vec![key(1.)]).is_err());
    assert_eq!(clip.source_index, 9);
    assert_eq!(clip.standard_channels().map(Channel::source_index).collect::<Vec<_>>(), [4, 5]);
    assert_eq!(clip.next_standard_index().unwrap(), 6);
}

#[test]
fn exhausted_channel_index_never_reuses_the_first_slot() {
    let mut clip = clip();
    clip.channels[0] = Channel::from_source(usize::MAX, 1, "根".into(), "scale", "LINEAR", vec![key(0.)]);
    assert!(clip.push_transform_channel(1, "根", "translation", vec![key(0.)]).is_err());
    assert_eq!(clip.channels.len(), 1);
    assert_eq!(clip.channels[0].source_index(), usize::MAX);
}

#[test]
fn copied_keys_preserve_tangents_and_pasted_selection_skips_untouched_keys() {
    let source = clip();
    let keys = &source.channels[0].keys;
    let selection = feathrise_editor_core::animation_timeline::KeySelection(vec![(2, 0.25, 1.)]);
    let copied = key_edit::copy(2, &selection, keys.iter().map(|key| key.time), |i| keys[i].clone());
    let origin = key_edit::origin([&copied].into_iter()).unwrap();
    let mut target = vec![key(0.5)];
    let mut selected = KeySelection::default();
    let paste = key_edit::Change::Paste { keys: &copied, origin, at: 0. };
    key_edit::apply(&mut target, 3, paste, Some(1.), &mut selected).unwrap();
    assert_eq!(selected.0, [(3, 0., 0.), (3, 0.75, 0.75)]);
    assert_eq!(target[0].value, keys[1].value);
    assert_eq!(target[0].in_tangent, keys[1].in_tangent);
    assert_eq!(target[2].out_tangent, keys[2].out_tangent);
    assert_eq!(target[1], key(0.5));
}

#[test]
fn clip_timing_keeps_event_order_and_checks_bake_cancellation() {
    let mut clip = clip();
    let event = |name: &str, start, end| {
        let mut marker = AnimationEventMarker { name: name.into(), start, end, params: Default::default() };
        marker.params["foot"] = "left".into();
        marker
    };
    clip.events = [
        event("落地", 0.25, None), event("踏步", 0.25, Some(1.)), event("抬脚", 0.75, None),
    ].into();
    assert_eq!(clip.trimmed_events(0.25, 0.75).as_ref(), [
        event("落地", 0., None), event("踏步", 0., Some(0.5)), event("抬脚", 0.5, None),
    ]);
    assert_eq!(clip.scaled_events(1., 2.).unwrap()[1], event("踏步", 0.5, Some(2.)));
    let times = |cancel| clip.bake_times(0., 1., 2., |i| i == 1, &AtomicBool::new(cancel));
    assert!(times(true).is_err());
    assert_eq!(times(false).unwrap(), [0., 0.25, 0.5, 1.]);
}

#[test]
fn pose_sampling_resolves_late_parents_without_changing_the_frozen_draft() {
    use crate::data::{Node, PoseDraft, PoseProperty, PreviewJoint, rest_parents, sampled_local};
    use bevy::prelude::{Mat4, Transform, Vec3};
    let root = Node {
        name: "根".into(), parent: None, translation: [1., 0., 0.],
        rotation: [0., 0., 0., 1.], scale: [1.; 3],
    };
    let nodes = [Node { name: "手".into(), parent: Some(1), ..root.clone() }, root];
    let joints = [PreviewJoint { node: 0, parent: None, socket: false }];
    assert_eq!(rest_parents(&nodes, &joints).unwrap(), [Mat4::from_translation(Vec3::X)]);
    assert!(rest_parents(&[], &joints).is_err());
    // 截断后节点 0 仍存在，但它引用的父节点 1 已不在这份节点表中。
    assert!(rest_parents(&nodes[..1], &joints).is_err());
    let local = sampled_local(&nodes, &clip().channels, 0.25);
    let mut draft = PoseDraft::default();
    let moved = PoseProperty::for_tool(feathrise_editor_core::viewport::ViewportMode::Move).unwrap();
    draft.set(1, local[1], moved);
    let frozen = draft.clone();
    draft.set(1, Transform::IDENTITY, PoseProperty::Scale);
    assert_eq!(frozen.get(1).unwrap().transform.translation, Vec3::splat(0.25));
    assert!(!frozen.get(1).unwrap().contains(PoseProperty::Scale));
    assert!(draft.get(1).unwrap().contains(moved));
}
