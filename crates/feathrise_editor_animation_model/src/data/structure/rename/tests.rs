//! 以真实 GLB 复核批量改名的身份、最终名称冲突、骨骼保护和整批失败。

use crate::data::{
    tests::{skin_partition_fixture, test_document, test_scene, with_bone_group},
    AnimationDocument, BONE_LOCKED, BoneCollectionEdit, ContentItem, ContentKind::{self, *},
    ContentRename, GlbStructure,
};
use crate::resources::Edit;
use serde_json::json;
use std::{path::Path, sync::{Arc, atomic::{AtomicBool, Ordering}}};

fn plan(doc: &AnimationDocument, edits: &[(ContentKind, usize, &str)]) -> Vec<ContentRename> {
    let items = edits.iter().map(|&(kind, id, _)| ContentItem { kind, id }).collect::<Vec<_>>();
    let mut names = edits.iter();
    let rows = doc.preview_content_renames(&items, |_, _| names.next().unwrap().2.into(),
        &AtomicBool::new(false)).unwrap();
    assert!(rows.iter().map(|r| r.item).eq(items));
    rows
}

fn apply(doc: &AnimationDocument, rows: &[ContentRename]) -> Result<AnimationDocument, String> {
    doc.rename_content(rows, &AtomicBool::new(false))
}

#[test]
fn mixed_names_touch_only_selected_fields_and_keep_shared_geometry() {
    let mut fixture = GlbStructure::from_bytes(&skin_partition_fixture::original()).unwrap();
    let raw = &mut fixture.json;
    // 以原蒙皮夹具的第五个根节点作为第二实例，两者共享网格和骨架。
    raw["nodes"][4] = json!({"mesh":0,"skin":0,"name":"作者对象"});
    raw["meshes"][0]["primitives"][0]["material"] = json!(0);
    raw["materials"] = json!([{"pbrMetallicRoughness":{"baseColorTexture":{"index":0}}},
        {"emissiveTexture":{"index":0}}]);
    raw["textures"] = json!([{"source":0}]);
    raw["images"] = json!([{"uri":"data:image/png;base64,iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAQAAAC1HAwCAAAAC0lEQVR42mNk+A8AAQUBAScY42YAAAAASUVORK5CYII="}]);
    raw["cameras"] = json!([{"type":"perspective","perspective":{"yfov":1.0,"znear":0.1}}]);
    raw["nodes"][3]["camera"] = json!(0);
    let path = Path::new("shared.glb");
    let bytes = fixture.encode().unwrap();
    let doc = AnimationDocument::from_glb_bytes(path, bytes.clone()).unwrap();
    let edits = [(Node, 4, "副本"), (Material, 0, "蓝"), (Texture, 0, "蓝"), (Image, 0, "蓝"),
        (Skin, 0, "主骨架"), (Camera, 0, "正面"), (Node, 2, "末端")];
    let rows = plan(&doc, &edits);
    assert_eq!(rows[0].old_name, "作者对象");
    assert_eq!(rows[1].old_name, "");
    assert!(rows.iter().all(|row| row.conflict.is_none()));
    let after = apply(&doc, &rows).unwrap();
    assert!(Arc::ptr_eq(doc.disk_bytes(), after.disk_bytes()));
    assert!(Arc::ptr_eq(&doc.source_structure().binary, &after.source_structure().binary));
    let mut expected = doc.source_structure().json().clone();
    for (kind, id, name) in edits { expected[kind.key()][id]["name"] = json!(name); }
    let saved = after.encode().unwrap();
    let reopened = AnimationDocument::from_glb_bytes(path, saved.clone()).unwrap();
    assert_eq!(reopened.source_structure().json(), &expected);
    let blob = |bytes: &[u8]| bevy::gltf::gltf::Gltf::from_slice(bytes).unwrap().blob.unwrap();
    assert_eq!(blob(&saved), blob(&bytes));
    assert_eq!(doc.encode().unwrap(), bytes);
}

#[test]
fn sparse_clip_ids_and_animated_bone_labels_survive_a_swap() {
    let mut doc = test_document();
    let copy = doc.duplicate_clip(0).unwrap();
    Edit::ClipSlot { position: 2, snapshot: copy, insert_forward: true }.apply(&mut doc, true).unwrap();
    let removed = doc.snapshot_clip(0).unwrap();
    Edit::ClipSlot { position: 0, snapshot: removed, insert_forward: false }.apply(&mut doc, true).unwrap();
    // 文件顺序 [0, 1] 与会话身份 [1, 2] 故意错位。动作与节点均在同一笔互换。
    assert!(doc.clips.iter().map(|c| c.source_index).eq([1, 2]));
    doc.clips.reverse();
    let only_clips = apply(&doc, &plan(&doc, &[(Animation, 1, "收势"), (Animation, 2, "起势")])).unwrap();
    assert!(std::ptr::eq(doc.source_structure(), only_clips.source_structure()));
    assert!(only_clips.clips.iter().map(|c| (c.source_index, c.name.as_str())).eq([(2, "起势"), (1, "收势")]));
    let read = AnimationDocument::from_glb_bytes(Path::new("clips.glb"), only_clips.encode().unwrap()).unwrap();
    assert!(read.clips.iter().map(|c| c.name.as_str()).eq(["收势", "起势"]));
    doc.clips.reverse();
    // 结构与名称一起提交时，未落盘的曲线也必须进入同一份候选。
    doc.clips[0].channels[0].insert_key(1., vec![7., 8., 9.]).unwrap();
    let rows = plan(&doc, &[(Animation, 2, "待机"), (Node, 1, "骨架"),
        (Animation, 1, "挥剑 副本"), (Node, 0, "骨骼")]);
    let after = apply(&doc, &rows).unwrap();
    assert!(after.clips.iter().map(|c| (c.source_index, c.name.as_str()))
        .eq([(1, "挥剑 副本"), (2, "待机")]));
    let mut expected = doc.structure_snapshot().unwrap().json().clone();
    expected["animations"][0]["name"] = json!("挥剑 副本");
    expected["animations"][1]["name"] = json!("待机");
    expected["nodes"][0]["name"] = json!("骨骼");
    expected["nodes"][1]["name"] = json!("骨架");
    let reopened = AnimationDocument::from_glb_bytes(Path::new("renamed.glb"), after.encode().unwrap()).unwrap();
    assert_eq!(reopened.source_structure().json(), &expected);
    assert_eq!(reopened.clips[0].channels[0].sample(1.), [7., 8., 9.]);
    for (original, edited) in doc.clips.iter().zip(&after.clips) {
        assert_eq!(original.channels.len(), edited.channels.len());
        for (old, new) in original.channels.iter().zip(&edited.channels) {
            assert_eq!((old.node, &old.keys), (new.node, &new.keys));
            assert_eq!(new.node_name, after.nodes[new.node].name);
        }
    }
}

#[test]
fn conflicts_are_rechecked_atomically_even_if_the_preview_is_tampered_with() {
    let doc = test_scene(&json!({"asset":{"version":"2.0"},"scenes":[{"nodes":[0,1,2]}],
        "nodes":[{"name":"Socket_Tip"},{"name":"Socket_Grip"},{"name":"Hand"}]}));
    let before = doc.encode().unwrap();
    let swap = plan(&doc, &[(Node, 0, " Socket_Grip "), (Node, 1, "Socket_Tip")]);
    assert_eq!(apply(&doc, &swap).unwrap().nodes[0].name, "Socket_Grip");
    for invalid in ["   ", "两\n行", "hand", "Socket_", "同名"] {
        let mut rows = plan(&doc, &[(Node, 0, "同名"), (Node, 1, invalid)]);
        assert!(rows[1].conflict.is_some(), "{invalid:?}");
        if invalid == "同名" { assert!(rows[0].conflict.is_some()); }
        assert!(apply(&doc, &rows).is_err());
        for row in &mut rows { row.conflict = None; }
        assert!(apply(&doc, &rows).is_err());
    }
    assert!(apply(&doc, &plan(&doc, &[(Node, 0, "Socket_Tip"), (Node, 1, "Socket_Grip")])).is_err());
    let mut stale = swap;
    stale[1].old_name = "其他".into();
    assert!(apply(&doc, &stale).is_err());
    assert_eq!(doc.encode().unwrap(), before);
}

#[test]
fn locked_joint_read_only_document_and_missing_or_duplicate_ids_reject_the_batch() {
    let source = AnimationDocument::from_glb_bytes(Path::new("locked.glb"), skin_partition_fixture::original()).unwrap();
    let doc = with_bone_group(&source, &[2], BoneCollectionEdit::SetLocked { index: 0, locked: true });
    let before = doc.encode().unwrap();
    let rows = plan(&doc, &[(Node, 0, "新对象"), (Node, 2, "新关节")]);
    assert!(rows[1].conflict.as_deref().is_some_and(|message| message.contains(BONE_LOCKED)));
    assert!(apply(&doc, &rows).is_err());
    let item = rows[0].item;
    let missing = ContentItem { kind: Material, id: usize::MAX };
    for items in [&[][..], &[item, item], &[item, missing]] {
        assert!(doc.preview_content_renames(items, |_, old| format!("新{old}"), &AtomicBool::new(false)).is_err());
    }
    assert_eq!(doc.encode().unwrap(), before);
    let valid = plan(&doc, &[(Node, 0, "新对象"), (Node, 1, "新关节")]);
    let mut read_only = doc;
    read_only.read_only = true;
    assert!(read_only.preview_content_renames(&[item], |_, _| "改名".into(), &AtomicBool::new(false)).is_err());
    assert!(apply(&read_only, &valid).is_err());
}

#[test]
fn partitioned_skin_rejects_derived_names_without_blocking_the_author_root() {
    let bytes = skin_partition_fixture::partitioned().unwrap();
    let doc = AnimationDocument::from_glb_bytes(Path::new("split.glb"), bytes.clone()).unwrap();
    let active = AtomicBool::new(false);
    let mapping = doc.source_structure().author_skin_parts(&active).unwrap();
    let root = &mapping.nodes[&0];
    let derived = *mapping.generated_nodes.first().unwrap();
    for (kind, id) in [(Node, derived), (Skin, root.skin), (Skin, root.parts[0].skin), (Node, 1)] {
        let rows = plan(&doc, &[(Node, 0, "主角"), (kind, id, "不允许")]);
        assert!(rows[0].conflict.is_none() && rows[1].conflict.is_some());
        assert!(apply(&doc, &rows).is_err());
    }
    assert_eq!(doc.encode().unwrap(), bytes);
    let next = apply(&doc, &plan(&doc, &[(Node, 0, "主角")])).unwrap();
    let after = next.source_structure().author_skin_parts(&active).unwrap();
    assert_eq!(after.generated_nodes, mapping.generated_nodes);
    assert_eq!(after.nodes[&0].parts.len(), root.parts.len());
}

#[test]
fn cancellation_during_enumeration_and_before_apply_never_produces_a_partial_document() {
    let items = (0..4096).map(|id| ContentItem { kind: Material, id }).collect::<Vec<_>>();
    let doc = test_scene(&json!({"asset":{"version":"2.0"}, "materials":vec![json!({});items.len()]}));
    let before = doc.encode().unwrap();
    let cancel = AtomicBool::new(false);
    let mut seen = 0;
    let result = doc.preview_content_renames(&items, |item, _| {
        seen += 1;
        if seen == 32 { cancel.store(true, Ordering::Relaxed); }
        format!("材料 {}", item.id)
    }, &cancel);
    assert!(result.is_err() && (32..items.len()).contains(&seen));
    let rows = plan(&doc, &[(Material, 0, "首项"), (Material, 4095, "末项")]);
    assert!(doc.rename_content(&rows, &cancel).is_err());
    assert_eq!(doc.encode().unwrap(), before);
    assert!(apply(&doc, &rows).is_ok(), "重试应读取未变更的原稿");
}
