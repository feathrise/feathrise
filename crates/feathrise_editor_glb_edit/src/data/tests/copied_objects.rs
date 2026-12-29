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
