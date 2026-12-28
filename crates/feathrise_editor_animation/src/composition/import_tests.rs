//! 多来源动作导入复用正式命令、历史、试播与保存，验证同名和多骨架不能靠显示行号决定归属。

use super::*;
use crate::{
    data::{AnimationEventMarker, BoneCollectionEdit, Keyframe, tests::{TemporaryDirectory, test_scene, with_bone_group}},
    editing, mix,
    resources::{AnimationEditorState, Metadata, Session, StructureOrigin, TransferFile, TransferWork},
    types::Command,
};
use feathrise_editor_animation_model::host::AnimationProjectIdentity;
use feathrise_editor_core::retirement::AuthoringRetirement;
use serde_json::json;
use std::{fs, path::Path, sync::atomic::{AtomicBool, Ordering}};

fn rows(last: usize) -> [ContentSpan; 1] {
    [ContentSpan { kind: ContentKind::Animation, first: 0, last }]
}

fn load(name: &str, bytes: &[u8]) -> AnimationDocument {
    AnimationDocument::from_glb_bytes(Path::new(name), bytes.to_vec()).unwrap()
}

fn command(target: &AnimationDocument, source: &Arc<AnimationDocument>, plan: &ClipImportPlan,
    ticket: &Weak<()>, prepared: Option<Edit>) -> Result<Edit, String> {
    editing::build(target, Command::ImportClips {
        source: source.clone(), rows: rows(plan.rows.len() - 1).into(), adapt: plan.adapt,
        ticket: ticket.clone(), plan: Some(Arc::new(plan.clone())), prepared,
    })
}

fn marker(name: &str) -> Arc<[AnimationEventMarker]> {
    [AnimationEventMarker { name: name.into(), start: 0., end: None, params: json!({}) }].into()
}

#[test]
fn same_file_paste_keeps_the_original_joint_when_two_skins_are_visible() {
    let mut target = test_scene(&json!({
        "asset":{"version":"2.0"}, "scenes":[{"nodes":[0,1]}],
        "nodes":[{"name":"Root"},{"name":"Root"}],
        "skins":[{"joints":[0]},{"joints":[1]}]
    }));
    let mut clip = target.new_imported_clip("步行");
    clip.push_transform_channel(1, "Root", "translation",
        [0.,1.].map(|time| Keyframe { time, value:vec![time,0.,0.],
            in_tangent:vec![], out_tangent:vec![] }).into()).unwrap();
    target.clips.push(clip);
    let mut target = load("同行.glb", &target.encode().unwrap());
    assert_eq!(target.clip_import_skins(false, &AtomicBool::new(false)).unwrap(), [0,1]);

    // 同文件 Ctrl+V 走 queue_paste，没有跨文件的选骨架面板。必须能粘贴且沿用原关节。
    let owner = Arc::new(());
    let edit = editing::build(&target, Command::ImportClips {
        source:Arc::new(target.clone()), rows:rows(0).into(), adapt:false,
        ticket:Arc::downgrade(&owner), plan:None, prepared:None,
    }).unwrap();
    edit.apply(&mut target, true).unwrap();
    assert_eq!(target.clips.len(), 2);
    assert_eq!(target.clips[1].channels[0].node, 1);
    assert_ne!(target.clips[0].name, target.clips[1].name);
    edit.replay(&mut target, false).unwrap();
    assert_eq!(target.clips.len(), 1);
    edit.replay(&mut target, true).unwrap();
    assert_eq!(target.clips[1].channels[0].node, 1);
}

#[test]
fn two_same_name_files_keep_unique_actions_and_stable_indices_after_removing_sources() {
    let temp = TemporaryDirectory::new();
    let path = temp.0.join("侠客.glb");
    fs::write(&path, super::tests::MODEL).unwrap();
    let mut doc = AnimationDocument::load(&path).unwrap();
    let owner = Arc::new(());
    let ticket = Arc::downgrade(&owner);
    for (i, name) in ["挥剑", "挥剑_2"].into_iter().enumerate() {
        let source_path = temp.0.join(format!("动作{i}.glb"));
        let mut action = load("独立动作.glb", super::tests::ACTION);
        action.clips[0].name = "挥剑".into();
        action.clips[0].channels[0].keys[0].value[0] = i as f32;
        action.clips[0].events = marker(name);
        let bytes = action.encode().unwrap();
        fs::write(&source_path, &bytes).unwrap();
        let source = Arc::new(AnimationDocument::load(&source_path).unwrap());
        let plan = clip_import_plan(&doc, &source, &rows(0), false, &ticket, Arc::default()).unwrap();
        assert_eq!(plan.requires_confirmation(), i != 0);
        assert_eq!(plan.rows[0].action, ClipImportAction::Append(name.into()));
        if i != 0 { assert!(import_with_plan(&doc, &source, &rows(0), false, &ticket, None, None).is_err()); }
        let edit = command(&doc, &source, &plan, &ticket, None).unwrap();
        edit.apply(&mut doc, true).unwrap();
        assert_eq!(fs::read(&source_path).unwrap(), bytes);
        fs::remove_file(&source_path).unwrap();
        assert_eq!(doc.clips[i].source_index, i);
        edit.replay(&mut doc, false).unwrap();
        assert_eq!(doc.clips.len(), i);
        edit.replay(&mut doc, true).unwrap();
        doc = doc.save_rebased(&path).unwrap();
    }
    let saved = AnimationDocument::load(&path).unwrap();
    assert_eq!(saved.clips.len(), 2);
    for (i, name) in ["挥剑", "挥剑_2"].into_iter().enumerate() {
        assert_eq!(saved.clips[i].name, name);
        assert_eq!(saved.clips[i].channels[0].sample(0.)[0], i as f32);
        assert_eq!(saved.clips[i].events[0].name, name);
    }
}

#[test]
fn one_batch_replaces_a_sparse_target_skips_renames_and_round_trips_undo_after_save() {
    let temp = TemporaryDirectory::new();
    let path = temp.0.join("已有动作.glb");
    let mut doc = load("空角色.glb", super::tests::MODEL);
    let mut source = load("挥剑.glb", super::tests::ACTION);
    let original = source.clips[0].clone();
    for name in ["待删", "保留槽名", "原动作"] {
        source.clips[0].name = name.into();
        source.clips[0].events = marker(name);
        import(&doc, &source, &rows(0), false).unwrap().apply(&mut doc, true).unwrap();
    }
    let change = doc.end_change(&doc.clips[1], doc.clips[1].duration() + 2.).unwrap();
    Edit::Channels { clip: 1, values: Arc::default(), duration: Some(change), preserve_pose_bone: false,
        appended: Arc::default(), first_appended: doc.clips[1].channels.len() }.apply(&mut doc, true).unwrap();
    fs::write(&path, doc.encode().unwrap()).unwrap();
    doc = AnimationDocument::load(&path).unwrap();
    let remove = Edit::ClipSlot { position: 0, snapshot: doc.snapshot_clip(0).unwrap(), insert_forward: false };
    remove.apply(&mut doc, true).unwrap();
    let before = doc.clips.clone();
    let previous = Metadata::new(&doc).durations;
    // 重新生成合法通道序号，随后两行分别跳过和改名。
    let mut generated = source.new_imported_clip("同名");
    generated.push_existing_channel(original.channels[4].clone()).unwrap();
    generated.events = marker("替换通知");
    source.clips.clear();
    for i in 0..3 {
        let mut action = generated.clone();
        action.source_index = i + 1;
        source.clips.push(action);
    }
    let source = Arc::new(source);
    let owner = Arc::new(());
    let ticket = Arc::downgrade(&owner);
    let mut plan = clip_import_plan(&doc, &source, &rows(2), false, &ticket, Arc::default()).unwrap();
    plan.rows[0].action = ClipImportAction::Replace(1);
    plan.rows[1].action = ClipImportAction::Skip;
    plan.rows[2].action = ClipImportAction::Append("  新片段  ".into());
    let edit = command(&doc, &source, &plan, &ticket, None).unwrap();
    assert_eq!(edit.target(), (0, 0));
    edit.apply(&mut doc, true).unwrap();
    assert_eq!(doc.clips.iter().map(|c| c.source_index).collect::<Vec<_>>(), [1, 2, 3]);
    assert_eq!(doc.clips[1], before[1]);
    assert_eq!(doc.clips[2].name, "新片段");
    let updated = doc.clips.clone();
    // 磁盘仍是旧片段。用删除留下空号后的稳定编号同时复制替换稿和未改动的原动作，再交换副本名称。
    let cancel = AtomicBool::new(false);
    let frozen = [ContentSpan { kind: ContentKind::Animation, first: 1, last: 2 }];
    let copies = doc.duplicate_selected_clips(&frozen, Some(2), &cancel).unwrap();
    let [a, b] = [3, 4].map(|row| copies.content_at(ContentKind::Animation, row).unwrap().0);
    assert!(copies.renamed_clip_name(a.id, &copies.clips[4].name).is_err());
    let names = copies.preview_content_renames(&[a, b], |item, _|
        copies.clips[if item == a { 4 } else { 3 }].name.clone(), &cancel).unwrap();
    let renamed = Arc::new(copies.rename_content(&names, &cancel).unwrap());
    let duplicate = Edit::Structure { before: Arc::new(doc.clone()), after: copies.clone(), origin: StructureOrigin::ClipCopies };
    let swap = Edit::Structure { before: copies, after: renamed, origin: StructureOrigin::BatchRename };
    duplicate.apply(&mut doc, true).unwrap();
    swap.apply(&mut doc, true).unwrap();
    assert_eq!(fs::read(&path).unwrap(), doc.disk_bytes().as_ref());
    doc = doc.save_rebased(&path).unwrap();
    let combined = AnimationDocument::load(&path).unwrap();
    assert_eq!(combined.clips[3].name, "原动作 副本");
    assert_eq!(combined.clips[4].name, "保留槽名 副本");
    for (original, copy) in [(0, 3), (1, 4)] {
        assert_eq!(combined.clips[copy].channels, combined.clips[original].channels);
        assert_eq!(combined.clips[copy].events, combined.clips[original].events);
    }
    assert_eq!(combined.clips[3].events[0].name, "替换通知");
    assert!(combined.clip_duration(&combined.clips[3]) < previous[0]);
    // 保存后逐笔撤销本文件命令，原来的替换和追加仍须作为一笔独立历史恢复。
    swap.replay(&mut doc, false).unwrap();
    assert_eq!(doc.clips[3].name, "保留槽名 副本");
    duplicate.replay(&mut doc, false).unwrap();
    assert_eq!(doc.clips, updated);
    doc = doc.save_rebased(&path).unwrap();
    let disk = AnimationDocument::load(&path).unwrap();
    assert_eq!(disk.clips[0].name, "保留槽名");
    assert_eq!(disk.clips[0].events[0].name, "替换通知");
    assert_eq!(disk.clips[0].channels.len(), 1);
    assert_eq!(disk.clips[0].channels[0].node, 4);
    assert!(disk.clip_duration(&disk.clips[0]) < previous[0]);
    edit.replay(&mut doc, false).unwrap();
    assert_eq!(doc.clips, before);
    assert_eq!(Metadata::new(&doc).durations, previous);
    doc = doc.save_rebased(&path).unwrap();
    assert_eq!(doc.clips, before);
    assert_eq!(AnimationDocument::load(&path).unwrap().clips[0].events[0].name, "保留槽名");
    edit.replay(&mut doc, true).unwrap();
    assert_eq!(doc.clips, updated);
    assert_eq!(doc.save_rebased(&path).unwrap().clips, updated);
}

fn branch_source() -> AnimationDocument {
    let mut doc = test_scene(&json!({
        "asset":{"version":"2.0"}, "scenes":[{"nodes":[0]}],
        "nodes":[{"name":"Root","children":[1]}, {"name":"Hand","children":[2]}, {"name":"Sword"}]
    }));
    let mut clip = doc.new_imported_clip("行走");
    for index in 0..3 {
        clip.push_transform_channel(index, &doc.nodes[index].name, "translation",
            [0.,1.].map(|time| Keyframe { time, value: vec![time,0.,0.],
                in_tangent: vec![], out_tangent: vec![] }).into()).unwrap();
    }
    doc.clips.push(clip);
    doc
}

fn two_rigs() -> AnimationDocument {
    test_scene(&json!({
        "asset":{"version":"2.0"}, "scenes":[{"nodes":[0,3,4,7,8]}, {"nodes":[9]}],
        "nodes":[{"name":"Root","children":[1]}, {"name":"Hand","children":[2]}, {"name":"Sword"},
            {"mesh":0,"skin":0}, {"name":"Root","children":[5]}, {"name":"Hand","children":[6]},
            {"name":"Sword"}, {"mesh":0,"skin":1}, {"mesh":0,"skin":1}, {"mesh":0,"skin":2}],
        "meshes":[{"primitives":[]}], "skins":[{"joints":[0,1]}, {"joints":[4,5]}, {"joints":[9]}]
    }))
}

#[test]
fn two_independent_skin_copies_receive_motion_only_on_the_chosen_skeleton() {
    use crate::data::{ContentItem, GlbParent};
    let rig = load("骨架.glb", super::tests::MODEL);
    let source = Arc::new(load("外部动作.glb", super::tests::ACTION));
    let mut target = test_scene(&json!({"asset":{"version":"2.0"}}));
    let owner = Arc::new(());
    let ticket = Arc::downgrade(&owner);
    // 逐次只加入 Skin，采用正式重编码后的文档，不用虚构网格帮助匹配同名关节。
    let skin = ContentItem { kind: ContentKind::Skin, id: 0 };
    for count in 1..=2 {
        target = target.edit_structure(|glb| glb.copy_selection_from(&rig, &[skin], GlbParent::Scene(0),
            Path::new("."), &AtomicBool::new(false))).unwrap();
        assert_eq!(target.content_count(ContentKind::Skin), count);
        assert!(target.source_structure().json().get("meshes").is_none());
        let mut plan = clip_import_plan(&target, &source, &rows(0), false, &ticket, Arc::default()).unwrap();
        assert!(clip_import_plan(&target, &source, &rows(0), true, &ticket, Arc::default()).is_err());
        if count == 1 {
            assert_eq!((plan.skins, plan.skin), (vec![0], Some(0)));
            assert!(Plan::read_for_skin(&source, &target, 0, &plan.cancel).is_err(), "独立骨架不能替代实际蒙皮做适配");
            continue;
        }
        assert_eq!(plan.skins, [0, 1]);
        assert!(plan.requires_confirmation() && plan.skin.is_none());
        assert!(command(&target, &source, &plan, &ticket, None).is_err());
        plan.skin = Some(1);
        let edit = command(&target, &source, &plan, &ticket, None).unwrap();
        edit.apply(&mut target, true).unwrap();
        assert!(target.clips[0].channels.iter().map(|c| c.node).eq(5..10));
        edit.replay(&mut target, false).unwrap();
        assert!(target.clips.is_empty());
    }
}

#[test]
fn unbound_candidates_exclude_other_scene_bindings_and_invalid_unused_skins() {
    let doc = test_scene(&json!({
        "asset":{"version":"2.0"}, "scenes":[{"nodes":[0,2]}, {"nodes":[3,4,0]}],
        "nodes":[{"children":[1]}, {}, {"mesh":0,"skin":0}, {"mesh":0,"skin":1}, {}],
        "meshes":[{"primitives":[]}],
        "accessors":[{"type":"MAT4","count":1,"componentType":5126,"bufferView":99}],
        "skins":[{"joints":[0]}, {"joints":[0,1]}, {"joints":[1]}, {"joints":[4]},
            {"joints":[]}, {"joints":[1,1]}, {"joints":[99]}, {"joints":[0],"skeleton":1},
            {"joints":[1],"inverseBindMatrices":9}, {"joints":[0,2]}, {"joints":[1],"inverseBindMatrices":0}]
    }));
    // 另一场景的网格虽使用当前场景中可见的关节，也不能当成独立复制品。
    let cancel = AtomicBool::new(false);
    assert_eq!(doc.clip_import_skins(false, &cancel).unwrap(), [0, 2]);
    assert_eq!(doc.clip_import_skins(true, &cancel).unwrap(), [0]);
    assert!(doc.direct_clip_mapping(&branch_source(), Some(1), &cancel).is_err());
}

#[test]
fn selected_skin_maps_its_full_chain_and_non_joint_child_but_rejects_a_missing_or_different_rest_path() {
    let source = Arc::new(branch_source());
    let owner = Arc::new(());
    let ticket = Arc::downgrade(&owner);
    let mut target = two_rigs();
    let mut plan = clip_import_plan(&target, &source, &rows(0), false, &ticket, Arc::default()).unwrap();
    assert_eq!(plan.skins, [0, 1]);
    assert_eq!(plan.skin, None);
    assert!(command(&target, &source, &plan, &ticket, None).is_err());
    for skin in [0, 1, 2] {
        plan.skin = Some(skin);
        let edit = command(&target, &source, &plan, &ticket, None);
        if skin == 2 { assert!(edit.is_err()); continue; }
        let mut destination = target.clone();
        edit.unwrap().apply(&mut destination, true).unwrap();
        assert!(destination.clips[0].channels.iter().map(|c| c.node).eq((skin * 4)..(skin * 4 + 3)));
    }
    target = target.edit_structure(|s| s.set_node_transform(4, bevy::prelude::Transform::from_xyz(1.,0.,0.))).unwrap();
    plan = clip_import_plan(&target, &source, &rows(0), false, &ticket, Arc::default()).unwrap();
    plan.skin = Some(1);
    assert!(command(&target, &source, &plan, &ticket, None).is_err());
    let target = two_rigs().edit_structure(|s| s.rename_node(6, "Other")).unwrap();
    let mut plan = clip_import_plan(&target, &source, &rows(0), false, &ticket, Arc::default()).unwrap();
    plan.skin = Some(1);
    assert!(command(&target, &source, &plan, &ticket, None).is_err());
    assert!(target.clips.is_empty());
}

#[test]
fn adaptation_previews_only_the_chosen_rig_and_requires_confirmation_even_without_filtered_tracks() {
    use crate::retarget::{test_rig_scene, tests::test_rig};
    let mut source = test_rig(1., 0., 0.);
    let mut clip = source.new_imported_clip("抬臂");
    clip.push_transform_channel(4, &source.nodes[4].name, "rotation", [0., 1.].map(|time| Keyframe {
        time, value: bevy::prelude::Quat::from_rotation_z(0.7 * time).to_array().into(),
        in_tangent: vec![], out_tangent: vec![],
    }).into()).unwrap();
    source.clips.push(clip);
    let owner = Arc::new(());
    let ticket = Arc::downgrade(&owner);
    let single = test_rig(1., 0., -0.4);
    let plan = clip_import_plan(&single, &source, &rows(0), true, &ticket, Arc::default()).unwrap();
    assert!(plan.requires_confirmation() && !plan.conflicts && plan.filtered == 0);
    assert!(import_with_plan(&single, &source, &rows(0), true, &ticket, None, None).is_err());

    let mut scene = test_rig_scene(1., 0., -0.4);
    let mut second = scene["nodes"].as_array().unwrap().clone();
    for node in &mut second {
        if let Some(children) = node["children"].as_array_mut() {
            for child in children { *child = json!(child.as_u64().unwrap() + 17); }
        }
    }
    second[16]["skin"] = json!(1);
    scene["nodes"].as_array_mut().unwrap().extend(second);
    scene["scenes"][0]["nodes"] = json!([0, 16, 17, 33]);
    scene["skins"].as_array_mut().unwrap().push(json!({"joints": (18..33).collect::<Vec<_>>() }));
    let target = test_scene(&scene);
    source.clips[0].push_transform_channel(1, &source.nodes[1].name, "translation", vec![Keyframe {
        time: 0., value: vec![0., 1., 0.], in_tangent: vec![], out_tangent: vec![],
    }]).unwrap();
    let mut plan = clip_import_plan(&target, &source, &rows(0), true, &ticket, Arc::default()).unwrap();
    assert_eq!(plan.filtered, 1);
    assert!(prepare_clip_preview(&target, &source, &rows(0), &plan, 0, &ticket).is_err());
    plan.skin = Some(1);
    let preview = prepare_clip_preview(&target, &source, &rows(0), &plan, 0, &ticket).unwrap();
    let tracks = &preview.snapshot.clip.channels;
    assert!(tracks.iter().any(|track| track.node == 21));
    assert!(tracks.iter().all(|track| (18..33).contains(&track.node) && track.path == "rotation"));
    scene["skins"][0]["joints"][0] = json!(18);
    let shared = test_scene(&scene);
    let mut plan = clip_import_plan(&shared, &source, &rows(0), true, &ticket, Arc::default()).unwrap();
    plan.skin = Some(1);
    assert!(prepare_clip_preview(&shared, &source, &rows(0), &plan, 0, &ticket).is_err());
}

#[test]
fn private_references_block_only_the_affected_animation_during_transfer() {
    let raw = bevy::gltf::gltf::binary::Glb::from_slice(super::tests::ACTION).unwrap();
    let mut json: serde_json::Value = serde_json::from_slice(&raw.json).unwrap();
    let original = json["animations"][0].clone();
    json["animations"].as_array_mut().unwrap().push(original);
    json["animations"][1]["channels"][0]["target"]["extras"] = json!({"custom":{"node":4}});
    let input = bevy::gltf::gltf::binary::Glb { json: serde_json::to_vec(&json).unwrap().into(), ..raw };
    let source = load("私有引用.glb", &input.to_vec().unwrap());
    let target = load("目标.glb", super::tests::MODEL);
    source.check_complete_channels(&source.clips[1]).unwrap();
    assert!(import(&target, &source, &rows(0), false).is_ok());
    assert!(import(&target, &source, &rows(1), false).err().unwrap().contains("/extras/custom"));
    assert!(source.replacement_snapshots(1, source.clips[0].clone(), false).is_err());
    assert!(target.clips.is_empty());
}

#[test]
fn sampler_channel_and_target_private_indices_and_duplicate_tracks_cannot_be_lost_on_import() {
    let target = load("目标.glb", super::tests::MODEL);
    for (path, kind) in [("samplers/0", "animationSamplers"), ("channels/0", "channels"), ("channels/0/target", "target")] {
        let raw = bevy::gltf::gltf::binary::Glb::from_slice(super::tests::ACTION).unwrap();
        let mut json: serde_json::Value = serde_json::from_slice(&raw.json).unwrap();
        json.pointer_mut(&format!("/animations/0/{path}")).unwrap()["vendorNode"] = json!(3);
        let input = bevy::gltf::gltf::binary::Glb { json: serde_json::to_vec(&json).unwrap().into(), ..raw };
        let source = load("扩展字段.glb", &input.to_vec().unwrap());
        let error = import(&target, &source, &rows(0), false).err().unwrap();
        assert!(error.contains(&format!("{kind}/vendorNode")), "{error}");
    }
    let mut source = load("重复轨道.glb", super::tests::ACTION);
    let repeated = source.clips[0].channels[0].clone();
    source.clips[0].push_existing_channel(repeated).unwrap();
    assert!(import(&target, &source, &rows(0), false).err().unwrap().contains("重复目标通道"));
    assert!(target.clips.is_empty());
}

#[test]
fn importing_a_clip_cannot_drop_unresolved_material_tracks_or_block_an_unrelated_clip() {
    let target = load("目标.glb", super::tests::MODEL);
    for tracks in [json!({"placement-1":{}}), json!({"node:bad":{}}), json!([])] {
        let raw = bevy::gltf::gltf::binary::Glb::from_slice(super::tests::ACTION).unwrap();
        let mut json: serde_json::Value = serde_json::from_slice(&raw.json).unwrap();
        let mut second = json["animations"][0].clone();
        second["extras"]["feathrise_material_tracks"] = tracks;
        json["animations"].as_array_mut().unwrap().push(second);
        let input = bevy::gltf::gltf::binary::Glb { json: serde_json::to_vec(&json).unwrap().into(), ..raw };
        let source = load("摆放材质.glb", &input.to_vec().unwrap());
        // 这些条目不是本模型的可编辑通道。不能把读到的其余旋转曲线当作完整片段。
        source.check_complete_channels(&source.clips[1]).unwrap();
        assert!(import(&target, &source, &rows(0), false).is_ok());
        let error = import(&target, &source, &rows(1), false).err().unwrap();
        assert!(error.contains("材质"), "{error}");
        let selected = source.resolve_content(&rows(1)).unwrap();
        assert!(source.encode_selection(&selected).unwrap_err().contains("材质"));
        assert!(target.clips.is_empty());
    }
}

#[test]
fn direct_clip_copy_checks_cancellation_between_channels_without_writing_either_file() {
    let target = two_rigs();
    let source = branch_source();
    let checks = std::cell::Cell::new(0);
    let mut mapping = target.direct_clip_mapping(&source, Some(1), &AtomicBool::new(false)).unwrap();
    let result = mapping.copy(&source.clips[0], || {
        checks.set(checks.get() + 1);
        if checks.get() == 2 { Err("已取消".into()) } else { Ok(()) }
    });
    assert_eq!(result.unwrap_err(), "已取消");
    assert_eq!(checks.get(), 2);
    assert!(target.clips.is_empty());
    assert_eq!(source.clips[0].channels.len(), 3);
}

#[test]
fn cancelled_or_reassigned_preview_cannot_commit_and_the_exact_trial_can_be_used_on_an_empty_target() {
    let source = Arc::new(branch_source());
    let path = Path::new("assets/角色.glb");
    let mut editor = AnimationEditorState::default();
    editor.active = Some(path.to_owned());
    editor.sessions.insert(path.to_owned(), Session::new(two_rigs()));
    let target = editor.document_snapshot().unwrap();
    let transfer = Arc::new(TransferWork {
        project: AnimationProjectIdentity { asset_root: "assets".into(), context: Some(7) },
        target: TransferFile::capture(2, path, editor.current().unwrap()), live_source: None,
        model: (None,None), cancel: Arc::new(AtomicBool::new(false)),
    });
    let owner = Arc::new(());
    let ticket = Arc::downgrade(&owner);
    let mut plan = clip_import_plan(&target, &source, &rows(0), false, &ticket, transfer.cancel.clone()).unwrap();
    plan.skin = Some(1);
    let preview = prepare_clip_preview(&target, &source, &rows(0), &plan, 0, &ticket).unwrap();
    let expected = preview.snapshot.clip.clone();
    mix::publish_clip_preview(&mut editor, preview, transfer.clone());
    assert!(Arc::ptr_eq(&editor.mix_preview().unwrap().clip, &expected));
    assert!(editor.current().unwrap().timeline_open && editor.current().unwrap().history.is_empty());
    assert!(editor.mix_draft().is_none());
    let mut retire = AuthoringRetirement::default();
    let (_, prepared) = mix::take_clip_preview(&mut editor, &mut retire).unwrap();
    assert!(!editor.current().unwrap().timeline_open);
    plan.skin = Some(0);
    assert!(command(&target, &source, &plan, &ticket, Some(prepared.clone())).is_err());
    plan.skin = Some(1);
    let edit = command(&target, &source, &plan, &ticket, Some(prepared.clone())).unwrap();
    let mut candidate = (*target).clone();
    edit.apply(&mut candidate, true).unwrap();
    assert_eq!(candidate.clips[0], *expected);
    let late = prepare_clip_preview(&target, &source, &rows(0), &plan, 0, &ticket).unwrap();
    assert!(command(&target, &source, &plan, &Weak::new(), Some(prepared.clone())).is_err());
    let other = ClipImportPlan { cancel: Arc::default(), ..plan.clone() };
    assert!(command(&target, &source, &other, &ticket, Some(prepared.clone())).is_err());
    // 票据尚有效时也可能收到跨标签任务的取消信号，预检、映射和已试播的结果都必须失效。
    transfer.cancel.store(true, Ordering::Release);
    assert!(ticket.upgrade().is_some());
    assert!(clip_import_plan(&target, &source, &rows(0), false, &ticket, transfer.cancel.clone()).is_err());
    assert!(target.clip_import_skins(false, &plan.cancel).is_err());
    assert!(target.direct_clip_mapping(&source, plan.skin, &plan.cancel).is_err());
    assert!(target.direct_clip_mapping(&source, None, &plan.cancel).is_err());
    assert!(prepare_clip_preview(&target, &source, &rows(0), &plan, 0, &ticket).is_err());
    assert!(command(&target, &source, &plan, &ticket, Some(prepared)).is_err());
    mix::publish_clip_preview(&mut editor, late, transfer);
    assert!(editor.mix.is_none());
    assert!(target.clips.is_empty());
}

#[test]
fn conflicting_or_locked_target_rejects_the_entire_batch() {
    let mut source = branch_source();
    let mut second = source.clips[0].clone();
    second.source_index = 1;
    source.clips.push(second);
    let source = Arc::new(source);
    let mut target = with_bone_group(&two_rigs(), &[1], BoneCollectionEdit::SetLocked { index: 0, locked: true });
    let owner = Arc::new(());
    let ticket = Arc::downgrade(&owner);
    let mut plan = clip_import_plan(&target, &source, &rows(0), false, &ticket, Arc::default()).unwrap();
    plan.skin = Some(0);
    command(&target, &source, &plan, &ticket, None).unwrap().apply(&mut target, true).unwrap();
    let old = target.clips.clone();
    let mut plan = clip_import_plan(&target, &source, &rows(1), false, &ticket, Arc::default()).unwrap();
    plan.skin = Some(1);
    assert_eq!(plan.rows[1].action, ClipImportAction::Append("行走_3".into()));
    plan.rows[1].action = ClipImportAction::Append("行走".into());
    assert!(command(&target, &source, &plan, &ticket, None).is_err());
    plan.rows[1].action = ClipImportAction::Replace(0);
    let edit = command(&target, &source, &plan, &ticket, None).unwrap();
    assert!(edit.apply(&mut target, true).is_err());
    plan.rows[0].action = ClipImportAction::Replace(0);
    assert!(command(&target, &source, &plan, &ticket, None).is_err());
    for row in &mut plan.rows { row.action = ClipImportAction::Skip; }
    assert!(command(&target, &source, &plan, &ticket, None).is_err());
    assert_eq!(target.clips, old);
}
