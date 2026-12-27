//! 组合后的文档需要同时保留原动画的会话编号和新动画的磁盘通道。
use super::*;
use crate::data::AnimationEventMarker;
#[cfg(test)]
use crate::data::GlbParent;
#[cfg(test)]
use crate::resources::{Edit, Metadata, StructureOrigin};
#[cfg(test)]
use std::{fs, sync::atomic::AtomicBool};

pub fn weapons() -> Vec<u8> {
    let (mut json, mut binary) = fixture_parts();
    let offset = binary.len();
    binary.extend([0_f32, 0., 0., 1., 0., 0., 0., 1., 0.].into_iter().flat_map(f32::to_le_bytes));
    json["buffers"][0]["byteLength"] = json!(binary.len());
    json["bufferViews"].as_array_mut().unwrap().push(json!({"buffer":0,"byteOffset":offset,"byteLength":36}));
    json["accessors"].as_array_mut().unwrap().push(json!({
        "bufferView":3,"componentType":5126,"count":3,"type":"VEC3","min":[0,0,0],"max":[1,1,0]
    }));
    json["scenes"] = json!([{"nodes":[0,2]}]);
    json["nodes"] = json!([
        {"name":"剑组","children":[1],"translation":[1,2,0]},
        {"name":"长剑","mesh":0,"translation":[0,0,1]},
        {"name":"剑鞘","mesh":0,"translation":[0,0,2]}
    ]);
    json["meshes"] = json!([{"primitives":[{"attributes":{"POSITION":3},"material":0}]}]);
    json["materials"] = json!([{"name":"青钢"}]);
    let marker = AnimationEventMarker { name:"出鞘".into(), start:0.5, end:None, params:json!({"hand":"right"}) };
    json["animations"] = json!([{
        "name":"拔剑", "channels":[
            {"sampler":0,"target":{"node":1,"path":"translation"}},
            {"sampler":0,"target":{"node":2,"path":"translation"}}
        ], "samplers":[{"input":0,"output":1}],
        "extras":{"feathriseEvents":[marker],"feathrise_material_tracks":{
            "node:1":{"roughness":[{"time":0.0,"value":[0.3,0.0,0.0]}]}
        }}
    }]);
    encode_chunks(&[
        Chunk { kind: JSON_CHUNK, bytes: Arc::from([]) },
        Chunk { kind: BIN_CHUNK, bytes: Arc::from([]) },
    ], &json, &binary).unwrap()
}

#[cfg(test)]
fn verify(document: &AnimationDocument, row: usize, id: usize) {
    let clip = &document.clips[row];
    assert_eq!(clip.source_index, id);
    assert_eq!(document.clip_position(id), Some(row));
    assert_eq!(document.preserved_channel_counts[id], 2);
    document.check_complete_channels(clip).unwrap();
    assert_eq!(clip.events[0].name, "出鞘");
    assert_eq!(clip.channels[0].sample(1.), [1., 2., 3.]);
    let sword = document.nodes.iter().position(|node| node.name == "长剑").unwrap();
    let sheath = document.nodes.iter().position(|node| node.name == "剑鞘").unwrap();
    assert_eq!(clip.channels[0].node, sword);
    assert_eq!(clip.channels[1].node, sheath);
    assert!(clip.channels.iter().any(|c| c.node == sword && c.is_material() && !c.keys.is_empty()));
    let meta = Metadata::new(document);
    assert_eq!(meta.event_order[row].len(), 1);
    assert_eq!(meta.durations[row], 2.);
    assert!(meta.channels_by_node[row].contains_key(&sword));
    assert_eq!(meta.channel_trees.len(), row + 1);
    let scene = &document.source.json;
    assert_eq!(scene["meshes"].as_array().unwrap().len(), 1);
    assert_eq!(scene["materials"].as_array().unwrap().len(), 1);
    assert_eq!(scene["nodes"][sword]["mesh"], scene["nodes"][sheath]["mesh"]);
    let group = document.nodes[sword].parent.unwrap();
    assert_eq!(document.nodes[group].name, "剑组");
    let world = document.structure_snapshot().unwrap().node_world_matrix(sword).unwrap();
    assert_eq!(world.w_axis.to_array(), [1., 2., 1., 1.]);
}

#[test]
fn copied_objects_append_after_empty_existing_and_sparse_clips() {
    for deletions in [None, Some(0), Some(1), Some(2)] {
        let temp = TemporaryDirectory::new();
        let source = temp.0.join("武器.glb");
        let path = temp.0.join("侠客.glb");
        let bytes = weapons();
        fs::write(&source, &bytes).unwrap();
        let (mut scene, bin) = fixture_parts();
        scene["scenes"] = json!([{"nodes":[0]}]);
        let original = if deletions.is_none() {
            glb(&json!({"asset":{"version":"2.0"}}), &[])
        } else { glb(&scene, &bin) };
        fs::write(&path, &original).unwrap();
        let mut before = AnimationDocument::load(&path).unwrap();
        for _ in 0..deletions.unwrap_or(0) {
            let snapshot = before.snapshot_clip(0).unwrap();
            Edit::ClipSlot { position:0, snapshot, insert_forward:false }.apply(&mut before, true).unwrap();
        }
        let row = before.clips.len();
        let id = before.next_clip_index();
        let frozen = AnimationDocument::load(&source).unwrap().structure_snapshot().unwrap();
        let after = before.edit_structure(|target| {
            target.copy_subtrees_from(&frozen, &[0,1,2], GlbParent::Scene(0), &temp.0, &AtomicBool::new(false))?;
            Ok(())
        }).unwrap();
        assert_eq!(after.clips[..row], before.clips[..]);
        assert_eq!(after.next_clip_index(), id + 1);
        assert_eq!(&after.preserved_channel_counts[..id], before.preserved_channel_counts.as_slice());
        assert_eq!(fs::read(&source).unwrap(), bytes);
        assert_eq!(fs::read(&path).unwrap(), original);
        verify(&after, row, id);
        let edit = Edit::Structure { before:Arc::new(before.clone()), after:Arc::new(after.clone()),
            origin:StructureOrigin::ObjectImport };
        let mut current = after;
        edit.replay(&mut current, false).unwrap();
        assert_eq!(current.clips, before.clips);
        edit.replay(&mut current, true).unwrap();
        verify(&current, row, id);
        // 强制重编码，防止仅首轮沿用结构字节掩盖丢轨或会话编号复用。
        current.clips[row].name = "拔剑重命名".into();
        let saved = current.save_rebased(&path).unwrap();
        verify(&saved, row, id);
        fs::rename(source, temp.0.join("武器.移开")).unwrap();
        let disk = AnimationDocument::load(&path).unwrap();
        verify(&disk, row, row);
        assert_eq!(disk.clips[row].name, "拔剑重命名");
    }
}

#[test]
fn sparse_and_reverse_animation_rows_are_frozen_once_and_cancel_before_expansion() {
    use crate::{data::{ContentItem, ContentKind, ContentSpan}, request::GlbTreeSelection};
    use std::cell::Cell;
    let path = Path::new("reverse.glb");
    let mut doc = AnimationDocument::from_bytes(path, weapons()).unwrap();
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
    use crate::{data::{ContentItem, ContentKind, ContentSpan}, request::GlbTreeSelection};
    let path = Path::new("mixed.glb");
    let mut doc = AnimationDocument::from_bytes(path, weapons()).unwrap();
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
    use crate::{data::{ContentItem, ContentKind, ContentSpan}, request::GlbTreeSelection};
    let path = Path::new("gaps.glb");
    let mut doc = AnimationDocument::from_bytes(path, weapons()).unwrap();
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

#[test]
fn overlapping_ranges_expand_only_once_and_cancel_without_partial_results() {
    use crate::data::{ContentItem, ContentKind, ContentSpan};
    use std::cell::Cell;
    let doc = AnimationDocument::from_bytes(Path::new("weapons.glb"), weapons()).unwrap();
    let range = ContentSpan { kind: ContentKind::Node, first:0, last:2 };
    let mut spans = vec![range; 512];
    spans.push(ContentSpan { first:1, ..range });
    let checks = Cell::new(0);
    let rows = doc.resolve_content_checked(&spans, || {
        checks.set(checks.get()+1);
        false
    }).unwrap();
    assert_eq!(rows, (0..3).map(|id| ContentItem { kind:ContentKind::Node, id }).collect::<Vec<_>>());
    assert!(checks.get() < spans.len() + 20, "重复区间不应重复展开");
    assert!(doc.resolve_content_cancellable(&spans, &AtomicBool::new(true)).is_err());
    let remaining = Cell::new(4);
    assert!(doc.resolve_content_checked(&[range], || {
        remaining.set(remaining.get()-1);
        remaining.get() == 0
    }).is_err());
    spans.push(ContentSpan { last:3, ..range });
    assert!(doc.resolve_content(&spans).is_err());
}

#[test]
fn moving_the_same_sword_still_detaches_only_the_moved_subtree() {
    let doc = AnimationDocument::from_glb_bytes(Path::new("武器.glb"), weapons()).unwrap();
    let mut source = (*doc.structure_snapshot().unwrap()).clone();
    let mut destination = source.clone();
    let parent = GlbParent::Scene(0);
    let inserted = source.transfer_node_to(0, &mut destination, parent).unwrap();
    assert_eq!(source.children(parent).unwrap().iter().map(|n| n.index).collect::<Vec<_>>(), [2]);
    let child = destination.children(GlbParent::Node(inserted)).unwrap().remove(0);
    assert_eq!(destination.node_world_matrix(child.index).unwrap(), doc.structure_snapshot().unwrap().node_world_matrix(1).unwrap());
    assert_eq!(doc.structure_snapshot().unwrap().children(parent).unwrap().len(), 2);
}

#[test]
fn copied_objects_reject_split_animation_and_cancel_atomically() {
    let temp = TemporaryDirectory::new();
    let doc = AnimationDocument::from_glb_bytes(&temp.0.join("武器.glb"), weapons()).unwrap();
    let source = doc.structure_snapshot().unwrap();
    for (roots, cancelled) in [(&[0][..], false), (&[0,2][..], true)] {
        let mut target = (*source).clone();
        let before = target.encode().unwrap();
        assert!(target.copy_subtrees_from(&source, roots, GlbParent::Scene(0), &temp.0,
            &AtomicBool::new(cancelled)).is_err());
        assert_eq!(target.encode().unwrap(), before);
        assert_eq!(source.encode().unwrap(), doc.encode().unwrap());
    }
}
