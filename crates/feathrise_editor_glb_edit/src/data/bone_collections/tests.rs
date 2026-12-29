//! 使用实际 GLB 结构事务和重读路径，覆盖手工关节、重叠集合与跨文件编号。

use super::{BoneCollectionEdit::*, *};
use crate::data::{ContentItem, ContentKind, GlbParent, JointEdit, reader::JSON_CHUNK, types::Chunk, writer::encode_chunks};
use std::path::Path;

const RED: [u8; 3] = [235, 10, 50];
const BLUE: [u8; 3] = [1, 90, 220];

fn scene() -> AnimationDocument {
    // 另存所选必须使用标准 GLB，通用保真夹具附加的未知私有块按设计不能裁剪。
    let chunks = [Chunk { kind: JSON_CHUNK, bytes: Arc::default() }];
    let json = json!({
        "asset": {"version": "2.0"}, "scene": 0, "scenes": [{"nodes": [0, 1, 3]}],
        "nodes": [
            {"name": "Object"},
            {"name": "Arm", "children": [2], "extras": {"feathrise_joint": true}},
            {"name": "Hand", "extras": {"feathrise_joint": true}},
            {"name": "Torso", "extras": {"feathrise_joint": true}}
        ],
        "extras": {"foreign": 42}
    });
    reopen(encode_chunks(&chunks, &json, &[]).unwrap())
}

fn edit(doc: &AnimationDocument, edits: impl IntoIterator<Item = BoneCollectionEdit>) -> AnimationDocument {
    doc.edit_structure(|draft| {
        for edit in edits { assert!(draft.edit_bone_collection(edit)?); }
        Ok(())
    }).unwrap()
}

fn reopen(bytes: Vec<u8>) -> AnimationDocument {
    AnimationDocument::from_glb_bytes(Path::new("collections.glb"), bytes).unwrap()
}

#[test]
fn bone_collections_share_members_and_restore_independent_visibility_after_solo() {
    let original = scene();
    assert!(original.bone_collections().is_empty() && original.bone_visible(3));
    let grouped = edit(&original, [
        Create { name: " Arm ".into(), color: BLUE },
        Rename { index: 0, name: "左臂".into() },
        SetColor { index: 0, color: RED },
        Add { index: 0, nodes: Arc::from([2, 1, 2]) },
        Create { name: "Hand".into(), color: BLUE },
        Add { index: 1, nodes: Arc::from([2]) },
        SetLocked { index: 1, locked: true },
    ]);
    assert_eq!(&*grouped.bone_collections()[0].nodes, &[1, 2]);
    assert_eq!(grouped.bone_color(2), Some(RED));
    assert!(grouped.bone_locked(2) && !grouped.bone_locked(1));
    assert_eq!(grouped.source_structure().ensure_bones_unlocked([1, 2]), Err(BONE_LOCKED.into()));
    assert!(grouped.edit_structure_if_changed(|draft|
        draft.edit_bone_collection(Add { index: 0, nodes: Arc::from([2]) })).unwrap().is_none());

    let hidden = edit(&grouped, [SetVisible { index: 0, visible: false }]);
    assert!(!hidden.bone_visible(1) && hidden.bone_visible(2) && hidden.bone_visible(3));
    assert_eq!(hidden.bone_color(2), Some(BLUE));
    let solo = edit(&hidden, [SetSolo { index: 0, solo: true }]);
    let saved = reopen(solo.encode().unwrap());
    assert_eq!(saved.bone_collections(), solo.bone_collections());
    assert_eq!(saved.bone_solo(), Some(0));
    assert!(saved.bone_visible(0) && saved.bone_visible(1) && saved.bone_locked(2) && !saved.bone_visible(3));
    assert_eq!(saved.bone_color(2), Some(RED));
    let restored = edit(&saved, [
        SetSolo { index: 0, solo: false },
        Remove { index: 1, nodes: Arc::from([2]) },
    ]);
    assert!(!restored.bone_locked(2) && !restored.bone_visible(2) && restored.bone_visible(3));
    let shifted = edit(&restored, [SetSolo { index: 1, solo: true }, Delete { index: 0 }]);
    assert_eq!(shifted.bone_solo(), Some(0));
    let cleared = edit(&shifted, [Delete { index: 0 }]);
    assert_eq!(cleared.bone_solo(), None);
    assert_eq!(cleared.source_structure().json()["extras"], json!({"foreign": 42}));
}

#[test]
fn bone_collection_rejects_invalid_members_and_names_atomically() {
    let mut draft = scene().source_structure().clone();
    draft.edit_bone_collection(Create { name: "Arm".into(), color: RED }).unwrap();
    let before = draft.encode().unwrap();
    for edit in [
        Create { name: " arm ".into(), color: BLUE },
        Rename { index: 0, name: " ".into() },
        SetSolo { index: 1, solo: true },
        Add { index: 0, nodes: Arc::from([1, 0]) },
        Add { index: 0, nodes: Arc::from([4]) },
    ] {
        assert!(draft.edit_bone_collection(edit).is_err());
        assert_eq!(draft.encode().unwrap(), before);
    }
}

#[test]
fn bone_collections_keep_unknown_fields_without_blocking_unrelated_nodes() {
    let mut draft = scene().source_structure().clone();
    draft.edit_bone_collection(Create { name: "Arm".into(), color: RED }).unwrap();
    draft.edit_bone_collection(Add { index: 0, nodes: Arc::from([2]) }).unwrap();
    draft.json["extras"][KEY]["future"] = json!({"mode": 5});
    let before = draft.json.clone();
    let mut target = scene().source_structure().clone();
    assert!(draft.edit_bone_collection(Delete { index: 0 }).is_err());
    assert!(draft.edit_joint(JointEdit::Delete { node: 2 }).is_err());
    assert!(draft.transfer_node_to(2, &mut target, GlbParent::Scene(0)).is_err());
    assert_eq!(draft.json, before);
    assert_eq!(target.json(), scene().source_structure().json());
    draft.rename_node(0, "Renamed").unwrap();
    draft.transfer_node_to(0, &mut target, GlbParent::Scene(0)).unwrap();
    let saved = reopen(draft.encode().unwrap());
    assert_eq!(saved.source_structure().json()["extras"], before["extras"]);
    assert!(saved.warnings.iter().any(|s| s.contains("骨骼集合")));
    assert!(saved.bone_collections().is_empty());
    assert_eq!(target.json()["nodes"][4]["name"], "Renamed");
}

#[test]
fn bone_collections_never_reactivate_stale_members_on_unassigned_joint_creation_or_transfer() {
    let original = scene();
    let grouped = edit(&original, [
        Create { name: "Body".into(), color: BLUE },
        Add { index: 0, nodes: Arc::from([3]) },
        SetLocked { index: 0, locked: true },
    ]);
    let mut target = grouped.source_structure().clone();
    target.json["extras"][KEY]["groups"][0]["nodes"] = json!([4]);
    let before = target.json.clone();
    assert!(target.edit_joint(JointEdit::Add { parent: None, offset: bevy::prelude::Vec3::ZERO }).is_err());
    assert!(target.append_controller("Ctrl".into(), bevy::prelude::Vec3::ZERO).is_err());
    for doc in [&original, &grouped] {
        let mut source = doc.source_structure().clone();
        assert!(source.transfer_node_to(1, &mut target, GlbParent::Scene(0)).is_err());
        assert_eq!(source.json(), doc.source_structure().json());
    }
    assert_eq!(target.json(), &before);
}

#[test]
fn bone_collections_follow_selection_and_unbound_transfer_without_overwriting_names() {
    let grouped = edit(&scene(), [
        Create { name: "Body".into(), color: BLUE },
        Add { index: 0, nodes: Arc::from([3]) },
        Create { name: "Arm".into(), color: RED },
        Add { index: 1, nodes: Arc::from([1, 2, 3]) },
        SetSolo { index: 1, solo: true },
    ]);
    let selected = reopen(grouped.encode_selection(&[ContentItem { kind: ContentKind::Node, id: 1 }]).unwrap());
    assert_eq!(selected.bone_collections().len(), 1);
    assert_eq!(selected.bone_solo(), Some(0));
    assert_eq!(&*selected.bone_collections()[0].nodes, &[0, 1]);
    assert_eq!(selected.bone_color(0), Some(RED));

    let mut source = grouped.source_structure().clone();
    let mut target = edit(&scene(), [
        Create { name: "arm".into(), color: BLUE },
        Add { index: 0, nodes: Arc::from([1]) },
    ]).source_structure().clone();
    let mut unsupported = target.clone();
    unsupported.json["extras"] = json!("foreign");
    assert!(source.transfer_node_to(1, &mut unsupported, GlbParent::Scene(0)).is_err());
    assert_eq!(source.json(), grouped.source_structure().json());
    assert_eq!(unsupported.json()["extras"], "foreign");
    for stale in [4, 99] {
        let mut invalid = target.clone();
        invalid.json["extras"][KEY]["groups"][0]["nodes"] = json!([stale]);
        let before = invalid.json.clone();
        assert!(source.transfer_node_to(1, &mut invalid, GlbParent::Scene(0)).is_err());
        assert_eq!(source.json(), grouped.source_structure().json());
        assert_eq!(invalid.json(), &before);
    }
    assert_eq!(source.transfer_node_to(1, &mut target, GlbParent::Scene(0)).unwrap(), 4);
    let remaining = reopen(source.encode().unwrap());
    assert_eq!(&*remaining.bone_collections()[1].nodes, &[3]);
    let moved = reopen(target.encode().unwrap());
    assert_eq!(moved.bone_solo(), None);
    assert_eq!(moved.bone_color(1), Some(BLUE));
    assert_eq!(moved.bone_collections()[1].name, "Arm.001");
    assert_eq!(&*moved.bone_collections()[1].nodes, &[4, 5]);
    assert_eq!(moved.bone_color(5), Some(RED));
}
