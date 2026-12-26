//! 以正式动作生成器生成原地循环，检查补偿后的地面位置、片段隔离、撤销及拒绝路径。
use super::*;
use crate::{
    editing, motion,
    resources::Edit,
    retarget::tests::test_rig,
    types::{BakeTarget, Command, KeySelection},
};
use feathrise_editor_animation_model::motion::MotionRequest;
use std::sync::Arc;

fn walk() -> AnimationDocument {
    let mut doc = test_rig(1., 1.4, 0.);
    let mut request = MotionRequest::default();
    request.settings.walk.step = 0.50;
    motion::generate(&doc, request)
        .unwrap()
        .apply(&mut doc, true)
        .unwrap();
    let hips = doc.clips[1]
        .channels
        .iter_mut()
        .find(|c| c.node == 1 && c.path == "translation")
        .unwrap();
    for time in [0.25, 0.75] {
        let mut translation = hips.sample(time);
        translation[0] += 0.008;
        hips.insert_key(time, translation).unwrap();
    }
    doc
}

fn bake(doc: &Arc<AnimationDocument>, clip: usize, stride: Option<f32>) -> (Edit, String) {
    let mut feedback = None;
    let edit = editing::build_with_selection(
        doc,
        Command::Bake {
            expected: doc.clone(),
            clip,
            fps: 30,
            cancel: Arc::new(AtomicBool::new(false)),
            target: BakeTarget::AutoFootLock { stride },
        },
        &mut KeySelection::default(),
        &mut feedback,
    )
    .unwrap();
    (edit, feedback.unwrap())
}

#[test]
fn both_feet_hold_ground_with_forward_travel_and_undo_restores_the_source() {
    let doc = Arc::new(walk());
    let front = Quat::from_rotation_y(1.4) * Vec3::Z;
    let ankle =
        |doc: &AnimationDocument, side, time| frame(doc, &doc.clips[1], time).position(side);
    let original = doc.clips[1].channels.clone();
    for stride in [None, Some(0.42)] {
        let (edit, feedback) = bake(&doc, 1, stride);
        assert!(feedback.contains("接地 2 段（L0–0.5s / R0.5–1s）"), "{feedback}");
        let mut baked = (*doc).clone();
        edit.apply(&mut baked, true).unwrap();
        assert_eq!(baked.clips.len(), 3);
        assert_eq!(baked.clips[0].channels, doc.clips[0].channels);
        assert_eq!(baked.clips[2].channels, doc.clips[2].channels);
        for (changed, old) in baked.clips[1].channels.iter().zip(&original) {
            if changed != old {
                assert!(matches!(changed.node, 10..=15) && changed.path == "rotation");
            }
        }
        let travel = stride.unwrap_or(0.50) * 2.;
        for (side, start) in [(12, 0.), (15, 0.5)] {
            let center = start + 0.25;
            let planted = ankle(&baked, side, center);
            for t in [0.1, 0.2, 0.3, 0.4] {
                let ground = ankle(&baked, side, start + t) + front * ((t - 0.25) * travel);
                assert!(
                    ground.distance(planted) < 0.002,
                    "{side}: {ground:?} / {planted:?}"
                );
            }
            assert!(ankle(&baked, side, 0.).abs_diff_eq(ankle(&baked, side, 1.), 1e-5));
        }
        edit.apply(&mut baked, false).unwrap();
        assert_eq!(baked.clips[1].channels, original);
    }
}

#[test]
fn four_steps_in_one_clip_keep_the_requested_distance_per_step() {
    let mut doc = walk();
    for channel in &mut doc.clips[1].channels {
        let mut second = channel.keys[1..].to_vec();
        for key in &mut second {
            key.time += 1.;
        }
        channel.keys.extend(second);
    }
    let (edit, feedback) = bake(&Arc::new(doc.clone()), 1, Some(0.42));
    assert!(feedback.contains("接地 4 段"), "{feedback}");
    edit.apply(&mut doc, true).unwrap();
    let front = Quat::from_rotation_y(1.4) * Vec3::Z;
    let ankle = |t| frame(&doc, &doc.clips[1], t).position(12);
    for start in [0., 1.] {
        // 0.5 秒/步，0.3 秒的支撑期应后移 0.252 米。
        let delta = ankle(start + 0.1) - ankle(start + 0.4);
        assert!(delta.abs_diff_eq(front * 0.252, 0.002), "{delta:?}");
    }
}

#[test]
fn generated_run_preserves_foot_lift_and_holds_both_stances() {
    let mut doc = walk();
    let (edit, feedback) = bake(&Arc::new(doc.clone()), 2, None);
    assert!(feedback.contains("接地 2 段"), "{feedback}");
    edit.apply(&mut doc, true).unwrap();
    let run = &doc.clips[2];
    let front = Quat::from_rotation_y(1.4) * Vec3::Z;
    for (foot, offset) in [(12, 0.), (15, 0.5)] {
        let ankle = |t: f32| frame(&doc, run, run.duration() * (t + offset).fract()).position(foot);
        let delta = ankle(0.05) - ankle(0.30);
        assert!(delta.abs_diff_eq(front * 0.475, 0.01), "{delta:?}");
        assert!(ankle(0.70).y > ankle(0.05).y + 0.1);
    }
}

#[test]
fn auto_lock_declines_idle_cancelled_and_unreachable_without_touching_keys() {
    let doc = walk();
    let source = doc.clips[1].channels.clone();
    let cancel = AtomicBool::new(false);
    assert!(auto_lock(&doc, 0, 30, None, &cancel).is_err());
    assert!(auto_lock(&doc, 1, 30, Some(f32::NAN), &cancel).is_err());
    assert!(auto_lock(&doc, 1, 30, Some(f32::MAX), &cancel).is_err());
    assert!(auto_lock(&doc, 1, 0, None, &cancel).is_err());
    assert!(auto_lock(&doc, 1, 30, Some(10.), &cancel).is_err());
    assert!(
        auto_lock(&doc, 1, 30, None, &AtomicBool::new(true))
            .unwrap_err()
            .contains("取消")
    );
    assert_eq!(doc.clips[1].channels, source);
}

#[test]
fn wrapped_support_uses_one_target_on_both_sides_of_the_cycle() {
    let plant = Plant::new(
        Contact {
            start: 0.75,
            end: 1.25,
        },
        Vec3::Z,
        |_| Transform::IDENTITY,
    );
    let plants = [plant];
    for phase in [0., 0.2, 0.8, 1.] {
        let FootGoal::Contact(target) = foot_target(&plants, phase, Vec3::Z, Transform::IDENTITY) else {
            panic!("跨接缝的接地目标不能退化为摆动");
        };
        let pos = target.translation;
        let unwrapped = if phase < 0.75 { phase + 1. } else { phase };
        assert!((pos + Vec3::Z * unwrapped).abs_diff_eq(Vec3::Z, 1e-6));
    }
}
