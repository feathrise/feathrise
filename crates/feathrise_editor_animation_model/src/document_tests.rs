//! 会话与 GLB 编辑使用同一份文档。只有装配层能同时验证业务选择、持久化和历史。

mod material;
mod selection;

use crate::data::{AnimationDocument, tests::{TemporaryDirectory, assert_unknown_chunk, fixture_parts, glb}};
use serde_json::{Value, json};
use std::sync::Arc;

#[test]
fn preview_contracts_keep_their_registered_type_and_original_path() {
    use crate::media::{CompatiblePreviewTexture, EmbeddedModelKey, SceneEditorOwnedEntity};
    use bevy::reflect::TypePath;
    use feathrise_editor_core::viewport;
    use std::any::TypeId;

    // 同一份缩略图请求可从旧工作台或新读侧到达，资产类型和 Bevy 注册名必须同时相同。
    assert_eq!(TypeId::of::<CompatiblePreviewTexture>(), TypeId::of::<viewport::CompatiblePreviewTexture>());
    assert_eq!(TypeId::of::<EmbeddedModelKey>(), TypeId::of::<viewport::EmbeddedModelKey>());
    assert_eq!(TypeId::of::<SceneEditorOwnedEntity>(), TypeId::of::<viewport::SceneEditorOwnedEntity>());
    assert_eq!(CompatiblePreviewTexture::type_path(), "feathrise_editor_animation_model::media::CompatiblePreviewTexture");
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
    assert_eq!(disk.source_structure().json()["animations"][1], expected, "权重通道、共享 sampler 和 extras 都随片段复制");
    assert_eq!(disk.clips[0].name, "收势");
    assert_eq!(disk.source_structure().json()["nodes"], json["nodes"]);
    assert_eq!(disk.source_structure().read_buffers().unwrap()[0].as_ref(), binary.as_slice());
    assert_unknown_chunk(&disk);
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
    assert_eq!(saved.source_structure().json()["animations"][0], json["animations"][0]);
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
    assert!(saved.source_structure().json().get("animations").is_none());
    assert!(AnimationDocument::load(&path).unwrap().clips.is_empty());
    let clip = saved.create_clip().unwrap();
    assert_eq!(clip.source_index, 2);
    Edit::AppendClip(Arc::new(clip)).apply(&mut saved, true).unwrap();
    let session = Session::new(saved.save_rebased(&path).unwrap());
    assert_eq!(session.clip_from_source(0), Some(0));
    assert_eq!(session.document.clips[0].source_index, 2);
}

#[test]
fn bone_collection_lock_rejects_whole_key_edits_but_replays_history() {
    use crate::{
        data::{BONE_LOCKED, BoneCollectionEdit::SetLocked, JointLimit, tests::{skeleton_fixture as source, with_bone_group}},
        resources::{Edit, Session}, types::PoseProperty,
    };
    use bevy::prelude::Transform;
    let mut doc = with_bone_group(&source(true, true), &[2], SetLocked { index: 0, locked: true });
    let before = doc.clips.clone();
    let tracks = &before[0].channels;
    let values = [2usize, 0].map(|index| {
        let old = tracks[index].keys.clone();
        let mut next = old.clone();
        next[1].time = 0.75;
        (index, old, next)
    });
    let batch = Edit::Channels { clip: 0, values: Arc::new(values.into()), duration: None,
        preserve_pose_bone: false, appended: Arc::default(), first_appended: tracks.len() };
    let mut scale = tracks[0].clone();
    scale.path = "scale".into();
    for edit in [
        Edit::Key { clip: 0, channel: 0, before: Some(tracks[0].keys[0].clone()), after: None },
        Edit::Interpolation { clip: 0, channel: 1, before: "LINEAR".into(), after: "STEP".into() },
        Edit::JointLimit { node: 2, before: None, after: Some(JointLimit { axis: 1, min: -20., max: 20. }) },
        Edit::Channels { clip: 0, values: Arc::default(), duration: None,
            preserve_pose_bone: true, appended: Arc::from([scale]), first_appended: tracks.len() },
        batch.clone(),
    ] {
        assert_eq!(edit.apply(&mut doc, true), Err(BONE_LOCKED.into()));
        assert_eq!(doc.clips, before);
    }
    batch.replay(&mut doc, true).unwrap();
    assert_ne!(doc.clips, before);
    batch.replay(&mut doc, false).unwrap();
    assert_eq!(doc.clips, before);
    let mut session = Session::new(doc);
    session.select_node(2);
    assert_eq!(session.selected_node, Some(2));
    assert!(!session.set_pose(2, Transform::IDENTITY, PoseProperty::Rotation));
    assert!(session.pose.is_none());
    assert!(session.set_pose(1, Transform::IDENTITY, PoseProperty::Rotation));
}
