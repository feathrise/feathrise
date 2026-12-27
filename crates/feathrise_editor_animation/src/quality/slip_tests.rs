//! 用正式人形动作生成器构造正常对照，并只改祖先位移来制造已知的支撑脚横滑。
use super::*;
use crate::{motion, retarget::tests::test_rig};
use feathrise_editor_animation_model::motion::MotionRequest;

fn motions() -> AnimationDocument {
    // 根节点有旋转且以厘米建模。脚踝的世界位置仍按模型原尺寸的米数报告。
    let mut doc = test_rig(0.01, 1.4, 0.);
    let mut request = MotionRequest::default();
    request.settings.walk.step = 0.50;
    motion::generate(&doc, request)
        .unwrap()
        .apply(&mut doc, true)
        .unwrap();
    doc
}

fn shift_hips(doc: &mut AnimationDocument, time: f32, axis: usize, meters: f32) {
    let hips = doc.clips[1]
        .channels
        .iter_mut()
        .find(|c| c.node == 1 && c.path == "translation")
        .unwrap();
    let mut position = hips.sample(time);
    position[axis] += meters / doc.nodes[0].scale[axis];
    hips.insert_key(time, position).unwrap();
}

#[test]
fn natural_foot_travel_and_small_residuals_are_not_slips() {
    let mut doc = motions();
    let cancel = AtomicBool::new(false);
    assert!(inspect(&doc, 1, 30, &cancel).unwrap().is_empty());
    assert!(inspect(&doc, 2, 30, &cancel).unwrap().is_empty());
    shift_hips(&mut doc, 0.25, 0, 0.025);
    assert!(inspect(&doc, 1, 30, &cancel).unwrap().is_empty());
    assert!(inspect(&doc, 0, 30, &cancel).is_err());
    assert!(
        inspect(&doc, 1, 30, &AtomicBool::new(true))
            .unwrap_err()
            .contains("取消")
    );
}

#[test]
fn only_the_supporting_ankle_is_reported_at_the_actual_subframe_peak() {
    let mut doc = motions();
    // 0.25 秒在 30 FPS 下是 7.5 帧。两只脚都随髋平移，只有左脚处于支撑期。
    shift_hips(&mut doc, 0.25, 0, 0.08);
    let source = doc.clips[1].channels.clone();
    let issues = inspect(&doc, 1, 30, &AtomicBool::new(false)).unwrap();
    assert_eq!(issues.len(), 1, "{issues:?}");
    let issue = &issues[0];
    assert_eq!((issue.node, issue.time), (12, 0.25));
    assert!((issue.meters - 0.08).abs() < 0.002, "{issue:?}");
    assert_eq!(doc.clips[1].channels, source);
}

#[test]
fn one_wrapped_contact_keeps_its_anchor_and_reports_the_correct_lap() {
    let mut doc = motions();
    // 将整套一秒行走循环前移四分之一周期，左脚的支撑区间变为 [0.75, 1.25]。
    for channel in &mut doc.clips[1].channels {
        channel.keys.pop();
        for key in &mut channel.keys {
            key.time = (key.time + 0.75).fract();
        }
        channel.keys.sort_by(|a, b| a.time.total_cmp(&b.time));
        let mut end = channel.keys[0].clone();
        end.time = 1.;
        channel.keys.push(end);
    }
    let cancel = AtomicBool::new(false);
    assert!(inspect(&doc, 1, 30, &cancel).unwrap().is_empty());
    shift_hips(&mut doc, 0.875, 0, 0.06);
    shift_hips(&mut doc, 0.125, 0, 0.09);
    let issues = inspect(&doc, 1, 30, &cancel).unwrap();
    assert_eq!(issues.len(), 1, "{issues:?}");
    let issue = &issues[0];
    assert_eq!((issue.node, issue.time), (12, 0.125));
    assert!((issue.meters - 0.09).abs() < 0.002, "{issue:?}");
}

#[test]
fn four_steps_keep_full_clip_travel_and_localize_forward_slip_on_the_right() {
    let mut doc = motions();
    for channel in &mut doc.clips[1].channels {
        let mut second = channel.keys[1..].to_vec();
        for key in &mut second {
            key.time += 1.;
        }
        channel.keys.extend(second);
    }
    let cancel = AtomicBool::new(false);
    assert!(inspect(&doc, 1, 30, &cancel).unwrap().is_empty());
    shift_hips(&mut doc, 1.75, 2, 0.10);
    let issues = inspect(&doc, 1, 30, &cancel).unwrap();
    assert_eq!(issues.len(), 1, "{issues:?}");
    let issue = &issues[0];
    assert_eq!((issue.node, issue.time), (15, 1.75));
    assert!((issue.meters - 0.10).abs() < 0.002, "{issue:?}");
}
