//! 真实 GLB 的骨架编辑往返。比较静置矩阵、关键帧之间的实际姿态及网格的最终蒙皮变换。
use super::{JointEdit::*, *};
use crate::data::{BONE_LOCKED, BoneCollectionEdit::SetLocked, tests::with_bone_group, world_matrices_under, writer::append_accessor};
use std::path::Path;

fn source(weighted: bool, animated: bool) -> AnimationDocument {
    let mut doc = json!({
        "asset":{"version":"2.0"}, "scene":0,"scenes":[{"nodes":[0,3,4]}],
        "nodes":[{"name":"Root","children":[1]},
            {"name":"Arm","translation":[0.,1.,0.],"children":[2]},
            {"name":"Palm","translation":[1.,0.,0.]},{"name":"Body","mesh":0,"skin":0},{"name":"Other","mesh":0}],
        "meshes":[{"primitives":[{"attributes":{"POSITION":0,"JOINTS_0":1,"WEIGHTS_0":2}}]}],
        "skins":[{"skeleton":0,"joints":[0,1,2],"inverseBindMatrices":3}],
        "buffers":[{"byteLength":0}],
        "animations":[{"name":"Action",
            "samplers":[{"input":4,"output":5,"interpolation":"CUBICSPLINE"},{"input":4,"output":6}],
            "channels":[{"target":{"node":2,"path":"translation"},"sampler":0},
                {"target":{"node":2,"path":"rotation"},"sampler":1}]}]
    });
    let mut output = AppendBuffer::attributes(&doc, Arc::default()).unwrap();
    append_accessor(&mut doc, &mut output.bytes, &[0.,0.,0., 1.,0.,0., 0.,1.,0.], 3, false).unwrap();
    doc["accessors"][0]["min"] = json!([0.,0.,0.]);
    doc["accessors"][0]["max"] = json!([1.,1.,0.]);
    let mut bytes = Vec::new();
    for _ in 0..3 {
        bytes.extend([0u16,1,2,0].into_iter().flat_map(u16::to_le_bytes));
        let w = if weighted { 0.25f32 } else { 0. };
        bytes.extend([0.5-w, w, 0.5, 0.].into_iter().flat_map(f32::to_le_bytes));
    }
    weights::append_weight_set(&mut doc, &mut output, &bytes, 3, &AtomicBool::new(false)).unwrap();
    let matrices = [Mat4::IDENTITY, Mat4::from_translation(-Vec3::Y), Mat4::from_translation(-Vec3::X - Vec3::Y)];
    weights::append_inverses(&mut doc, &mut output, None, matrices.into_iter(), &AtomicBool::new(false)).unwrap();
    append_accessor(&mut doc, &mut output.bytes, &[0.,1.], 1, true).unwrap();
    append_accessor(&mut doc, &mut output.bytes, &[
        0.,0.,0., 1.,0.,0., 0.,1.,0., 0.,-1.,0., 1.,0.,1., 0.,0.,0.], 3, false).unwrap();
    append_accessor(&mut doc, &mut output.bytes, &[0.,0.,0.,1., 0.,0.,1.,0.], 4, false).unwrap();
    if animated {
        push(&mut doc["animations"][0], "channels", json!({"target":{"node":1,"path":"rotation"},"sampler":1}));
    }
    let (binary, _) = output.finish(&mut doc).unwrap();
    let bytes = encode_chunks(&[Chunk {kind: JSON_CHUNK, bytes: Arc::default()}], &doc, &binary).unwrap();
    load(bytes)
}

fn load(bytes: Vec<u8>) -> AnimationDocument {
    bevy::gltf::gltf::Gltf::from_slice(&bytes).unwrap();
    AnimationDocument::from_glb_bytes(Path::new("skeleton.glb"), bytes).unwrap()
}

fn edit(doc: &AnimationDocument, action: JointEdit) -> AnimationDocument {
    let next = doc.edit_structure(|draft| draft.edit_joint(action).map(drop)).unwrap();
    assert!(Arc::ptr_eq(next.disk_bytes(), doc.disk_bytes()));
    let read = load(next.encode().unwrap());
    assert_eq!(next.clips, read.clips);
    assert_eq!(next.skin_preview_topology().as_ref(), read.skin_preview_topology().as_ref());
    next
}

fn sample(doc: &AnimationDocument, clip: usize, time: f32) -> Vec<Mat4> {
    let mut locals: Vec<_> = doc.nodes.iter().map(|n| n.rest_transform()).collect();
    for track in &doc.clips[clip].channels {
        let sample = track.sample(time);
        match track.path.as_str() {
            "translation" => locals[track.node].translation = Vec3::from_slice(&sample),
            "rotation" => locals[track.node].rotation = Quat::from_slice(&sample).normalize(),
            "scale" => locals[track.node].scale = Vec3::from_slice(&sample),
            _ => unreachable!(),
        }
    }
    world_matrices_under(&doc.nodes, &locals, Mat4::IDENTITY)
}

fn skin(doc: &AnimationDocument, mesh_node: usize, clip: usize, time: f32) -> Mat4 {
    let world = sample(doc, clip, time);
    let glb = bevy::gltf::gltf::Gltf::from_slice(&doc.encode().unwrap()).unwrap();
    let node = glb.nodes().nth(mesh_node).unwrap();
    let skin = node.skin().unwrap();
    let bind = skin.reader(|_| glb.blob.as_deref()).read_inverse_bind_matrices().unwrap();
    let transforms: Vec<_> = skin.joints().zip(bind)
        .map(|(node, offset)| world[node.index()] * Mat4::from_cols_array_2d(&offset)).collect();
    let mesh = node.mesh().unwrap();
    let part = mesh.primitives().next().unwrap();
    let reader = part.reader(|_| glb.blob.as_deref());
    let slots = reader.read_joints(0).unwrap().into_u16().next().unwrap();
    let weights = reader.read_weights(0).unwrap().into_f32().next().unwrap();
    slots.into_iter().zip(weights).fold(Mat4::ZERO, |sum, (slot, w)| sum + transforms[slot as usize] * w)
}

fn unchanged(before: &AnimationDocument, after: &AnimationDocument) {
    assert_eq!(before.clips.len(), after.clips.len());
    for clip in 0..before.clips.len() {
        for time in [0., 0.25, 0.6, 1.] {
            assert!(skin(before, 3, clip, time).abs_diff_eq(skin(after, 3, clip, time), 1e-5), "蒙皮改变，clip={clip}, t={time}");
            assert!(sample(before, clip, time)[2].abs_diff_eq(sample(after, clip, time)[2], 1e-5), "末端姿态改变，clip={clip}, t={time}");
        }
    }
}

fn rejected(doc: &AnimationDocument, actions: impl IntoIterator<Item = JointEdit>) {
    let mut glb = doc.source_structure().clone();
    let before = glb.encode().unwrap();
    for action in actions {
        assert!(glb.edit_joint(action).is_err());
        assert_eq!(before, glb.encode().unwrap());
    }
}

#[test]
fn bone_collection_lock_protects_direct_and_indirect_joint_changes() {
    use crate::data::{RigConstraint, RigEdit, RigKind};
    let original = source(true, false);
    let doc = with_bone_group(&original, &[2], SetLocked { index: 0, locked: true });
    unchanged(&original, &doc);
    let mut draft = doc.source_structure().clone();
    let before = draft.encode().unwrap();
    for action in [
        Delete { node: 2 }, Add { parent: Some(2), offset: Vec3::Z },
        RenameBranch { node: 1, prefix: "L_".into(), suffix: String::new() },
        Roll { node: 1, degrees: 20. }, Dissolve { node: 1 },
    ] {
        assert_eq!(draft.edit_joint(action), Err(BONE_LOCKED.into()));
    }
    assert_eq!(draft.rename_node(2, "Hand"), Err(BONE_LOCKED.into()));
    assert_eq!(draft.move_node(2, GlbParent::Node(0)), Err(BONE_LOCKED.into()));
    assert_eq!(draft.set_node_transform(2, Transform::IDENTITY), Err(BONE_LOCKED.into()));
    assert_eq!(draft.append_humanoid(GlbParent::Node(2), HumanoidSpec::default()), Err(BONE_LOCKED.into()));
    let roles = std::collections::BTreeMap::from([(1, "LeftArm".into()), (2, "LeftHand".into())]);
    assert_eq!(draft.set_joint_definition(&[1, 2], &roles), Err(BONE_LOCKED.into()));
    assert_eq!(draft.encode().unwrap(), before, "失败的整批操作不能改写未锁定的父骨");
    let controller = draft.edit_rig(RigEdit::AddController { name: "Ctrl".into(), translation: Vec3::ZERO }).unwrap().unwrap();
    let c = RigConstraint { node: controller, target: 2, weight: 1., enabled: true, kind: RigKind::Parent };
    draft.edit_rig(RigEdit::Add(c)).expect("允许读取锁定的目标");
    let changed = RigConstraint { node: 2, target: controller, ..c };
    assert_eq!(draft.edit_rig(RigEdit::Replace { index: 0, constraint: changed }), Err(BONE_LOCKED.into()));
}

#[test]
fn bone_collection_lock_protects_mirror_target_and_inherited_bind_corrections() {
    let before = crate::data::tests::test_scene(&json!({
        "asset":{"version":"2.0"}, "scene":0, "scenes":[{"nodes":[0]}],
        "nodes":[{"name":"Root", "children":[1,2], "extras":{"feathrise_joint":true}},
            {"name":"Arm.L", "translation":[1.,0.,0.], "extras":{"feathrise_joint":true}},
            {"name":"Arm.R", "translation":[-2.,0.,0.], "extras":{"feathrise_joint":true}}]
    }));
    let doc = with_bone_group(&before, &[2], SetLocked { index: 0, locked: true });
    let mut draft = doc.source_structure().clone();
    let rest = Rest { node: 0, translation: Vec3::Y, rotation: Quat::IDENTITY };
    for action in [Mirror { node: 1 }, rest] {
        assert_eq!(draft.edit_joint(action), Err(BONE_LOCKED.into()));
    }
    assert_eq!(draft.json(), doc.source_structure().json());
    draft.edit_joint(Rename { node: 1, name: "Hand.L".into() }).unwrap();
}

#[test]
fn bone_collection_lock_checks_only_the_deleted_clips_actual_targets() {
    use crate::resources::Edit;
    let source = source(true, false);
    let delete = |doc: &AnimationDocument| Edit::ClipSlot {
        position: 0, snapshot: doc.snapshot_clip(0).unwrap(), insert_forward: false,
    };
    let mut doc = with_bone_group(&source, &[2], SetLocked { index: 0, locked: true });
    let before = doc.clips.clone();
    assert_eq!(delete(&doc).apply(&mut doc, true), Err(BONE_LOCKED.into()));
    assert_eq!(doc.clips, before);
    for edit in [
        Edit::ClipSlot { position: 1, snapshot: doc.duplicate_clip(0).unwrap(), insert_forward: true },
        Edit::AppendClip(Arc::new(doc.create_clip().unwrap())),
    ] {
        edit.apply(&mut doc, true).unwrap();
        let appended = doc.clips.clone();
        assert_eq!(appended.len(), 2);
        edit.replay(&mut doc, false).unwrap();
        assert_eq!(doc.clips, before);
        edit.replay(&mut doc, true).unwrap();
        assert_eq!(doc.clips, appended);
        edit.replay(&mut doc, false).unwrap();
    }
    // 原片段只含末端的曲线，锁定它的父骨并不禁止删除。
    let mut doc = with_bone_group(&source, &[1], SetLocked { index: 0, locked: true });
    let edit = delete(&doc);
    edit.apply(&mut doc, true).unwrap();
    assert!(doc.clips.is_empty());
    edit.replay(&mut doc, false).unwrap();
    assert_eq!(doc.clips, before);
    edit.replay(&mut doc, true).unwrap();
    assert!(doc.clips.is_empty());
}

#[test]
fn bone_collection_lock_checks_preserved_node_pointers_but_allows_material_pointers() {
    use crate::{resources::Edit, types::PoseProperty};
    let locked = with_bone_group(&source(true, false), &[2], SetLocked { index: 0, locked: true });
    for (pointer, protected) in [("/nodes/2/rotation", true), ("/nodes/1/rotation", false),
        ("/materials/0/pbrMetallicRoughness/baseColorFactor", false)] {
        // 唯一可编辑的通道属于未锁的父骨，锁检查还必须覆盖保留在原 GLB 中的只读指针。
        let mut draft = locked.source_structure().clone();
        draft.json["extensionsUsed"] = json!(["KHR_animation_pointer"]);
        draft.json["materials"] = json!([{"pbrMetallicRoughness":{"baseColorFactor":[0.,0.,0.,1.]}}]);
        let channels = &mut draft.json["animations"][0]["channels"];
        channels[0]["target"]["node"] = json!(1);
        channels[1]["target"] = json!({"path":"pointer","extensions":{"KHR_animation_pointer":{"pointer":pointer}}});
        let bytes = draft.encode().unwrap();
        let mut doc = AnimationDocument::from_glb_bytes(Path::new("pointer.glb"), bytes.clone()).unwrap();
        assert_eq!(doc.clips[0].channels.len(), 1);
        let delete = Edit::ClipSlot { position: 0, snapshot: doc.snapshot_clip(0).unwrap(), insert_forward: false };
        if protected {
            assert_eq!(delete.apply(&mut doc, true), Err(BONE_LOCKED.into()));
            assert!(doc.create_pose_tracks(&doc.clips[0], &[(2, PoseProperty::Rotation)]).is_err());
        } else {
            delete.apply(&mut doc, true).unwrap();
            assert!(doc.clips.is_empty());
            delete.replay(&mut doc, false).unwrap();
        }
        assert_eq!(doc.encode().unwrap(), bytes);
    }
}

#[test]
fn bone_collection_lock_rejects_whole_key_edits_but_replays_history() {
    use crate::{data::JointLimit, resources::{Edit, Session}, types::PoseProperty};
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

#[test]
fn insert_and_dissolve_compensate_cubic_keys_without_offsetting_tangents() {
    let doc = source(true, true);
    let inserted = edit(&doc, Insert {node:2, factor:0.4});
    assert_eq!(inserted.nodes[2].parent, Some(5));
    assert_eq!(inserted.nodes[5].translation, [0.4, 0., 0.]);
    assert_eq!(inserted.clips[0].channels[0].keys[0].out_tangent, [0.,1.,0.]);
    unchanged(&doc, &inserted);
    let dissolved = edit(&inserted, Dissolve {node:5});
    assert_eq!(dissolved.nodes[2].parent, Some(1));
    unchanged(&doc, &dissolved);
}

#[test]
fn roll_preserves_motion_and_skin_but_changes_local_axes() {
    let doc = source(true, true);
    let rotated = edit(&doc, Roll {node:1, degrees:45.});
    assert_ne!(rotated.nodes[1].rotation, doc.nodes[1].rotation);
    assert_eq!(rotated.clips[0].channels[2].node, 1);
    unchanged(&doc, &rotated);
}

#[test]
fn merge_combines_weights_and_compacts_nonterminal_slots_without_touching_shared_mesh() {
    let doc = source(true, false);
    let merged = edit(&doc, MergeParent {node:1});
    assert_eq!(merged.nodes[2].parent, Some(0));
    let raw = merged.source_structure().json();
    assert_eq!(raw["skins"][0]["joints"], json!([0,2]));
    assert_eq!(raw["nodes"][4]["mesh"], 0);
    assert_ne!(raw["nodes"][3]["mesh"], 0);
    unchanged(&doc, &merged);
}

#[test]
fn bone_collections_do_not_change_skin_or_animation_and_exclude_dissolved_bridges() {
    use crate::data::BoneCollectionEdit::SetVisible;
    let original = source(false, true);
    let grouped = with_bone_group(&original, &[1, 2], SetVisible { index: 0, visible: false });
    let read = load(grouped.encode().unwrap());
    assert!(!read.bone_visible(1) && !read.bone_visible(2));
    assert_eq!(read.clips, original.clips);
    unchanged(&original, &read);
    let dissolved = edit(&read, Dissolve { node: 1 });
    assert_eq!(&*dissolved.bone_collections()[0].nodes, &[2]);
    assert_eq!(dissolved.clips, original.clips);
    unchanged(&original, &dissolved);
}

#[test]
fn animated_dissolve_keeps_transform_bridge_and_unweighted_nonterminal_slot_can_be_deleted() {
    let doc = source(false, true);
    let dissolved = edit(&doc, Dissolve {node:1});
    assert_eq!(dissolved.nodes[2].parent, Some(1));
    assert_eq!(dissolved.skin_preview_topology()[1].parent, Some(0));
    assert_eq!(dissolved.clips, doc.clips);
    unchanged(&doc, &dissolved);
    let doc = source(false, false);
    let moved = edit(&doc, Reparent {node:2, parent:Some(0)});
    unchanged(&doc, &moved);
    let removed = edit(&moved, Delete {node:1});
    unchanged(&doc, &removed);
}

#[test]
fn removing_a_joint_drops_its_humanoid_role_but_protects_unknown_extras() {
    let with_role = |animated| source(false, animated).edit_structure(|draft| {
        draft.set_node_extra(1, "feathriseJoint", Some(json!("LeftArm")))
    }).unwrap();
    let doc = with_role(true);
    let dissolved = edit(&doc, Dissolve {node:1});
    assert_eq!(dissolved.source_structure().joint_role(1).unwrap(), None);
    assert_eq!(dissolved.source_structure().json()["nodes"][1]["extras"]["feathrise_joint_bridge"], true);
    unchanged(&doc, &dissolved);
    let moved = edit(&with_role(false), Reparent {node:2, parent:Some(0)});
    let removed = edit(&moved, Delete {node:1});
    assert_eq!(removed.source_structure().joint_role(1).unwrap(), None);
    for (key, value) in [("foreign", json!(42)), ("feathriseJoint", json!(false))] {
        let protected = moved.edit_structure(|draft| draft.set_node_extra(1, key, Some(value))).unwrap();
        rejected(&protected, [Delete {node:1}]);
    }
}

#[test]
fn rename_updates_track_labels_and_failed_edits_do_not_replace_the_document() {
    let doc = source(true, true);
    let single = edit(&doc, Rename {node:2, name:"Hand".into()});
    let renamed = edit(&single, RenameBranch {node:1, prefix:"Left_".into(), suffix:".L".into()});
    assert_eq!(renamed.clips[0].channels[0].node_name, "Left_Hand.L");
    assert_eq!(renamed.nodes[1].name, "Left_Arm.L");
    rejected(&renamed, [Rename {node:1, name:"root".into()}, MergeParent {node:1}, Dissolve {node:1},
        Delete {node:2}, Insert {node:2, factor:1.}, Roll {node:0, degrees:90.}]);
    let mut glb = doc.source_structure().clone();
    glb.json["nodes"][2]["name"] = json!("Arm");
    let duplicate = load(glb.encode().unwrap());
    rejected(&duplicate, [RenameBranch {node:1, prefix:"L_".into(), suffix:String::new()}]);
    let repaired = edit(&duplicate, Rename {node:2, name:"Hand".into()});
    assert_eq!(repaired.nodes[1].name, "Arm");
    assert_eq!(repaired.clips[0].channels[0].node_name, "Hand");
}

#[test]
fn rest_and_reparent_protect_the_animated_chain_and_only_accept_exact_conversions() {
    let doc = source(true, true);
    let rest = |translation| Rest {node:1, translation, rotation:Quat::from_rotation_x(0.7)};
    unchanged(&doc, &edit(&doc, rest(Vec3::Y)));
    // 动作绕 Z 旋转，沿 Z 的常量偏移能被精确补偿，横向偏移则会随着动画转动。
    unchanged(&doc, &edit(&doc, rest(Vec3::Y + Vec3::Z)));
    rejected(&doc, [rest(Vec3::X), Reparent {node:2, parent:Some(0)}, Reparent {node:1, parent:Some(2)}]);
    let doc = source(true, false);
    unchanged(&doc, &edit(&doc, rest(Vec3::X)));
}

#[test]
fn translating_rest_checks_cubic_scale_tangents_between_equal_keys() {
    let mut glb = source(true, false).source_structure().clone();
    let mut output = glb.append_output().unwrap();
    let mut draft = glb.json.clone();
    let accessor = append_accessor(&mut draft, &mut output.bytes, &[
        0.,0.,0., 1.,1.,1., 0.,0.,1., 0.,0.,0., 1.,1.,1., 0.,0.,0.], 3, false).unwrap();
    let clip = &mut draft["animations"][0];
    push(clip, "samplers", json!({"input":4,"output":accessor,"interpolation":"CUBICSPLINE"}));
    push(clip, "channels", json!({"target":{"node":1,"path":"scale"},"sampler":2}));
    glb.adopt_output(draft, output).unwrap();
    let doc = load(glb.encode().unwrap());
    let rest = |offset| Rest {node:1, translation:Vec3::Y + offset, rotation:Quat::IDENTITY};
    unchanged(&doc, &edit(&doc, rest(Vec3::X)));
    rejected(&doc, [rest(Vec3::Z)]);
}

#[test]
fn roll_checks_static_and_animated_scale_but_permits_scaling_along_the_axis() {
    let roll = || Roll {node:1, degrees:45.};
    let mut glb = source(true, true).source_structure().clone();
    glb.json["nodes"][1]["scale"] = json!([1.,1.,2.]);
    rejected(&load(glb.encode().unwrap()), [roll()]);
    glb.json["nodes"][1]["scale"] = json!([1.,2.,1.]);
    let doc = load(glb.encode().unwrap());
    unchanged(&doc, &edit(&doc, roll()));
    let mut output = glb.append_output().unwrap();
    let mut draft = glb.json.clone();
    let accessor = append_accessor(&mut draft, &mut output.bytes, &[1.,1.,1., 1.,1.,2.], 3, false).unwrap();
    let clip = &mut draft["animations"][0];
    push(clip, "samplers", json!({"input":4,"output":accessor}));
    push(clip, "channels", json!({"target":{"node":1,"path":"scale"},"sampler":2}));
    glb.adopt_output(draft, output).unwrap();
    rejected(&load(glb.encode().unwrap()), [roll()]);
}

#[test]
fn shared_parent_does_not_add_a_slot_to_unrelated_skins_and_merge_updates_both() {
    let mut glb = source(true, false).source_structure().clone();
    push(&mut glb.json, "nodes", json!({"name":"Thumb","translation":[1.,0.,0.]}));
    push(&mut glb.json["nodes"][1], "children", json!(5));
    push(&mut glb.json, "skins", json!({"skeleton":0,"joints":[0,1,5],"inverseBindMatrices":3}));
    // 第三套蒙皮从 Palm 才开始，新骨位于其骨架根以上。
    push(&mut glb.json, "skins", json!({"skeleton":2,"joints":[2]}));
    glb.json["nodes"][4]["skin"] = json!(1);
    let doc = load(glb.encode().unwrap());
    let inserted = edit(&doc, Insert {node:2, factor:0.5});
    assert_eq!(inserted.source_structure().json["skins"][0]["joints"], json!([0,1,2,6]));
    assert_eq!(inserted.source_structure().json["skins"][1], glb.json["skins"][1]);
    assert_eq!(inserted.source_structure().json["skins"][2], glb.json["skins"][2]);
    let merged = edit(&doc, MergeParent {node:1});
    assert_eq!(merged.source_structure().json["skins"][0]["joints"], json!([0,2]));
    assert_eq!(merged.source_structure().json["skins"][1]["joints"], json!([0,5]));
    unchanged(&doc, &merged);
    assert!(skin(&doc, 4, 0, 0.4).abs_diff_eq(skin(&merged, 4, 0, 0.4), 1e-5));
}

#[test]
fn unbound_manual_joints_edit_without_inventing_a_skin() {
    let doc = crate::data::tests::test_scene(&json!({
        "asset":{"version":"2.0"}, "scene":0, "scenes":[{"nodes":[0]}], "nodes":[{"name":"Model"}]
    }));
    let root = edit(&doc, Add {parent:None, offset:Vec3::ZERO});
    let arm = edit(&root, Add {parent:Some(1), offset:Vec3::X});
    let split = edit(&arm, Insert {node:2, factor:0.6});
    let dissolved = edit(&split, Dissolve {node:3});
    assert_eq!(dissolved.skin_preview_topology(), arm.skin_preview_topology());
    assert_eq!(dissolved.nodes[2].translation, arm.nodes[2].translation);
    assert!(dissolved.source_structure().json.get("skins").is_none());
}

#[test]
fn shared_samplers_across_clips_survive_unsaved_keys_disk_save_and_history() {
    use crate::resources::{Edit, StructureOrigin};
    let mut glb = source(true, true).source_structure().clone();
    let mut clip = glb.json["animations"][0].clone();
    clip["name"] = json!("Second");
    clip["samplers"][1]["interpolation"] = json!("STEP");
    push(&mut glb.json, "animations", clip);
    let dir = crate::data::tests::TemporaryDirectory::new();
    let path = dir.0.join("多动作.glb");
    std::fs::write(&path, glb.encode().unwrap()).unwrap();
    let mut before = AnimationDocument::load(&path).unwrap();
    before.clips[1].channels[0].keys[1].value[0] = 4.;
    let after = edit(&before, Roll {node:1, degrees:55.});
    let mut saved = after.save_rebased(&path).unwrap();
    let reopened = AnimationDocument::load(&path).unwrap();
    assert_eq!(reopened.clips, after.clips);
    unchanged(&before, &reopened);
    let disk = saved.disk_bytes().clone();
    let history = Edit::Structure {before:Arc::new(before.clone()), after:Arc::new(after.clone()), origin:StructureOrigin::General};
    for (forward, expected) in [(false, &before), (true, &after)] {
        history.apply(&mut saved, forward).unwrap();
        assert_eq!(saved.clips, expected.clips);
        assert_eq!(saved.encode().unwrap(), expected.encode().unwrap());
        assert!(Arc::ptr_eq(saved.disk_bytes(), &disk));
    }
}

#[test]
fn skinned_model_accepts_an_independent_controller_and_bakes_an_existing_cubic_track() {
    use crate::{data::{RigConstraint, RigEdit, RigKind}, resources::Edit};
    let source = source(true, true);
    let mut doc = source.edit_structure(|draft| {
        let target = draft.edit_rig(RigEdit::AddController {name:"Wrist".into(),translation:Vec3::Z})?.unwrap();
        let kind = RigKind::Copy {translation:true,rotation:false,scale:false};
        draft.edit_rig(RigEdit::Add(RigConstraint {node:2,target,weight:1.,enabled:true,kind})).map(drop)
    }).unwrap();
    assert_eq!(doc.joint_slot(5), Some(3));
    assert_eq!(doc.nodes[5].parent, None);
    assert_eq!(doc.source.json["skins"], source.source.json["skins"]);
    unchanged(&source, &doc);
    let snapshot = doc.bake_rig(0, 24., &AtomicBool::new(false)).unwrap();
    Edit::ClipSlot {position:1, snapshot, insert_forward:true}.apply(&mut doc, true).unwrap();
    let reopened = load(doc.encode().unwrap());
    assert!(reopened.rig_is_baked(1));
    assert_eq!(reopened.clips[0], source.clips[0]);
    assert_eq!(reopened.clips[1].channels[0].interpolation, "LINEAR");
    assert_eq!(reopened.clips[1].channels[1..], source.clips[0].channels[1..]);
    for time in [0.,0.25,0.5,0.75,1.] {
        assert!(sample(&reopened, 1, time)[2].w_axis.truncate().abs_diff_eq(Vec3::Z, 1e-5));
    }
}
