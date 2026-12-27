//! 根运动烘焙沿用动作追加历史和 GLB 保存事务，重开后按模型空间复核结果。

use super::{append, prepare};
use crate::{
    data::{
        AnimationDocument, AnimationEventMarker, BONE_LOCKED,
        BoneCollectionEdit::SetLocked,
        Keyframe, RigConstraint, RigEdit, RigKind,
        tests::{TemporaryDirectory, test_scene, with_bone_group},
    },
    preview::for_input_tests_at,
    resources::Edit,
    retarget::tests::test_rig,
};
use bevy::prelude::{Quat, Vec3};
use serde_json::json;
use std::{
    f32::consts::FRAC_PI_2,
    fs,
    sync::{Arc, atomic::AtomicBool},
};

fn dash() -> AnimationDocument {
    // 厘米制骨架的外层静置朝向比目标多 90°。髋部前进 300 个局部单位并转身。
    let mut source = test_rig(0.01, FRAC_PI_2, 0.);
    let mut clip = source.new_imported_clip("冲刺转身");
    for path in ["translation", "rotation"] {
        let keys = [0., 1.].map(|time| Keyframe {
            time,
            value: if path == "translation" {
                vec![0., 100., -300. * time]
            } else {
                Quat::from_rotation_y(time * FRAC_PI_2).to_array().into()
            },
            in_tangent: vec![],
            out_tangent: vec![],
        });
        clip.push_transform_channel(1, &source.nodes[1].name, path, keys.into())
            .unwrap();
    }
    clip.events = [AnimationEventMarker {
        name: "出剑".into(),
        start: 0.375,
        end: Some(0.75),
        params: json!({"hand": "right"}),
    }]
    .into();
    source.clips.push(clip);
    source
}

#[test]
fn root_motion_append_undo_redo_and_reopen_preserve_both_originals() {
    round_trip(false, false);
    round_trip(true, false);
}

#[test]
fn root_motion_reopen_skips_target_constraints_only_for_the_baked_clip() {
    round_trip(true, true);
}

#[test]
fn locked_hips_allow_a_new_in_place_clip_but_keep_both_tracks_protected() {
    let dir = TemporaryDirectory::new();
    let path = dir.0.join("锁定髋部.glb");
    let locked = with_bone_group(
        &dash(),
        &[1],
        SetLocked {
            index: 0,
            locked: true,
        },
    );
    let before = locked.encode().unwrap();
    fs::write(&path, &before).unwrap();
    let mut doc = AnimationDocument::load(&path).unwrap();
    let original = doc.clips[0].clone();
    let motion = prepare(&doc, &doc, 0, 24., &AtomicBool::new(false)).unwrap();
    let edit = append(&motion, &doc, false).unwrap();
    edit.apply(&mut doc, true).unwrap();
    let expected = doc.clips.clone();
    assert_eq!(expected.len(), 2);
    assert_eq!(expected[0], original);
    assert_eq!(expected[1], *motion.in_place);
    assert_eq!(expected[1].events, original.events);
    // 同一次追加可以撤销。用户另发的整段删除仍受集合锁约束，包括刚烘焙出的新片段。
    edit.replay(&mut doc, false).unwrap();
    assert_eq!(doc.encode().unwrap(), before);
    edit.replay(&mut doc, true).unwrap();
    doc.save(&path).unwrap();
    let mut loaded = AnimationDocument::load(&path).unwrap();
    assert_eq!(loaded.bone_collections(), locked.bone_collections());
    assert!(loaded.bone_locked(1));
    for position in [0, 1] {
        let delete = Edit::ClipSlot {
            position,
            snapshot: loaded.snapshot_clip(position).unwrap(),
            insert_forward: false,
        };
        assert_eq!(delete.apply(&mut loaded, true), Err(BONE_LOCKED.into()));
        assert_eq!(loaded.clips, expected);
    }
}

fn round_trip(moving: bool, constrained: bool) {
    let dir = TemporaryDirectory::new();
    let source_path = dir.0.join("来源.glb");
    let source_bytes = dash().encode().unwrap();
    fs::write(&source_path, &source_bytes).unwrap();
    let source = AnimationDocument::load(&source_path).unwrap();
    assert_eq!(source.clips[0].events.len(), 1);
    let mut model = test_rig(1., 0., -0.45).source_structure().json().clone();
    model["nodes"][0]["scale"] = json!([1.25, 1.25, 1.25]);

    let suffix = if moving { "根运动" } else { "原地" };
    let path = dir.0.join(format!("{suffix}.glb"));
    let mut target = test_scene(&model);
    if constrained {
        // 复制父节点位置会把髋固定到原点。若重开再次解算，新动作会失去整条冲刺轨迹。
        let anchor = RigConstraint {
            node: 1,
            target: 0,
            weight: 1.,
            enabled: true,
            kind: RigKind::Copy {
                translation: true,
                rotation: false,
                scale: false,
            },
        };
        target = target
            .edit_structure(|draft| draft.edit_rig(RigEdit::Add(anchor)).map(drop))
            .unwrap();
    }
    let mut original = target.create_clip().unwrap();
    original.name = format!("冲刺转身-{suffix}");
    target.clips.push(original);
    let baseline = target.encode().unwrap();
    fs::write(&path, &baseline).unwrap();
    let mut target = AnimationDocument::load(&path).unwrap();
    let original = target.clips[0].clone();
    let original_json = target.source_structure().json()["animations"][0].clone();

    let prepared = prepare(&source, &target, 0, 24., &AtomicBool::new(false)).unwrap();
    let shown = if moving {
        &prepared.moving
    } else {
        &prepared.in_place
    };
    let edit = append(&prepared, &target, moving).unwrap();
    if constrained {
        assert!(matches!(
            &edit,
            Edit::ClipSlot {
                position: 1,
                insert_forward: true,
                ..
            }
        ));
    } else {
        assert!(matches!(&edit, Edit::AppendClips { position: 1, clips, .. } if clips.len() == 1));
    }
    edit.apply(&mut target, true).unwrap();
    assert_eq!(target.clips[1].name, format!("{}_2", original.name));
    assert_eq!(target.clips[1].channels, shown.channels);
    assert_eq!(target.clips[1].events, source.clips[0].events);
    edit.replay(&mut target, false).unwrap();
    assert_eq!(target.clips.as_slice(), std::slice::from_ref(&original));
    assert_eq!(target.encode().unwrap(), baseline);
    edit.replay(&mut target, true).unwrap();
    assert_eq!(fs::read(&path).unwrap(), baseline);

    let (saved, published) = target.save_rebased_with_publication(&path);
    let mut saved = saved.unwrap();
    assert!(published);
    let reopened = Arc::new(AnimationDocument::load(&path).unwrap());
    assert!(!reopened.rig_is_baked(0));
    assert_eq!(reopened.rig_is_baked(1), constrained);
    let hips_at = |clip, time| {
        let pose = for_input_tests_at(reopened.clone(), clip, time, None)
            .published_pose
            .unwrap();
        assert!(pose.rig.error.is_none(), "{:?}", pose.rig.error);
        pose.world[1]
    };
    if constrained {
        assert!(
            hips_at(0, 1.)
                .transform_point3(Vec3::ZERO)
                .abs_diff_eq(Vec3::ZERO, 1e-5)
        );
    }
    assert_eq!(reopened.clips.len(), 2);
    assert_eq!(reopened.clips[0], original);
    assert_eq!(
        reopened.source_structure().json()["animations"][0],
        original_json
    );
    let baked = &reopened.clips[1];
    assert_eq!(baked.name, target.clips[1].name);
    assert_eq!(baked.events, source.clips[0].events);
    assert_eq!(reopened.clip_duration(baked), 1.);
    for time in [0., 0.375, 1.] {
        let hips = hips_at(1, time);
        let progress = if moving { time } else { 0. };
        // 世界位移只乘一次实际身材比。比较单位方向，避免把包装层缩放当作旋转误差。
        let position = Vec3::new(0., 1.25, -3.75 * progress);
        let forward = Quat::from_rotation_y(FRAC_PI_2 * progress) * Vec3::NEG_Z;
        assert!(
            hips.transform_point3(Vec3::ZERO)
                .abs_diff_eq(position, 1e-4)
        );
        assert!(
            hips.transform_vector3(Vec3::NEG_Z)
                .normalize()
                .abs_diff_eq(forward, 1e-4)
        );
    }

    // 保存换代后仍由同一笔历史移除或恢复追加片段，覆盖原片段和新片段的稳定索引。
    edit.replay(&mut saved, false).unwrap();
    let mut undone = saved.save_rebased(&path).unwrap();
    assert_eq!(AnimationDocument::load(&path).unwrap().clips, [original]);
    edit.replay(&mut undone, true).unwrap();
    undone.save(&path).unwrap();
    let redone = AnimationDocument::load(&path).unwrap();
    assert_eq!(redone.clips, reopened.clips);
    assert_eq!(redone.rig_is_baked(1), constrained);
    assert_eq!(fs::read(&source_path).unwrap(), source_bytes);
}
