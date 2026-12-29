//! 覆盖真实 GLB 写入、时间轴增量、操作失败与跨保存的历史。
use super::*;
use crate::data::{JointEdit, sampled_local, tests::{TemporaryDirectory, test_scene}};
use crate::resources::{Edit, StructureOrigin};
use std::sync::{Arc, atomic::AtomicBool};

fn rig_source() -> AnimationDocument {
    let doc = test_scene(&json!({
        "asset":{"version":"2.0"}, "scene":0, "scenes":[{"nodes":[0]}],
        "extras":{"unknown":{"preserve":12}},
        "nodes":[{"name":"Root","children":[1],"extras":{"feathrise_joint":true}},
                 {"name":"Arm","children":[2],"translation":[0,1,0],"extras":{"feathrise_joint":true}},
                 {"name":"Palm","translation":[0,1,0],"extras":{"feathrise_joint":true}}],
    }));
    doc.edit_structure(|draft| {
        assert_eq!(draft.edit_rig(RigEdit::AddController {name:"Target".into(),translation:Vec3::X})?, Some(3));
        assert_eq!(draft.edit_rig(RigEdit::AddController {name:"Pole".into(),translation:Vec3::Z})?, Some(4));
        Ok(())
    }).unwrap()
}

fn constraint(kind: RigKind) -> RigConstraint {
    RigConstraint {node:2,target:3,weight:1.,enabled:true,kind}
}

fn edit(doc: &AnimationDocument, action: RigEdit) -> AnimationDocument {
    doc.edit_structure(|draft| draft.edit_rig(action).map(drop)).unwrap()
}

fn motion(doc: &mut AnimationDocument) {
    let mut clip = doc.create_clip().unwrap();
    clip.channels.retain(|channel| channel.node == 3 && channel.path == "translation");
    // 保留的单轨由正式追加路径重排为新片段的首条标准通道。
    let target = clip.channels.remove(0);
    clip.push_existing_channel(target).unwrap();
    let target = &mut clip.channels[0];
    target.keys[1].value = vec![1.,1.,0.];
    target.keys[1].time = 1.11;
    target.insert_key(0.37, vec![0.75,0.25,0.]).unwrap();
    doc.insert_clip(0, &clip, None).unwrap();
}

#[test]
fn mix_layers_use_mask_fades_looping_and_event_intervals_without_changing_sources() {
    use crate::data::AnimationEventMarker;
    let mut doc = rig_source();
    for (index, x) in [2., 6.].into_iter().enumerate() {
        let mut clip = doc.create_clip().unwrap();
        for c in &mut clip.channels {
            if c.path == "translation" { c.keys[1].value[0] = x; }
            if c.path == "rotation" && index == 1 {
                c.keys[1].value = bevy::math::Quat::from_rotation_y(1.).to_array().to_vec();
            }
        }
        if index == 1 {
            clip.events = [AnimationEventMarker { name:"测试".into(), start:0.1, end:Some(0.5), params:json!({"a":1}) }].into();
        }
        doc.insert_clip(index, &clip, None).unwrap();
    }
    let before = doc.clips.clone();
    let layers = [MixLayer::new(0,1.), MixLayer { start:0.25, duration:0.5, root:Some(1), in_point:0.25,
        out_point:0.75, speed:2., looping:true, fade_in:0.125, fade_out:0.125, ..MixLayer::new(1,1.) }];
    let snapshot = doc.bake_mix(&layers, 16., &AtomicBool::new(false)).unwrap();
    let result = &snapshot.clip;
    let local = |t| sampled_local(&doc.nodes, &result.channels, t);
    assert_eq!(local(0.375)[0].translation.x,0.75);
    assert_eq!(local(0.375)[1].translation.x,3.);
    assert_eq!(local(0.375)[2].translation.x,3.);
    assert!(local(0.375)[2].rotation.abs_diff_eq(bevy::math::Quat::from_rotation_y(0.5),1e-5));
    assert_eq!(local(0.3125)[1].translation.x,(0.625+2.25)/2.);
    assert_eq!(local(0.5)[1].translation.x,1.5);
    assert_eq!(local(0.75)[1].translation.x,1.5);
    assert_eq!(result.events.iter().map(|m| (m.start,m.end)).collect::<Vec<_>>(),
        [(0.25,Some(0.375)),(0.5,Some(0.625))]);
    assert_eq!(doc.clips,before);
    let append = Edit::ClipSlot { position:2, snapshot, insert_forward:true };
    append.apply(&mut doc,true).unwrap();
    let reopened = AnimationDocument::from_glb_bytes(std::path::Path::new("mix.glb"),doc.encode().unwrap()).unwrap();
    assert!(reopened.rig_is_baked(2));
    assert_eq!(reopened.clips[2].events,doc.clips[2].events);
    assert_eq!(reopened.clips[2].channels,doc.clips[2].channels);
    append.apply(&mut doc,false).unwrap();
    assert_eq!(doc.clips,before);
    append.apply(&mut doc,true).unwrap();
    assert_eq!(doc.clips,reopened.clips);
}

#[test]
fn mix_shifted_step_uses_mapped_key_times_and_keeps_the_last_loop_pose() {
    let mut doc = rig_source();
    motion(&mut doc);
    let track = &mut doc.clips[0].channels[0];
    track.set_interpolation("STEP").unwrap();
    for (key, x) in track.keys.iter_mut().zip([1., 2., 4.]) { key.value[0] = x; }
    let layer = MixLayer { start: 3., duration: 2.22, looping: true, ..MixLayer::new(0, 1.11) };
    let result = doc.bake_mix(&[layer], 10., &AtomicBool::new(false)).unwrap();
    let x = |t| result.clip.channels[0].sample(t)[0];
    for cycle in 0..2 {
        let origin = 3. + f64::from(cycle) * f64::from(layer.out_point);
        let edge = (origin + f64::from(0.37_f32)) as f32;
        assert_eq!(x(origin as f32), 1.);
        assert_eq!(x(edge.next_down()), 1.);
        assert_eq!(x(edge), 2.);
    }
    assert_eq!(x(layer.end().next_down()), 2.);
    assert_eq!(x(layer.end()), 4.);
}

#[test]
fn mix_inverted_mask_overwrites_large_lower_values_exactly_outside_the_subtree() {
    let mut doc = rig_source();
    for (index, x) in [1e8, 1.].into_iter().enumerate() {
        let mut clip = doc.create_clip().unwrap();
        for c in clip.channels.iter_mut().filter(|c| c.path == "translation") {
            for key in &mut c.keys { key.value[0] = x; }
        }
        doc.insert_clip(index, &clip, None).unwrap();
    }
    let layers = [MixLayer::new(0, 1.), MixLayer { root: Some(1), inverted: true, ..MixLayer::new(1, 1.) }];
    let result = doc.bake_mix(&layers, 10., &AtomicBool::new(false)).unwrap();
    let pose = sampled_local(&doc.nodes, &result.clip.channels, 0.5);
    assert_eq!(pose[0].translation.x, 1.);
    assert_eq!(pose[1].translation.x, 1e8);
    assert_eq!(pose[2].translation.x, 1e8);
}

#[test]
fn mix_rejects_stale_empty_invalid_or_cancelled_layers() {
    let mut doc = rig_source();
    motion(&mut doc);
    let layer = MixLayer::new(0,1.);
    let cancel = AtomicBool::new(false);
    for invalid in [MixLayer { root:Some(1), ..layer }, MixLayer { in_point:1.,..layer },
        MixLayer { speed:0.,..layer }, MixLayer { clip_id:9,..layer }, MixLayer { weight:0.,..layer }] {
        assert!(doc.bake_mix(&[invalid],20.,&cancel).is_err());
    }
    assert!(doc.bake_mix(&[layer],20.,&AtomicBool::new(true)).is_err());
    assert_eq!(doc.clips.len(),1);
}

#[test]
fn controls_and_constraint_types_round_trip_and_disabled_ik_is_fk() {
    let doc = rig_source();
    assert_eq!(doc.rig().controllers, [3,4]);
    assert_eq!(doc.nodes[3].parent, None);
    assert_eq!(doc.joint_slot(3), Some(3));
    assert!(doc.can_animate_node(3));
    let mut draft = doc.clone();
    for kind in [
        RigKind::TwoBoneIk {pole:Some(4)}, RigKind::Parent,
        RigKind::Copy {translation:true,rotation:false,scale:true}, RigKind::Aim {axis:Vec3::X},
        RigKind::ChainIk {length:2}, RigKind::Twist {length:2, axis:Vec3::Y},
        RigKind::Spring {stiffness:100., damping:16.},
    ] {
        let c = constraint(kind);
        draft = edit(&draft, RigEdit::Add(c));
        assert_eq!(draft.rig().constraints, [c]);
        let mut active = draft.clone();
        motion(&mut active);
        let snapshot = active.bake_rig(0, 30., &AtomicBool::new(false)).unwrap();
        active.insert_clip(1, &snapshot.clip, Some(&snapshot)).unwrap();
        let bytes = active.encode().unwrap();
        bevy::gltf::gltf::Gltf::from_slice(&bytes).unwrap();
        let reloaded = AnimationDocument::from_glb_bytes(std::path::Path::new("kinematics.glb"), bytes).unwrap();
        assert_eq!(reloaded.rig().constraints, [c]);
        assert!(reloaded.rig_is_baked(1));
        assert_eq!(reloaded.clips[1].duration(), 1.11);
        let mut fk = c;
        fk.enabled = false;
        draft = edit(&draft, RigEdit::Replace {index:0,constraint:fk});
        assert_eq!(draft.rig().constraints, [fk]);
        let mut disabled = draft.clone();
        motion(&mut disabled);
        assert!(disabled.bake_rig(0,30.,&AtomicBool::new(false)).is_err());
        draft = edit(&draft, RigEdit::Remove {index:0});
    }
    assert_eq!(draft.rig(), doc.rig());
    assert_eq!(draft.source.json["extras"]["unknown"]["preserve"], 12);
}

#[test]
fn invalid_edits_and_deleting_a_referenced_controller_leave_original_intact() {
    let doc = edit(&rig_source(), RigEdit::Add(constraint(RigKind::TwoBoneIk {pole:Some(4)})));
    let mut draft = doc.source_structure().clone();
    let before = draft.encode().unwrap();
    for invalid in [
        RigEdit::Remove {index:1},
        RigEdit::AddController {name:"Target".into(),translation:Vec3::ZERO},
        RigEdit::Add(RigConstraint {target:2,..constraint(RigKind::Parent)}),
        RigEdit::Add(RigConstraint {weight:f32::NAN,..constraint(RigKind::Parent)}),
        RigEdit::Add(constraint(RigKind::ChainIk {length:99})),
    ] {
        assert!(draft.edit_rig(invalid).is_err());
        assert_eq!(draft.encode().unwrap(), before);
    }
    for node in [2,3,4] {
        assert!(draft.edit_joint(JointEdit::Delete {node}).is_err());
        assert_eq!(draft.encode().unwrap(), before);
    }
    draft.edit_rig(RigEdit::Remove {index:0}).unwrap();
    draft.edit_joint(JointEdit::Delete {node:3}).unwrap();
    assert_eq!(draft.json["extras"][RIG]["controllers"], json!([4]));
    draft.json["extras"][RIG]["future"] = json!(123);
    let before = draft.encode().unwrap();
    assert!(draft.edit_rig(RigEdit::Add(constraint(RigKind::Parent))).is_err());
    assert_eq!(draft.encode().unwrap(), before);
}

#[test]
fn structure_edits_cannot_retarget_an_existing_chain_even_when_disabled() {
    // 父链 0 → 1 → 5 → 2 足够长。插骨、溶解或换父后链长仍合法，但受控骨会被悄悄替换。
    let mut base = rig_source().source_structure().clone();
    assert_eq!(base.edit_joint(JointEdit::Insert {node:2, factor:0.5}).unwrap(), Some(5));
    for c in [
        constraint(RigKind::TwoBoneIk {pole:Some(4)}),
        RigConstraint {enabled:false, ..constraint(RigKind::ChainIk {length:2})},
        RigConstraint {weight:0., ..constraint(RigKind::Twist {length:2, axis:Vec3::Y})},
    ] {
        let mut draft = base.clone();
        draft.edit_rig(RigEdit::Add(c)).unwrap();
        let before = draft.encode().unwrap();
        for action in [
            JointEdit::Insert {node:2, factor:0.5},
            JointEdit::Dissolve {node:5},
            JointEdit::Reparent {node:2, parent:Some(1)},
        ] {
            assert!(draft.edit_joint(action.clone()).unwrap_err().contains("实际驱动"));
            assert_eq!(draft.encode().unwrap(), before);
            base.clone().edit_joint(action).unwrap();
        }
        draft.edit_joint(JointEdit::Rename {node:5, name:"Elbow".into()}).unwrap();
    }
}

#[test]
fn tree_moves_preserve_chains_and_cannot_detach_rig_nodes_from_the_source() {
    use GlbParent::{Node, Scene};
    let mut source = rig_source().source_structure().clone();
    let mut destination = source.clone();
    source.edit_joint(JointEdit::Insert {node:2, factor:0.5}).unwrap();
    let pole = source.create_folder(Scene(0), "Pole target").unwrap();
    let wrapper = source.create_folder(Scene(0), "Controls").unwrap();
    source.edit_rig(RigEdit::Add(constraint(RigKind::TwoBoneIk {pole:Some(pole)}))).unwrap();
    // 同一文件整理目标层级不会改绑。将目标移入受控分支则成环，普通树拖动也必须拒绝。
    source.move_node(3, Node(wrapper)).unwrap();
    let before = source.encode().unwrap();
    let other = destination.encode().unwrap();
    assert!(source.move_node(2, Node(1)).unwrap_err().contains("实际驱动"));
    assert!(source.move_node(wrapper, Node(2)).unwrap_err().contains("循环"));
    assert!(source.remove_empty_folder(pole).is_err());
    // 4 是未被约束使用的控制器，移植子树同样不能丢失它的文件级身份。
    for node in [0, 2, 4, pole, wrapper] {
        assert!(source.transfer_node_to(node, &mut destination, Scene(0)).is_err());
        assert_eq!(source.encode().unwrap(), before);
        assert_eq!(destination.encode().unwrap(), other);
    }
    let loose = source.create_folder(Scene(0), "Props").unwrap();
    source.transfer_node_to(loose, &mut destination, Scene(0)).unwrap();
}

#[test]
fn body_colliders_round_trip_with_legacy_rig_and_baked_subframes() {
    use crate::types::PoseProperty;
    let spring = constraint(RigKind::Spring { stiffness: 100., damping: 16. });
    let old = edit(&rig_source(), RigEdit::Add(spring));
    let original = &old.source.json["extras"][RIG];
    assert!(original.get("colliders").is_none());
    assert!(old.rig().colliders.is_empty());

    let sphere = BodyCollider { start: 4, end: None, radius: 0.12 };
    let capsule = BodyCollider { start: 0, end: Some(1), radius: 0.18 };
    let first = edit(&old, RigEdit::AddCollider(sphere));
    let mut doc = edit(&first, RigEdit::AddCollider(capsule));
    assert!(doc.source.json["extras"][RIG]["colliders"][0].get("end").is_none());
    motion(&mut doc);
    // 节点 4 不在受控链或目标的祖先中，只有碰撞依赖会把这枚帧间键带入烘焙。
    let mut body = doc.create_pose_tracks(&doc.clips[0], &[(4, PoseProperty::Translation)]).unwrap().remove(0);
    body.insert_key(0.28, vec![1., 2., 3.]).unwrap();
    doc.clips[0].channels.push(body.clone());
    let snapshot = doc.bake_rig(0, 20., &AtomicBool::new(false)).unwrap();
    assert!(snapshot.clip.channels.iter().any(|c| c.node == 2 && c.path == "translation"
        && c.keys.iter().any(|k| k.time == 0.28)));
    assert!(snapshot.clip.channels.contains(&body));
    doc.insert_clip(1, &snapshot.clip, Some(&snapshot)).unwrap();
    let bytes = doc.encode().unwrap();
    bevy::gltf::gltf::Gltf::from_slice(&bytes).unwrap();
    let disk = AnimationDocument::from_glb_bytes(std::path::Path::new("身体碰撞.glb"), bytes).unwrap();
    assert_eq!(disk.rig().colliders, [sphere, capsule]);
    assert_eq!(disk.rig().constraints, [spring]);
    assert!(!disk.rig_is_baked(0) && disk.rig_is_baked(1));
    assert!(disk.bake_rig(1, 20., &AtomicBool::new(false)).is_err());
    let back = edit(&edit(&disk, RigEdit::RemoveCollider { index: 0 }), RigEdit::RemoveCollider { index: 0 });
    assert_eq!(&back.source.json["extras"][RIG], original);
    assert_eq!(back.source.json["extras"]["unknown"]["preserve"], 12);
}

#[test]
fn standalone_colliders_validate_before_the_first_spring_and_clear_cleanly() {
    let source = test_scene(&json!({
        "asset":{"version":"2.0"}, "scene":0, "scenes":[{"nodes":[0]}],
        "nodes":[{"name":"Chest","extras":{"feathrise_joint":true}}]
    }));
    let sphere = BodyCollider { start: 0, end: None, radius: 0.2 };
    let mut draft = source.source_structure().clone();
    let before = draft.encode().unwrap();
    for bad in [
        BodyCollider { start: 1, ..sphere }, BodyCollider { end: Some(1), ..sphere },
        BodyCollider { radius: 0., ..sphere }, BodyCollider { radius: -0.1, ..sphere },
        BodyCollider { radius: f32::NAN, ..sphere }, BodyCollider { radius: f32::INFINITY, ..sphere },
    ] {
        assert!(draft.edit_rig(RigEdit::AddCollider(bad)).is_err());
        assert_eq!(draft.encode().unwrap(), before);
    }
    let first = edit(&source, RigEdit::AddCollider(sphere));
    let revised = BodyCollider { radius: 0.3, ..sphere };
    let next = edit(&first, RigEdit::ReplaceCollider { index: 0, collider: revised });
    assert_eq!(next.rig().colliders, [revised]);
    let mut draft = next.source_structure().clone();
    let before = draft.encode().unwrap();
    for invalid in [
        RigEdit::RemoveCollider { index: 1 }, RigEdit::ReplaceCollider { index: 1, collider: sphere },
        RigEdit::ReplaceCollider { index: 0, collider: revised },
        RigEdit::ReplaceCollider { index: 0, collider: BodyCollider { start: 1, ..sphere } },
    ] {
        assert!(draft.edit_rig(invalid).is_err());
        assert_eq!(draft.encode().unwrap(), before);
    }
    let cleared = edit(&next, RigEdit::RemoveCollider { index: 0 });
    assert!(cleared.source.json["extras"].get(RIG).is_none());
}

#[test]
fn both_collider_endpoints_protect_structure_and_follow_node_identity() {
    use GlbParent::{Node, Scene};
    let mut source = rig_source().source_structure().clone();
    let mut other = source.clone();
    let start = source.create_folder(Scene(0), "Chest").unwrap();
    let end = source.create_folder(Scene(0), "Neck").unwrap();
    let shape = BodyCollider { start, end: Some(end), radius: 0.2 };
    source.edit_rig(RigEdit::AddCollider(shape)).unwrap();
    source.edit_rig(RigEdit::Add(constraint(RigKind::Spring { stiffness: 90., damping: 9. }))).unwrap();
    source.rename_node(start, "Torso").unwrap();
    source.move_node(end, Node(1)).unwrap();
    assert_eq!(RigDefinition::decode(&source.json).unwrap().colliders, [shape]);
    let before = source.encode().unwrap();
    let destination = other.encode().unwrap();
    for endpoint in [start, end] {
        assert!(source.remove_empty_folder(endpoint).is_err());
        assert!(source.transfer_node_to(endpoint, &mut other, Scene(0)).is_err());
        // 受控节点 2 依赖碰撞端点，端点换到 2 下会产生跨分支反馈。
        assert!(source.move_node(endpoint, Node(2)).is_err());
        assert_eq!(source.encode().unwrap(), before);
        assert_eq!(other.encode().unwrap(), destination);
    }
    source.edit_rig(RigEdit::RemoveCollider { index: 0 }).unwrap();
    source.remove_empty_folder(start).unwrap();
    source.transfer_node_to(end, &mut other, Scene(0)).unwrap();
}

#[test]
fn collider_edits_read_locked_bodies_but_respect_locked_spring_outputs() {
    use crate::data::{BONE_LOCKED, BoneCollectionEdit::SetLocked, tests::with_bone_group};
    let source = edit(&rig_source(), RigEdit::Add(constraint(RigKind::Spring { stiffness: 60., damping: 8. })));
    let shape = BodyCollider { start: 0, end: Some(4), radius: 0.18 };
    let lock = |node| with_bone_group(&source, &[node], SetLocked { index: 0, locked: true });
    let mut body_locked = edit(&lock(4), RigEdit::AddCollider(shape)).source_structure().clone();
    assert!(body_locked.edit_joint(JointEdit::Delete { node: 4 }).is_err());
    let mut free = edit(&source, RigEdit::AddCollider(shape)).source_structure().clone();
    assert!(free.edit_joint(JointEdit::Delete { node: 4 }).is_err());
    free.edit_rig(RigEdit::RemoveCollider { index: 0 }).unwrap();
    free.edit_joint(JointEdit::Delete { node: 4 }).unwrap();
    let mut output_locked = lock(2).source_structure().clone();
    assert_eq!(output_locked.edit_rig(RigEdit::AddCollider(shape)), Err(BONE_LOCKED.into()));
}

#[test]
fn spring_bake_preserves_target_subframes_and_ignores_unrelated_keys() {
    use crate::types::PoseProperty;
    let mut doc = edit(&rig_source(), RigEdit::Add(constraint(RigKind::Spring {stiffness:100., damping:16.})));
    motion(&mut doc);
    let cancel = AtomicBool::new(false);
    let bake = |doc: &AnimationDocument| doc.bake_rig(0, 20., &cancel).unwrap().clip;
    let original = bake(&doc);
    let driven = |clip: &crate::data::Clip| clip.channels.iter()
        .find(|c| c.node == 2 && c.path == "translation").unwrap().keys.clone();
    let expected = driven(&original);
    assert!(expected.iter().any(|k| k.time == 0.37));
    // 未用作极向的独立控制器保留自己的帧间键，不能让弹簧多积分一步。
    let mut track = doc.create_pose_tracks(&doc.clips[0], &[(4, PoseProperty::Translation)]).unwrap().remove(0);
    track.insert_key(0.28, vec![1.,2.,3.]).unwrap();
    doc.clips[0].channels.push(track.clone());
    let result = bake(&doc);
    assert!(result.channels.contains(&track));
    assert_eq!(driven(&result), expected);
}

#[test]
fn copied_location_bakes_only_driven_keys_and_survives_save_undo_rename_and_reopen() {
    let directory = TemporaryDirectory::new();
    let path = directory.0.join("控制骨架.glb");
    std::fs::write(&path, rig_source().encode().unwrap()).unwrap();
    let mut doc = AnimationDocument::load(&path).unwrap();
    let before = Arc::new(doc.clone());
    let kind = RigKind::Copy {translation:true,rotation:false,scale:false};
    let changed = edit(&doc, RigEdit::Add(constraint(kind)));
    let structure = Edit::Structure {before,after:Arc::new(changed),origin:StructureOrigin::General};
    structure.apply(&mut doc, true).unwrap();
    structure.apply(&mut doc, false).unwrap();
    assert!(doc.rig().constraints.is_empty());
    structure.apply(&mut doc, true).unwrap();
    motion(&mut doc);
    let original = doc.clips[0].clone();
    assert!(doc.bake_rig(0, 0., &AtomicBool::new(false)).is_err());
    assert!(doc.bake_rig(0, 20., &AtomicBool::new(true)).is_err());
    let snapshot = doc.bake_rig(0, 20., &AtomicBool::new(false)).unwrap();
    let append = Edit::ClipSlot {position:1,snapshot,insert_forward:true};
    append.apply(&mut doc, true).unwrap();
    assert_eq!(doc.clips[0],original);
    assert!(!doc.rig_is_baked(0) && doc.rig_is_baked(1));
    assert!(doc.bake_rig(1, 20., &AtomicBool::new(false)).is_err());
    let baked = &doc.clips[1];
    assert_eq!(baked.channels.len(),2);
    assert_eq!(baked.channels[0],original.channels[0]);
    assert_eq!(baked.channels[1].node,2);
    assert_eq!(baked.channels[1].path,"translation");
    assert_eq!(baked.duration(),1.11);
    assert!(baked.channels[1].keys.iter().any(|k| k.time == 0.37));
    for key in &baked.channels[1].keys {
        let local = sampled_local(&doc.nodes, &baked.channels, key.time);
        let world = crate::data::world_matrices_under(&doc.nodes,&local,bevy::prelude::Mat4::IDENTITY);
        assert!(world[2].w_axis.abs_diff_eq(world[3].w_axis,1e-5));
    }
    let mut saved = doc.save_rebased(&path).unwrap();
    append.apply(&mut saved, false).unwrap();
    assert_eq!(saved.clips, [original.clone()]);
    append.apply(&mut saved, true).unwrap();
    assert!(saved.rig_is_baked(1));
    saved.clips[1].name = "保留控制结果".into();
    let copy = saved.duplicate_clip(1).unwrap();
    saved.insert_clip(2,&copy.clip,Some(&copy)).unwrap();
    saved.save(&path).unwrap();
    let disk = AnimationDocument::load(&path).unwrap();
    assert_eq!(disk.clips,saved.clips);
    assert_eq!(disk.rig(),doc.rig());
    assert!(!disk.rig_is_baked(0) && disk.rig_is_baked(1) && disk.rig_is_baked(2));
    assert_eq!(disk.source.json["extras"]["unknown"]["preserve"],12);
    bevy::gltf::gltf::Gltf::from_slice(disk.disk_bytes()).unwrap();
}
