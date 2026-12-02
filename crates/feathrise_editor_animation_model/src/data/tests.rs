//! 内存 GLB 与隔离临时文件覆盖保真、共享 sampler、三次切线和磁盘并发保护。

#[cfg(test)]
mod clip_timing;
#[cfg(test)]
mod morph;

use super::{
    reader::{BIN_CHUNK, JSON_CHUNK},
    types::*,
    writer::encode_chunks,
};
use serde_json::{Value, json};
use std::{
    path::{Path, PathBuf},
    sync::{
        Arc,
        atomic::{AtomicU64, Ordering},
    },
};

fn fixture_parts() -> (Value, Vec<u8>) {
    let values = [0.0f32, 2.0, 0.0, 0.0, 0.0, 2.0, 4.0, 6.0, 0.0, 1.0];
    let mut binary: Vec<u8> = values
        .iter()
        .flat_map(|value| value.to_le_bytes())
        .collect();
    binary.extend_from_slice(&[0xde, 0xad, 0xbe, 0xef]); // 未被任何 accessor 引用的数据也必须保留。
    let json = json!({
        "asset": { "version": "2.0", "generator": "动画编辑回归" },
        "extras": { "untouched": [1, "作者数据", {"future": true}] },
        "buffers": [{"byteLength": binary.len()}],
        "bufferViews": [
            {"buffer": 0, "byteOffset": 0, "byteLength": 8},
            {"buffer": 0, "byteOffset": 8, "byteLength": 24},
            {"buffer": 0, "byteOffset": 32, "byteLength": 8}
        ],
        "accessors": [
            {"bufferView": 0, "componentType": 5126, "count": 2, "type": "SCALAR", "min": [0], "max": [2]},
            {"bufferView": 1, "componentType": 5126, "count": 2, "type": "VEC3"},
            {"bufferView": 2, "componentType": 5126, "count": 2, "type": "SCALAR"}
        ],
        "nodes": [
            {"name": "骨架", "children": [1], "translation": [0, 1, 0]},
            {"name": "骨骼", "translation": [0, 0, 1]}
        ],
        "animations": [
            {"name": "挥剑", "extras": {"retain": "clip"},
             "channels": [
                {"sampler": 0, "target": {"node": 0, "path": "translation"}, "extras": {"retain": "channel"}},
                {"sampler": 0, "target": {"node": 1, "path": "scale"}},
                {"sampler": 1, "target": {"node": 0, "path": "weights"}}
             ],
             "samplers": [
                {"input": 0, "output": 1, "interpolation": "LINEAR", "extras": {"retain": "sampler"}},
                {"input": 0, "output": 2, "interpolation": "STEP"}
             ]},
            {"name": "待机", "channels": [{"sampler": 0, "target": {"node": 0, "path": "translation"}}],
             "samplers": [{"input": 0, "output": 1}]}
        ]
    });
    (json, binary)
}

fn glb(json: &Value, binary: &[u8]) -> Vec<u8> {
    encode_chunks(
        &[
            Chunk {
                kind: JSON_CHUNK,
                bytes: Arc::from([]),
            },
            Chunk {
                kind: BIN_CHUNK,
                bytes: Arc::from([]),
            },
            Chunk {
                kind: 0x44434241,
                bytes: Arc::from([9, 8, 7, 6]),
            },
        ],
        json,
        binary,
    )
    .expect("夹具编码")
}

fn fixture() -> AnimationDocument {
    let (json, binary) = fixture_parts();
    AnimationDocument::from_bytes(Path::new("fixture.glb"), glb(&json, &binary))
        .expect("合法动画夹具")
}

pub fn test_document() -> AnimationDocument {
    fixture()
}

pub fn test_scene(json: &Value) -> AnimationDocument {
    AnimationDocument::from_bytes(Path::new("humanoid.glb"), glb(json, &[]))
        .expect("人形骨架场景夹具")
}

#[test]
fn preview_joins_skin_bones_without_linking_the_scene_root() {
    for with_mesh in [false, true] {
        let mut root = json!({"children": [1]});
        let mut skins = vec![json!({"joints": [1, 2]})];
        if with_mesh {
            root["mesh"] = json!(0);
            root["skin"] = json!(0);
            skins.push(json!({"joints": [3]})); // 另一场景的蒙皮不参与当前模型预览。
        }
        let document = test_scene(&json!({
            "asset": {"version": "2.0"},
            "scenes": [{"nodes": [0]}, {"nodes": [3]}],
            "nodes": [root, {"children": [2]}, {}, {}],
            "skins": skins,
        }));
        assert_eq!(&*document.skin_preview_topology(), &[
            PreviewJoint { node: 1, parent: None },
            PreviewJoint { node: 2, parent: Some(0) },
        ]);
    }
}

/// 两根骨骼都有平移通道，重排后旧数字索引仍可匹配另一骨骼，用于拒绝串骨骼粘贴。
pub fn clipboard_document(reordered: bool) -> AnimationDocument {
    let (mut json, binary) = fixture_parts();
    json["animations"][0]["channels"][1]["target"]["path"] = json!("translation");
    if reordered {
        json["nodes"].as_array_mut().unwrap().swap(0, 1);
        json["nodes"][1]["children"] = json!([0]);
        for clip in json["animations"].as_array_mut().unwrap() {
            for channel in clip["channels"].as_array_mut().unwrap() {
                let node = channel["target"]["node"].as_u64().unwrap();
                channel["target"]["node"] = json!(1 - node);
            }
        }
    }
    AnimationDocument::from_bytes(Path::new("fixture.glb"), glb(&json, &binary))
        .expect("同源节点重排夹具")
}

#[cfg(test)]
fn cubic() -> Channel {
    Channel {
        node: 0,
        path: "translation".into(),
        node_name: "骨架".into(),
        interpolation: "CUBICSPLINE".into(),
        source_index: 0,
        keys: vec![
            Keyframe {
                time: 0.0,
                value: vec![0.0, 0.0, 0.0],
                in_tangent: vec![0.0; 3],
                out_tangent: vec![2.0, 1.0, -1.0],
            },
            Keyframe {
                time: 2.0,
                value: vec![3.0, 1.0, 4.0],
                in_tangent: vec![1.0, 0.0, 2.0],
                out_tangent: vec![0.0; 3],
            },
        ],
    }
}

#[test]
fn reads_nodes_all_clips_and_preserves_unsupported_channels() {
    let mut doc = fixture();
    assert_eq!(doc.clips.len(), 2);
    assert_eq!(doc.clips[0].channels.len(), 2);
    assert_eq!(doc.nodes[1].parent, Some(0));
    assert_eq!(doc.nodes[0].translation, [0.0, 1.0, 0.0]);
    assert_eq!(doc.clips[0].duration(), 2.0);
    assert_eq!(doc.clips[0].channels[0].sample(1.0), [1.0, 2.0, 3.0]);
    assert!(
        doc.warnings
            .iter()
            .any(|warning| warning.contains("weights"))
    );
    assert_eq!(doc.encode().expect("原样编码"), doc.source.bytes.as_ref());
    doc.clips.reverse();
    assert_eq!(doc.encode().expect("按来源索引编码"), doc.source.bytes.as_ref());
}

#[test]
fn edited_channel_appends_data_without_changing_other_clips_or_shared_sampler() {
    let mut doc = fixture();
    let original = doc.source.clone();
    doc.clips[0].channels[0]
        .insert_key(1.0, vec![7.0, 8.0, 9.0])
        .expect("插入");
    doc.clips[0].name = "挥剑修订".into();
    let bytes = doc.encode().expect("追加编码");
    let reloaded = AnimationDocument::from_bytes(Path::new("fixture.glb"), bytes).expect("重载");
    assert_eq!(reloaded.clips[0].channels[0].keys[1].value, [7.0, 8.0, 9.0]);
    assert_eq!(reloaded.clips[0].name, "挥剑修订");
    assert_eq!(
        reloaded.clips[0].channels[1],
        original.original_clips[0].channels[1]
    );
    assert_eq!(
        &reloaded.source.buffers[0][..original.buffers[0].len()],
        original.buffers[0].as_ref()
    );
    assert_eq!(
        reloaded.source.json["animations"][1],
        original.json["animations"][1]
    );
    assert_eq!(
        reloaded.source.json["animations"][0]["channels"][2],
        original.json["animations"][0]["channels"][2]
    );
    assert_eq!(
        reloaded.source.json["animations"][0]["samplers"][0],
        original.json["animations"][0]["samplers"][0]
    );
    assert_eq!(
        reloaded.source.json["animations"][0]["channels"][0]["extras"],
        original.json["animations"][0]["channels"][0]["extras"]
    );
    assert_eq!(
        reloaded.source.json["animations"][0]["samplers"][2]["extras"],
        original.json["animations"][0]["samplers"][0]["extras"]
    );
    assert_eq!(reloaded.source.json["extras"], original.json["extras"]);
    assert_eq!(reloaded.source.chunks[2].bytes.as_ref(), [9, 8, 7, 6]);
}

#[test]
fn new_clip_round_trips_with_original_clips_and_can_be_undone_after_save() {
    use crate::resources::Edit;

    let directory = TemporaryDirectory::new();
    let path = directory.0.join("model.glb");
    let (json, binary) = fixture_parts();
    let original_bytes = glb(&json, &binary);
    std::fs::write(&path, &original_bytes).unwrap();
    let mut draft = AnimationDocument::load(&path).unwrap();
    let creation = Edit::AppendClip(Arc::new(draft.create_clip().unwrap()));
    assert_eq!(creation.target(), (2, 0));
    creation.apply(&mut draft, true).unwrap();
    assert_eq!(std::fs::read(&path).unwrap(), original_bytes);
    let clip = &mut draft.clips[2];
    assert_eq!(clip.channels.len(), 6);
    assert_eq!(clip.duration(), 1.0);
    clip.channels[0].insert_key(0.5, vec![1.0, 2.0, 3.0]).unwrap();

    let mut saved = draft.save_rebased(&path).unwrap();
    let disk = AnimationDocument::load(&path).unwrap();
    assert_eq!(disk.source.json["animations"][0], json["animations"][0]);
    assert_eq!(disk.source.json["animations"][1], json["animations"][1]);
    assert_eq!(disk.source.json["extras"], json["extras"]);
    assert_eq!(&disk.source.buffers[0][..binary.len()], binary.as_slice());
    assert_eq!(disk.source.chunks[2].bytes.as_ref(), [9, 8, 7, 6]);
    assert_eq!(disk.clips[2].channels[0].keys[1].value, [1.0, 2.0, 3.0]);

    // 新进程视磁盘文件为自身基线，不能删除任何既有片段。
    let mut reopened = disk;
    reopened.clips.pop();
    assert!(reopened.encode().is_err());
    creation.apply(&mut saved, false).unwrap();
    let mut restored = saved.save_rebased(&path).unwrap();
    assert_eq!(restored.source.json["animations"], json["animations"]);
    creation.apply(&mut restored, true).unwrap();
    assert_eq!(restored.save_rebased(&path).unwrap().clips.len(), 3);
}

#[test]
fn instance_material_slot_preserves_shared_geometry_other_primitives_and_animation_history() {
    use crate::{data::MaterialSlot, resources::Edit};
    let directory = TemporaryDirectory::new();
    let path = directory.0.join("instances.glb");
    let (mut json, binary) = fixture_parts();
    json["nodes"][0]["mesh"] = json!(0);
    json["nodes"][1]["mesh"] = json!(0);
    json["meshes"] = json!([{"extras":{"keep":true},"primitives":[{"attributes":{"POSITION":1}},{"attributes":{"POSITION":1},"material":0}]}]);
    json["materials"] = json!([{"name":"原材质"},{"name":"新材质"}]);
    let original_bytes = glb(&json, &binary);
    std::fs::write(&path, &original_bytes).unwrap();
    let mut draft = AnimationDocument::load(&path).unwrap();
    let first = MaterialSlot { node: 0, primitive: 0 };
    let sibling = MaterialSlot { node: 0, primitive: 1 };
    let neighbor = MaterialSlot { node: 1, primitive: 0 };
    assert_eq!(draft.slot_material(first), Some(None));
    assert!(draft.plan_material(sibling, 0).is_err());
    assert!(draft.plan_material(first, 5).is_err());
    assert!(draft.plan_material(MaterialSlot { node: 20, primitive: 0 }, 1).is_err());
    let change = Edit::MaterialSlot(draft.plan_material(first, 1).unwrap());
    let clip = Edit::AppendClip(Arc::new(draft.create_clip().unwrap()));
    clip.apply(&mut draft, true).unwrap();
    change.apply(&mut draft, true).unwrap();
    assert_eq!(std::fs::read(&path).unwrap(), original_bytes);
    let mut saved = draft.save_rebased(&path).unwrap();
    let disk = AnimationDocument::load(&path).unwrap();
    assert_eq!((disk.slot_material(first),disk.slot_material(sibling),disk.slot_material(neighbor)), (Some(Some(1)),Some(Some(0)),Some(None)));
    assert_eq!(disk.source.json["meshes"][0], json["meshes"][0]);
    assert_eq!(disk.source.json["meshes"][1]["primitives"][0]["attributes"], json["meshes"][0]["primitives"][0]["attributes"]);
    assert_eq!(disk.source.json["nodes"][1]["mesh"],0);
    assert_eq!(disk.source.json["animations"][0], json["animations"][0]);
    assert_eq!(disk.clips.len(),3);
    assert_eq!(&disk.source.buffers[0][..binary.len()], &binary);
    change.apply(&mut saved, false).unwrap();
    let mut restored = saved.save_rebased(&path).unwrap();
    assert_eq!(restored.source.json["nodes"], json["nodes"]);
    assert_eq!(restored.source.json["meshes"], json["meshes"]);
    assert_eq!(restored.clips.len(),3);
    change.apply(&mut restored,true).unwrap();
    assert_eq!(restored.save_rebased(&path).unwrap().source.json["meshes"].as_array().unwrap().len(),2);
}

#[test]
fn zero_clip_material_edit_handles_save_conflicts_and_undo_before_first_save() {
    use crate::{data::MaterialSlot, resources::Edit};
    let directory = TemporaryDirectory::new();
    let path = directory.0.join("shape.glb");
    let (mut json, binary) = fixture_parts();
    json.as_object_mut().unwrap().remove("animations");
    json["nodes"][0]["mesh"] = json!(0);
    json["meshes"] = json!([{"primitives":[{"attributes":{"POSITION":1},"material":0}]}]);
    json["materials"] = json!([{},{}]);
    let original = glb(&json, &binary);
    std::fs::write(&path, &original).unwrap();
    let mut doc = AnimationDocument::load(&path).unwrap();
    let edit = Edit::MaterialSlot(doc.plan_material(MaterialSlot {node:0, primitive:0}, 1).unwrap());
    edit.apply(&mut doc, true).unwrap();
    edit.apply(&mut doc, false).unwrap();
    assert_eq!(doc.encode().unwrap(),original);
    edit.apply(&mut doc, true).unwrap();
    let encoded = AnimationDocument::from_bytes(&path, doc.encode().unwrap()).unwrap();
    assert_eq!(encoded.source.json["meshes"].as_array().unwrap().len(),1);
    assert_eq!(encoded.source.json["nodes"][0]["mesh"],0);
    assert_eq!(encoded.source.buffers[0].as_ref(),binary);
    assert_eq!(encoded.source.chunks[2].bytes.as_ref(),[9,8,7,6]);
    let mut external = json.clone();
    external["extras"]["external"] = json!(true);
    let changed = glb(&external,&binary);
    std::fs::write(&path,&changed).unwrap();
    assert!(doc.save_rebased(&path).is_err());
    assert_eq!(std::fs::read(&path).unwrap(),changed);
}

#[test]
fn clip_management_round_trips_raw_records_and_reindexes_disk_selection() {
    use crate::request::SourceAnimationClip;
    use crate::resources::{Edit, Session};

    let directory = TemporaryDirectory::new();
    let path = directory.0.join("managed.glb");
    let (mut json, binary) = fixture_parts();
    json["animations"][0]["extras"] = json!({"retain": "clip", "feathrise_scene_animation": true,
        "feathrise_clip_id": "original-scene-clip", "feathrise_autoplay": true, "feathrise_playback": "loop"});
    let initial = glb(&json, &binary);
    std::fs::write(&path, &initial).unwrap();
    let mut document = AnimationDocument::load(&path).unwrap();
    assert!(document.renamed_clip_name(1, "  ").is_err());
    assert!(document.renamed_clip_name(1, "挥剑").is_err());
    assert!(document.renamed_clip_name(1, "收\n势").is_err());
    let name = document.renamed_clip_name(1, " 收势 ").unwrap();
    let rename = Edit::RenameClip { clip: 1, id: 1, before: "待机".into(), after: name };
    rename.apply(&mut document, true).unwrap();
    assert!(document.disk_clip_name_matches(1, "待机"));
    assert!(!document.disk_clip_name_matches(1, "收势"));
    let snapshot = document.duplicate_clip(0).unwrap();
    let copy = Edit::ClipSlot { position: 2, snapshot, insert_forward: true };
    copy.apply(&mut document, true).unwrap();
    let snapshot = document.snapshot_clip(0).unwrap();
    let delete = Edit::ClipSlot { position: 0, snapshot, insert_forward: false };
    delete.apply(&mut document, true).unwrap();
    assert_eq!(std::fs::read(&path).unwrap(), initial);

    let mut saved = document.save_rebased(&path).unwrap();
    let disk = AnimationDocument::load(&path).unwrap();
    let mut expected = json["animations"][0].clone();
    expected["name"] = json!("挥剑 副本");
    let copy_id = disk.clip_extra(1, "feathrise_clip_id").and_then(Value::as_str).unwrap();
    assert!(copy_id.starts_with("scene-clip-") && copy_id != "original-scene-clip");
    expected["extras"]["feathrise_clip_id"] = json!(copy_id);
    expected["extras"]["feathrise_autoplay"] = json!(false);
    assert_eq!(disk.source.json["animations"][1], expected, "权重通道、共享 sampler 和 extras 都随片段复制");
    assert_eq!(disk.clips[0].name, "收势");
    assert_eq!(disk.source.json["nodes"], json["nodes"]);
    assert_eq!(disk.source.buffers[0].as_ref(), binary.as_slice());
    assert_eq!(disk.source.chunks[2].bytes.as_ref(), [9, 8, 7, 6]);
    let session = Session::new(saved.clone());
    assert!(saved.disk_clip_name_matches(0, "收势"));
    assert_eq!(session.document.clips[session.clip_from_source(0).unwrap()].source_index, 1);
    assert_eq!(session.document.clips[session.clip_from_source(1).unwrap()].source_index, 2);
    assert_eq!(session.clip_from_source(2), None);
    // 同一个数字可表示两个不同的片段，场景树冻结来源后按原意选中，过期的名字不能串选。
    assert_eq!(SourceAnimationClip::Disk(1).position(&session, "挥剑 副本"), Some(1));
    assert_eq!(SourceAnimationClip::Draft(1).position(&session, "收势"), Some(0));
    assert_eq!(SourceAnimationClip::Draft(1).position(&session, "待机"), None);

    // 保存后仍可将已从磁盘清除的原片段及未识别通道恢复。
    delete.apply(&mut saved, false).unwrap();
    let mut saved = saved.save_rebased(&path).unwrap();
    assert_eq!(saved.source.json["animations"][0], json["animations"][0]);
    copy.apply(&mut saved, false).unwrap();
    rename.apply(&mut saved, false).unwrap();
    saved.save(&path).unwrap();
    assert_eq!(std::fs::read(&path).unwrap(), initial);
}

#[test]
fn deleting_every_clip_allows_save_then_new_clip_without_reusing_identity() {
    use crate::resources::{Edit, Session};

    let directory = TemporaryDirectory::new();
    let path = directory.0.join("empty-motion.glb");
    let (json, binary) = fixture_parts();
    std::fs::write(&path, glb(&json, &binary)).unwrap();
    let mut document = AnimationDocument::load(&path).unwrap();
    for position in [1, 0] {
        let snapshot = document.snapshot_clip(position).unwrap();
        Edit::ClipSlot { position, snapshot, insert_forward: false }.apply(&mut document, true).unwrap();
    }
    let mut saved = document.save_rebased(&path).unwrap();
    assert!(saved.source.json.get("animations").is_none());
    assert!(AnimationDocument::load(&path).unwrap().clips.is_empty());
    let clip = saved.create_clip().unwrap();
    assert_eq!(clip.source_index, 2);
    Edit::AppendClip(Arc::new(clip)).apply(&mut saved, true).unwrap();
    let session = Session::new(saved.save_rebased(&path).unwrap());
    assert_eq!(session.clip_from_source(0), Some(0));
    assert_eq!(session.document.clips[0].source_index, 2);
}

#[test]
fn appended_pose_track_can_be_undone_and_saved_without_moving_original_channels() {
    use crate::{resources::Edit, types::PoseProperty};

    let directory = TemporaryDirectory::new();
    let path = directory.0.join("sparse.glb");
    let (json, binary) = fixture_parts();
    std::fs::write(&path, glb(&json, &binary)).unwrap();
    let mut document = AnimationDocument::load(&path).unwrap();
    let original = &document.clips[0];
    let mut appended = document.create_pose_tracks(original, &[(1, PoseProperty::Rotation)]).unwrap();
    assert_eq!(appended[0].source_index, 3, "原文件中的权重通道保留位置");
    appended[0].insert_key(0.5, vec![0.0, 0.0, 1.0, 0.0]).unwrap();
    let mut translation = original.channels[0].clone();
    translation.insert_key(0.5, vec![3.0, 2.0, 1.0]).unwrap();
    let change = Edit::Channels {
        clip: 0,
        duration: None,
        preserve_pose_bone: true,
        values: Arc::new(vec![(0, original.channels[0].keys.clone(), translation.keys)]),
        appended: appended.into(),
        first_appended: original.channels.len(),
    };
    change.apply(&mut document, true).unwrap();
    let mut saved = document.save_rebased(&path).unwrap();
    let reopened = AnimationDocument::load(&path).unwrap();
    assert_eq!(reopened.clips[0].channels, document.clips[0].channels);
    assert_eq!(reopened.source.json["animations"][0]["channels"][2], json["animations"][0]["channels"][2]);

    change.apply(&mut saved, false).unwrap();
    let mut restored = saved.save_rebased(&path).unwrap();
    assert_eq!(AnimationDocument::load(&path).unwrap().clips[0].channels, fixture().clips[0].channels);
    assert_eq!(restored.source.json["animations"][0]["channels"].as_array().unwrap().len(), 3);
    change.apply(&mut restored, true).unwrap();
    restored.save_rebased(&path).unwrap();
    assert_eq!(AnimationDocument::load(&path).unwrap().clips[0].channels, reopened.clips[0].channels);
}

#[test]
fn first_clip_uses_scene_skin_joints_and_adds_a_bin_chunk_to_a_bare_glb() {
    let source = json!({
        "asset": {"version": "2.0"},
        "scenes": [{"nodes": [0]}],
        "nodes": [{"children": [1, 2]}, {"translation": [0, 1, 0]}, {}],
        "skins": [{"joints": [1]}],
    });
    let chunks = [
        Chunk {kind: JSON_CHUNK, bytes: Arc::from([])},
        Chunk {kind: 0x44434241, bytes: Arc::from([9, 8, 7, 6])},
    ];
    let path = Path::new("skeleton.glb");
    for original_bin in [b"".as_slice(), b"tail".as_slice()] {
        let bytes = encode_chunks(&chunks, &source, original_bin).unwrap();
        let mut draft = AnimationDocument::from_bytes(path, bytes).unwrap();
        let clip = draft.create_clip().unwrap();
        assert_eq!(clip.channels.len(), 3);
        assert!(clip.channels.iter().all(|channel| channel.node == 1));
        assert_eq!(clip.channels[0].keys[0].value, [0.0, 1.0, 0.0]);
        draft.clips.push(clip);

        let reopened = AnimationDocument::from_bytes(path, draft.encode().unwrap()).unwrap();
        assert_eq!(reopened.source.chunks[1].kind, BIN_CHUNK);
        assert!(reopened.source.chunks[1].bytes.starts_with(original_bin));
        assert_eq!(reopened.source.chunks[2].bytes.as_ref(), [9, 8, 7, 6]);
        assert_eq!(reopened.source.json["nodes"], source["nodes"]);
        assert_eq!(reopened.clips[0].duration(), 1.0);
        assert_eq!(reopened.clips[0].channels.len(), 3);
    }
}

#[test]
fn cubic_insert_preserves_curve_and_move_delete_carry_full_tangents() {
    let mut channel = cubic();
    let expected: Vec<_> = (0..=20)
        .map(|index| channel.sample(index as f32 * 0.1))
        .collect();
    let sampled = channel.sample(0.75);
    let inserted = channel.insert_key(0.75, sampled).expect("插入三次帧");
    assert_eq!(inserted, 1);
    for (index, expected) in expected.iter().enumerate() {
        for (actual, expected) in channel.sample(index as f32 * 0.1).iter().zip(expected) {
            assert!(
                (actual - expected).abs() < 0.00001,
                "细分应保留 Hermite 曲线"
            );
        }
    }
    let inserted_key = channel.keys[inserted].clone();
    let moved = channel.move_key(inserted, 3.0).expect("跨过末帧重排");
    assert_eq!(moved, 2);
    assert_eq!(channel.keys[moved].in_tangent, inserted_key.in_tangent);
    assert_eq!(channel.keys[moved].out_tangent, inserted_key.out_tangent);
    assert!(channel.move_key(moved, 2.0).is_err());
    channel.delete_key(moved).expect("删除");
    assert_eq!(channel.keys.len(), 2);
    assert_eq!(channel.keys[0].out_tangent, [2.0, 1.0, -1.0]);
}

#[test]
fn cubic_roundtrip_keeps_triplet_order_and_interpolation() {
    let mut doc = fixture();
    doc.clips[0].channels[0] = cubic();
    doc.clips[0].channels[0]
        .insert_key(0.5, vec![1.0, 2.0, 3.0])
        .expect("插入");
    let reloaded =
        AnimationDocument::from_bytes(Path::new("fixture.glb"), doc.encode().expect("编码"))
            .expect("读取");
    assert_eq!(reloaded.clips[0].channels[0], doc.clips[0].channels[0]);
}

#[test]
fn tangent_preview_matches_saved_position_and_scale_on_each_axis() {
    for track in [0, 1] {
        for axis in 0..3 {
            for outgoing in [false, true] {
                let mut doc = fixture();
                let channel = &mut doc.clips[0].channels[track];
                channel.interpolation = "CUBICSPLINE".into();
                channel.keys = cubic().keys;
                let index = usize::from(!outgoing);
                let time = (channel.keys[0].time + channel.keys[1].time)*0.5;
                let original = channel.sample(time);
                let preview = channel.preview_tangent(index,axis,outgoing,12.0).unwrap();
                let key = &mut channel.keys[index];
                if outgoing { key.out_tangent[axis]=12.0; } else { key.in_tangent[axis]=12.0; }
                let saved = AnimationDocument::from_bytes(Path::new("curve.glb"),doc.encode().unwrap()).unwrap();
                let sampled = saved.clips[0].channels[track].sample(time);
                assert_eq!(sampled,preview.sample(time));
                assert_ne!(sampled[axis],original[axis]);
                assert_eq!(sampled[(axis+1)%3],original[(axis+1)%3]);
            }
        }
    }
}

#[test]
fn quaternion_linear_uses_shortest_spherical_path_and_step_holds_previous() {
    let mut channel = fixture().clips.remove(0).channels.remove(0);
    channel.path = "rotation".into();
    channel.keys[0].value = vec![0.0, 0.0, 0.0, 1.0];
    channel.keys[1].value = vec![0.0, 1.0, 0.0, 0.0];
    let midpoint = channel.sample(1.0);
    assert!((midpoint[1].abs() - std::f32::consts::FRAC_1_SQRT_2).abs() < 0.00001);
    assert!((midpoint[3].abs() - std::f32::consts::FRAC_1_SQRT_2).abs() < 0.00001);
    channel.set_interpolation("STEP").expect("阶梯");
    assert_eq!(channel.sample(1.99), [0.0, 0.0, 0.0, 1.0]);
    assert_eq!(channel.sample(2.0), [0.0, 1.0, 0.0, 0.0]);
    channel
        .insert_key(1.0, vec![0.0, 2.0, 0.0, 2.0])
        .expect("归一化插入");
    assert!(
        (channel.keys[1]
            .value
            .iter()
            .map(|value| value * value)
            .sum::<f32>()
            - 1.0)
            .abs()
            < 0.00001
    );
}

#[test]
fn invalid_timestamps_components_and_last_key_are_rejected_without_mutation() {
    let mut channel = cubic();
    let original = channel.clone();
    assert!(channel.insert_key(f32::NAN, vec![0.0; 3]).is_err());
    assert!(channel.insert_key(1.0, vec![0.0; 2]).is_err());
    assert!(channel.move_key(0, 2.0).is_err());
    assert_eq!(channel, original);
    channel.delete_key(1).expect("保留一帧");
    assert!(channel.delete_key(0).is_err());
    channel.keys[0].time = -1.0;
    assert!(channel.validate().is_err());
    channel.keys[0].time = 0.0;
    channel.keys[0].out_tangent.pop();
    assert!(channel.validate().is_err());
}

#[test]
fn strided_float_accessor_is_read_using_declared_offsets() {
    let (mut json, mut binary) = fixture_parts();
    binary.truncate(8);
    for values in [[1.0f32, 2.0, 3.0, 999.0], [4.0f32, 5.0, 6.0, 999.0]] {
        binary.extend(values.iter().flat_map(|value| value.to_le_bytes()));
    }
    json["buffers"][0]["byteLength"] = json!(binary.len());
    json["bufferViews"][1]["byteStride"] = json!(16);
    json["bufferViews"][1]["byteLength"] = json!(32);
    json["animations"][0]["channels"]
        .as_array_mut()
        .expect("数组")
        .pop();
    let doc = AnimationDocument::from_bytes(Path::new("strided.glb"), glb(&json, &binary))
        .expect("步长读取");
    assert_eq!(doc.clips[0].channels[0].keys[0].value, [1.0, 2.0, 3.0]);
    assert_eq!(doc.clips[0].channels[0].keys[1].value, [4.0, 5.0, 6.0]);
}

#[test]
fn malformed_bounds_and_sparse_accessors_are_read_only_channels() {
    let (mut json, binary) = fixture_parts();
    json["accessors"][1]["count"] = json!(usize::MAX);
    let doc = AnimationDocument::from_bytes(Path::new("overflow.glb"), glb(&json, &binary))
        .expect("保留坏通道");
    assert!(doc.clips[0].channels.is_empty());
    assert!(doc.warnings.iter().any(|warning| warning.contains("溢出")));
    json["accessors"][1]["count"] = json!(2);
    json["accessors"][1]["sparse"] = json!({"count": 1});
    let doc = AnimationDocument::from_bytes(Path::new("sparse.glb"), glb(&json, &binary))
        .expect("保留 sparse");
    assert!(
        doc.warnings
            .iter()
            .any(|warning| warning.contains("sparse"))
    );
}

#[test]
fn invalid_glb_header_truncation_and_cyclic_hierarchy_are_rejected() {
    let (mut json, binary) = fixture_parts();
    let mut bytes = glb(&json, &binary);
    bytes.pop();
    assert!(AnimationDocument::from_bytes(Path::new("truncated.glb"), bytes).is_err());
    json["nodes"][1]["children"] = json!([0]);
    assert!(AnimationDocument::from_bytes(Path::new("cycle.glb"), glb(&json, &binary)).is_err());
}

pub struct TemporaryDirectory(pub PathBuf);

impl TemporaryDirectory {
    pub fn new() -> Self {
        static COUNTER: AtomicU64 = AtomicU64::new(0);
        let path = std::env::temp_dir().join(format!(
            "rpg-animation-data-{}-{}",
            std::process::id(),
            COUNTER.fetch_add(1, Ordering::Relaxed)
        ));
        std::fs::create_dir(&path).expect("创建隔离目录");
        Self(path)
    }
}

impl Drop for TemporaryDirectory {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

pub fn write_directory_clip_fixture(path: &Path, second_name: &str) {
    let (mut json, binary) = fixture_parts();
    json["animations"][1]["name"] = json!(second_name);
    std::fs::write(path, glb(&json, &binary)).expect("写目录动作夹具");
}

#[test]
fn atomic_save_reopens_and_rejects_external_edits() {
    let directory = TemporaryDirectory::new();
    let path = directory.0.join("动作.glb");
    let (json, binary) = fixture_parts();
    std::fs::write(&path, glb(&json, &binary)).expect("写夹具");
    let mut doc = AnimationDocument::load(&path).expect("读取");
    doc.clips[0].channels[0].keys[1].value[0] = 42.0;
    doc.save(&path).expect("原子保存");
    let mut reloaded = AnimationDocument::load(&path).expect("重载");
    assert_eq!(reloaded.clips[0].channels[0].keys[1].value[0], 42.0);
    assert_eq!(std::fs::read_dir(&directory.0).expect("目录").count(), 1);
    reloaded.clips[0].channels[0].keys[1].value[0] = 99.0;
    let external = b"Blender concurrent export";
    std::fs::write(&path, external).expect("模拟外部导出");
    let error = reloaded.save(&path).expect_err("拒绝过期文档");
    assert!(error.contains("外部修改"));
    assert_eq!(std::fs::read(&path).expect("检查原字节"), external);
}

#[test]
fn external_gltf_reads_all_channels_and_explicitly_refuses_writeback() {
    let directory = TemporaryDirectory::new();
    let path = directory.0.join("动作.gltf");
    let (mut json, binary) = fixture_parts();
    json["buffers"][0]["uri"] = json!("animation.bin");
    std::fs::write(directory.0.join("animation.bin"), binary).expect("外置 BIN");
    std::fs::write(&path, serde_json::to_vec(&json).expect("JSON")).expect("GLTF");
    let doc = AnimationDocument::load(&path).expect("读取 GLTF");
    assert!(doc.read_only);
    assert_eq!(doc.clips[0].channels.len(), 2);
    assert!(
        doc.save(&path)
            .expect_err("拒绝写回外置 GLTF")
            .contains("仅可查看")
    );
}

#[test]
fn save_rebased_keeps_unused_cubic_tangents_for_undo_without_reappending_data() {
    let directory = TemporaryDirectory::new();
    let path = directory.0.join("三次插值.glb");
    let (json, binary) = fixture_parts();
    std::fs::write(&path, glb(&json, &binary)).expect("写夹具");
    let mut cubic_doc = AnimationDocument::load(&path).expect("读取");
    cubic_doc.clips[0].channels[0] = cubic();
    let mut document = cubic_doc.save_rebased(&path).expect("保存原三次曲线");
    assert!(
        Arc::ptr_eq(&cubic_doc.source_identity, &document.source_identity),
        "原子保存后骨骼身份不变，应保留既有剪贴板的同源资格"
    );
    let original = document.clips[0].channels[0].clone();
    document.clips[0].channels[0]
        .set_interpolation("LINEAR")
        .expect("切为线性");
    let mut saved = document
        .save_rebased(&path)
        .expect("保存线性但保留作者切线");
    let disk_bytes = std::fs::read(&path).expect("读取已保存字节");
    assert_eq!(saved.clips[0].channels[0].keys, original.keys);
    assert_eq!(
        saved.encode().expect("没有新修改"),
        disk_bytes,
        "作者隐藏切线已作为新基线，不重复追加 accessor"
    );
    // 独立重新加载文件确实没有这些切线；保存后的编辑会话必须保有它们，撤销才不会变成零切线。
    let disk_only = AnimationDocument::load(&path).expect("独立磁盘加载");
    assert!(
        !Arc::ptr_eq(&saved.source_identity, &disk_only.source_identity),
        "独立重新解析必须建立新身份，不能仅凭相同路径或字节复用节点编号"
    );
    assert!(
        disk_only.clips[0].channels[0].keys[0]
            .out_tangent
            .is_empty()
    );
    saved.clips[0].channels[0]
        .set_interpolation("CUBICSPLINE")
        .expect("模拟撤销插值切换");
    assert_eq!(saved.clips[0].channels[0], original);
    for time in [0.25, 0.75, 1.25, 1.75] {
        assert_eq!(
            saved.clips[0].channels[0].sample(time),
            original.sample(time)
        );
    }
    let restored = saved.save_rebased(&path).expect("保存撤销后的原三次曲线");
    assert_eq!(restored.clips[0].channels[0], original);
    let reloaded = AnimationDocument::load(&path).expect("磁盘恢复三次切线");
    assert_eq!(reloaded.clips[0].channels[0], original);
}

#[test]
fn neutral_animation_asset_loads_all_channels_without_warnings() {
    // 独立编辑器使用自建五骨骼夹具，原游戏动作资产不再是公开仓库测试前提。
    let root = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../feathrise_editor_animation/tests/fixtures/animation_preview");
    for (name, key_count) in [("animated_rig.glb", 10)] {
        let path = root.join(name);
        let doc = AnimationDocument::load(&path).expect("中性动画完整载入");
        assert_eq!(doc.clips.len(), 1, "{name}");
        assert_eq!(doc.nodes.len(), 5, "{name}");
        assert_eq!(doc.clips[0].channels.len(), 5, "{name}");
        assert_eq!(
            doc.clips[0]
                .channels
                .iter()
                .map(|channel| channel.keys.len())
                .sum::<usize>(),
            key_count,
            "{name}"
        );
        assert!(doc.warnings.is_empty(), "{name}: {:?}", doc.warnings);
        assert!(!doc.read_only, "{name}");
        assert_eq!(
            doc.encode().expect("无改动字节保真"),
            doc.source.bytes.as_ref(),
            "{name}"
        );
    }
}
