//! 用真实动画文档和作者单槽验证异常定位、正常对照、取消与迟到结果，不启动第二套分析器。
use super::*;
use crate::{
    data::{Channel, Clip, Keyframe, tests::test_scene},
    drive,
    editor_tests::{app_context, run_until_idle},
    resources::{QualityKind, Session},
};
use bevy::{math::Quat, prelude::{ButtonInput, KeyCode, Update}};
use feathrise_editor_core::animation_timeline::PlaybackMode;
use serde_json::json;
use std::sync::{Arc, atomic::AtomicBool};

fn key(time: f32, value: Vec<f32>) -> Keyframe {
    Keyframe { time, value, in_tangent: Vec::new(), out_tangent: Vec::new() }
}

fn track(path: &str, keys: Vec<Keyframe>) -> Channel {
    let mut track = Channel::transform(path, keys);
    track.node = 1;
    track.node_name = "手腕".into();
    track
}

fn yaw(keys: &[(f32, f32)]) -> Channel {
    track("rotation", keys.iter().map(|&(t, degrees)| {
        key(t, Quat::from_rotation_y(degrees.to_radians()).to_array().to_vec())
    }).collect())
}

fn scale(xs: &[f32]) -> Channel {
    track("scale", xs.iter().enumerate()
        .map(|(i, &x)| key(i as f32 * 0.5, vec![x, 1., 1.])).collect())
}

fn run(clips: Vec<Vec<Channel>>, loops: bool) -> QualityReport {
    run_with_rest_x(clips, loops, 1.)
}

fn run_with_rest_x(clips: Vec<Vec<Channel>>, loops: bool, rest: f32) -> QualityReport {
    let mut document = test_scene(&json!({
        "asset": {"version":"2.0"}, "nodes":[{"name":"父骨","children":[1]}, {"name":"手腕","scale":[rest, 1., 1.]}],
        "scenes":[{"nodes":[0]}]
    }));
    for (index, tracks) in clips.into_iter().enumerate() {
        // 同名片段和非连续的来源索引防止按名字或磁盘编号误定位。
        let mut clip = Clip {
            name: "动作".into(), channels: vec![], events: Default::default(), source_index: index * 2,
        };
        for channel in tracks { clip.push_existing_channel(channel).unwrap(); }
        document.clips.push(clip);
    }
    let mut state = AnimationEditorState::default();
    let path = document.source_path().to_owned();
    state.active = Some(path.clone());
    state.playback = if loops { PlaybackMode::Loop } else { PlaybackMode::Once };
    state.sessions.insert(path, Session::new(document));
    let mut report = QualityReport::new(&state).unwrap();
    scan::inspect(state.active_document().unwrap(), &mut report, &AtomicBool::new(false)).unwrap();
    report
}

#[test]
fn signed_quaternions_crossing_pi_and_real_turns_are_not_reversals() {
    let dt = 1. / 30.;
    let mut opposite = yaw(&[(0., 165.), (dt, 165.), (2. * dt, 165.)]);
    for v in &mut opposite.keys[1].value { *v = -*v; }
    let real_turn = yaw(&[(0., 0.), (dt, 170.), (2. * dt, 340.)]);
    let wrap = yaw(&[(0., 175.), (dt, -179.), (2. * dt, -170.)]);
    let slow = yaw(&[(0., 0.), (0.5, 175.), (1., 0.)]);
    let spike = yaw(&[(0., 0.), (0.019, 170.), (dt, 0.)]);
    let circle = yaw(&[(0., 0.), (dt, 180.), (2. * dt, 360.)]);
    let back = yaw(&[(0., 0.), (dt, 180.), (2. * dt, 0.)]);
    let report = run(vec![
        vec![opposite], vec![real_turn], vec![wrap], vec![slow], vec![spike], vec![circle], vec![back],
    ], false);
    assert_eq!(report.clips, 7);
    assert_eq!(report.gait_skipped.len(), 7, "缺少可靠人形时，其他检查仍须完成");
    let [finding, half] = report.items.as_slice() else { panic!("{:?}", report.items) };
    assert_eq!((finding.clip, finding.node, finding.channel, finding.time), (4, 1, Some(0), 0.019));
    assert!(matches!(finding.kind, QualityKind::Rotation { degrees } if (degrees - 170.).abs() < 0.01));
    assert_eq!(finding.repair_key, None);
    assert_eq!((half.clip, half.time), (6, dt));
}

#[test]
fn step_return_at_frame_32_and_cubic_excursion_between_two_keys_are_detected() {
    let dt = 1. / 30.;
    let mut step = yaw(&[(1., 0.), (31. / 30., 170.), (32. / 30., 0.)]);
    step.interpolation = "STEP".into();
    let mut cubic = yaw(&[(0., 0.), (dt, 0.)]);
    cubic.interpolation = "CUBICSPLINE".into();
    for k in &mut cubic.keys {
        k.in_tangent = vec![0.; 4];
        k.out_tangent = vec![0.; 4];
    }
    cubic.keys[0].out_tangent[1] = 240.;
    cubic.keys[1].in_tangent[1] = -240.;
    let report = run(vec![vec![step], vec![cubic]], false);
    assert_eq!(report.items.len(), 2, "{:?}", report.items);
    assert_eq!(report.items[0].time, 31. / 30.);
    assert_eq!(report.items[1].time, dt * 0.5);
    assert!(matches!(report.items[1].kind, QualityKind::Rotation { degrees } if degrees > 126.));
}

#[test]
fn scale_reports_do_not_imply_a_safe_repair() {
    let mut cubic = scale(&[1., 1.]);
    cubic.interpolation = "CUBICSPLINE".into();
    for k in &mut cubic.keys {
        k.in_tangent = vec![0.; 3];
        k.out_tangent = vec![0.; 3];
    }
    cubic.keys[0].out_tangent[0] = -16.;
    cubic.keys[1].in_tangent[0] = 16.;
    let report = run(vec![
        vec![scale(&[1., 1.2, 1.])], vec![scale(&[1., 0., 1.])],
        vec![scale(&[0.2, 8., 0.21])], vec![cubic], vec![scale(&[1., -1., 1.])],
    ], false);
    let locations: Vec<_> = report.items.iter().map(|i| (i.clip, i.time, i.repair_key)).collect();
    assert_eq!(locations, [(1, 0.5, Some(1)), (2, 0.5, None), (3, 0.25, None), (4, 0.5, Some(1))]);
    assert!(matches!(report.items[2].kind, QualityKind::Scale { axis: 0, value } if value < 0.));
    let inverted = run(vec![vec![scale(&[100., 1., 100.])]], false);
    assert_eq!(inverted.items.iter().map(|i| i.time).collect::<Vec<_>>(), [0., 1.]);
    assert!(inverted.items.iter().all(|i| i.repair_key.is_none()));
}

#[test]
fn mirrored_axis_reports_local_spikes_without_offering_a_repair() {
    let report = run_with_rest_x(vec![
        vec![scale(&[-1., -1., -1.])],
        vec![scale(&[-0.2, -3., -0.2])],
        vec![scale(&[-3., -0.2, -3.])],
        vec![scale(&[-0.2, -1., -3.])],
    ], false, -1.);
    let peaks = report.items.iter().map(|i| (i.clip, i.time, i.kind, i.repair_key)).collect::<Vec<_>>();
    assert_eq!(peaks, [
        (1, 0.5, QualityKind::Scale { axis: 0, value: -3. }, None),
        (2, 0.5, QualityKind::Scale { axis: 0, value: -0.2 }, None),
    ]);
}

#[test]
fn ambiguous_scale_channels_and_partial_axis_fixes_stay_report_only() {
    let mut mixed = scale(&[9., 11., 9.]);
    mixed.keys[1].value[1] = 24.;
    let report = run(vec![
        vec![scale(&[1., 24., 1.]), scale(&[1., 1., 1.])],
        vec![mixed],
    ], false);
    assert_eq!(report.items.len(), 2);
    assert!(report.items.iter().all(|item| item.repair_key.is_none()));
}

#[test]
fn looping_uses_animated_parent_units_clip_end_and_a_single_wrapped_peak() {
    let mut parent = scale(&[2., 2., 2.]);
    parent.node = 0;
    let move_x = track("translation", vec![key(0., vec![0.; 3]), key(0.5, vec![0.006, 0., 0.])]);
    let dt = 1. / 30.;
    let seam_peak = yaw(&[(0., 170.), (dt, 0.), (1. - dt, 0.), (1., 170.)]);
    let tracks = vec![
        vec![parent, move_x], vec![yaw(&[(0., 0.), (1., 20.)])],
        vec![scale(&[1., 1.05])], vec![seam_peak], vec![yaw(&[(0., 0.), (1., 360.)])],
    ];
    assert!(run(tracks.clone(), false).items.is_empty());
    let report = run(tracks, true);
    assert_eq!(report.items.len(), 4, "{:?}", report.items);
    assert_eq!((report.items[0].node, report.items[0].time), (1, 1.));
    assert!(matches!(report.items[0].kind, QualityKind::TranslationSeam { meters } if (meters - 0.012).abs() < 1e-6));
    assert!(matches!(report.items[1].kind, QualityKind::RotationSeam { .. }));
    assert!(matches!(report.items[2].kind, QualityKind::ScaleSeam { .. }));
    assert!(matches!(report.items[3].kind, QualityKind::Rotation { .. }));
    assert_eq!((report.items[3].clip, report.items[3].time), (3, 0.));
}

#[test]
fn sidebar_check_is_read_only_and_survives_blur_but_not_same_path_reopen() {
    let (mut app, path, _) = app_context();
    app.add_systems(Update, drive::drive);
    let original = app.world().resource::<AnimationEditorState>().document_snapshot().unwrap();
    start(&mut app.world_mut().resource_mut::<AnimationEditorState>());
    run_until_idle(&mut app);
    let mut state = app.world_mut().resource_mut::<AnimationEditorState>();
    let report = current(&state).expect("普通侧栏的显式 GLB 编辑也应收到报告");
    assert_eq!(report.clips, original.clips.len());
    assert!(Arc::ptr_eq(&original, &state.document_snapshot().unwrap()));
    assert!(!state.current().unwrap().dirty());
    state.visible = false;
    poll(&mut state, false);
    assert!(state.quality.is_some() && !state.busy());
    state.visible = true;
    state.sessions.insert(path, Session::new((*original).clone()));
    assert!(current(&state).is_none());
    poll(&mut state, false);
    assert!(state.quality.is_none() && state.retired.is_some());
    run_until_idle(&mut app);
}

#[test]
fn cancellation_and_replacement_beat_a_finished_but_unpublished_batch() {
    for escape in [true, false] {
        let (mut app, path, _) = app_context();
        app.add_systems(Update, drive::drive);
        start(&mut app.world_mut().resource_mut::<AnimationEditorState>());
        app.update();
        let mut state = app.world_mut().resource_mut::<AnimationEditorState>();
        assert!(state.rig_bake.is_some() && state.work.is_some());
        assert!(current(&state).is_none(), "任务未完整采用前不得显示部分报告");
        if escape {
            let mut keys = ButtonInput::default();
            keys.press(KeyCode::Escape);
            app.insert_resource(keys);
        } else {
            let previous = state.document_snapshot().unwrap();
            state.sessions.insert(path, Session::new((*previous).clone()));
        }
        run_until_idle(&mut app);
        let state = app.world().resource::<AnimationEditorState>();
        assert!(state.quality.is_none() && state.rig_bake.is_none());
        assert_eq!(state.current().unwrap().cursor, 0);
    }
}
