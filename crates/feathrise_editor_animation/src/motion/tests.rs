//! 使用和重定向相同的带蒙皮骨架，按时间轴实际播放时的世界矩阵核对动作。
use super::*;
use crate::{
    preview::{sampled_local, world_matrices},
    retarget::tests::test_rig,
};
use std::sync::Arc;

fn sample(doc: &AnimationDocument, index: usize, phase: f32) -> Vec<Vec3> {
    let clip = &doc.clips[index];
    let local = sampled_local(&doc.nodes, &clip.channels, clip.duration() * phase);
    world_matrices(&doc.nodes, &local)
        .iter()
        .map(|world| world.transform_point3(Vec3::ZERO))
        .collect()
}

#[test]
fn walk_contacts_counter_swing_and_run_flight_follow_model_axes_and_step_times() {
    for (scale, yaw, arm) in [(1., 0., 0.), (0.01, 1.4, -0.65)] {
        let mut doc = test_rig(scale, yaw, arm);
        let mut settings = MotionSettings::default();
        settings.walk.step = 0.5;
        settings.walk.lift = 0.13;
        settings.walk.cadence = 98.;
        settings.flight = 0.09;
        settings.period = 3.2;
        let edit = generate(
            &doc,
            MotionRequest {
                settings,
                only: None,
            },
        )
        .unwrap();
        edit.apply(&mut doc, true).unwrap();
        for (i, kind) in MotionKind::ALL.into_iter().enumerate() {
            let clip = &doc.clips[i];
            assert_eq!(clip.name, kind.name());
            assert_eq!(clip.duration(), settings.duration(kind));
            assert!(
                clip.channels
                    .iter()
                    .any(|c| c.sample(0.) != c.sample(clip.duration() / 4.))
            );
            for c in &clip.channels {
                c.validate().unwrap();
                assert!(c.path == "rotation" || (c.path == "translation" && c.node == 1));
                assert_eq!(c.keys.first().unwrap().value, c.keys.last().unwrap().value);
            }
        }
        let front = Quat::from_rotation_y(yaw) * Vec3::Z;
        let a = sample(&doc, 1, 0.);
        let mid = sample(&doc, 1, 0.25);
        let b = sample(&doc, 1, 0.5);
        // 夹具左右腕为 6/9，左右踝为 12/15，静置踝高为 1 - 2 × 0.42。
        assert!((a[12] - b[12]).abs_diff_eq(front * settings.walk.step, 1e-4));
        assert!((a[12] - a[15]).dot(front) > 0. && (a[6] - a[9]).dot(front) < 0.);
        assert!((b[12] - b[15]).dot(front) < 0. && (b[6] - b[9]).dot(front) > 0.);
        assert!((mid[12].y - 0.16).abs() < 1e-4);
        assert!((mid[15].y - mid[12].y - settings.walk.lift).abs() < 1e-4);
        assert!((mid[1] - a[1]).dot(front).abs() < 1e-4);
        let air = settings.flight / settings.duration(MotionKind::Run);
        let takeoff = sample(&doc, 2, 0.5 - air);
        let flight = sample(&doc, 2, 0.5 - air / 2.);
        assert!((takeoff[12].y - 0.16).abs() < 1e-4);
        assert!(flight[12].y > 0.161 && flight[15].y > 0.161);
        assert!(flight[1].y > takeoff[1].y);
    }
}

#[test]
fn generated_walk_accepts_a_manual_key_and_undo_keeps_the_other_poses() {
    use crate::{
        components::AnimationAction,
        control, drive,
        editor_tests::{app_context, run_until_idle},
        resources::{AnimationEditorState, PendingAction, Session},
    };
    use feathrise_editor_animation_model::{
        host::AnimationHost,
        media::{AssetPreviewWorkspace, ExpandedAssetPreview},
    };
    use feathrise_editor_core::PresetWorkspaceTab;
    let (mut app, path, _) = app_context();
    app.world_mut().resource_mut::<AnimationHost>().tab = PresetWorkspaceTab::AssetPreview;
    app.world_mut()
        .resource_mut::<AssetPreviewWorkspace>()
        .expanded = Some(ExpandedAssetPreview {
        id: 1,
        path: "animation-regression-alpha.glb".into(),
        return_tab: PresetWorkspaceTab::Scene,
        view: default(),
        image: default(),
        framed: false,
        target: default(),
        audio_position: 0.0,
    });
    app.world_mut()
        .resource_mut::<AssetPreviewWorkspace>()
        .central_active = true;
    app.add_systems(Update, drive::drive);
    {
        let mut state = app.world_mut().resource_mut::<AnimationEditorState>();
        state
            .sessions
            .insert(path, Session::new(test_rig(1., 0., 0.)));
        state
            .queue_new_clip(Some(MotionRequest {
                only: Some(MotionKind::Walk),
                ..default()
            }))
            .unwrap();
    }
    run_until_idle(&mut app);
    let original = {
        let mut state = app.world_mut().resource_mut::<AnimationEditorState>();
        assert!(
            state.can_edit_selected() && state.timeline_shown() && !state.editable(),
            "{}",
            state.status
        );
        control::action(&mut state, AnimationAction::ToggleEditing);
        let mut draft = PoseDraft::default();
        draft.set(
            2,
            Transform::from_rotation(Quat::from_rotation_x(0.27)),
            PoseProperty::Rotation,
        );
        state.pending = Some(PendingAction::Command(editing::Command::Pose {
            clip: 0,
            time: 0.25,
            draft,
        }));
        state.current().unwrap().document.clips[0].channels.clone()
    };
    run_until_idle(&mut app);
    {
        let mut state = app.world_mut().resource_mut::<AnimationEditorState>();
        let session = state.current().unwrap();
        assert_eq!(session.cursor, 2);
        let now = &session.document.clips[0].channels;
        let edited = now
            .iter()
            .zip(&original)
            .filter(|(a, b)| a != b)
            .collect::<Vec<_>>();
        assert_eq!(edited.len(), 1);
        let (after, before) = edited[0];
        assert_eq!(after.node, 2);
        assert_eq!(after.keys.len(), before.keys.len());
        assert_ne!(after.sample(0.25), before.sample(0.25));
        control::action(&mut state, AnimationAction::Undo);
    }
    run_until_idle(&mut app);
    let state = app.world().resource::<AnimationEditorState>();
    assert_eq!(
        state.current().unwrap().document.clips[0].channels,
        original
    );
}

#[test]
fn single_then_batch_preserves_original_and_is_one_reversible_edit() {
    let mut doc = test_rig(1., 0., -0.5);
    let mut request = MotionRequest {
        only: Some(MotionKind::Walk),
        ..default()
    };
    request.settings.period = 0.;
    generate(&doc, request)
        .unwrap()
        .apply(&mut doc, true)
        .unwrap();
    let id = doc.clips[0].source_index;
    let batch = generate(&doc, default()).unwrap();
    for forward in [true, false, true] {
        batch.apply(&mut doc, forward).unwrap();
        assert_eq!(doc.clips.len(), if forward { 4 } else { 1 });
        assert_eq!(doc.clips[0].source_index, id);
        assert_eq!(doc.clips[0].name, "Walk");
    }
    assert_eq!(doc.clips[2].name, "Walk_2");
    assert!(
        doc.clips
            .windows(2)
            .all(|clips| clips[0].source_index < clips[1].source_index)
    );
}

#[test]
fn invalid_parameters_stale_document_and_incomplete_skeleton_reject_the_entire_batch() {
    let mut doc = test_rig(1., 0., 0.);
    let expected = Arc::new(doc.clone());
    assert!(
        editing::build(
            &doc,
            editing::Command::GenerateMotions {
                expected,
                request: default()
            }
        )
        .is_err()
    );
    let mut request = MotionRequest::default();
    request.settings.flight = 60. / request.settings.run.cadence;
    assert!(generate(&doc, request).is_err());
    request.settings.flight = 0.05;
    request.settings.walk.step = 10.;
    assert!(generate(&doc, request).is_err());
    request.settings.walk.step = 0.5;
    request.settings.period = f32::NAN;
    assert!(generate(&doc, request).is_err());
    doc.nodes[6].name = doc.nodes[9].name.clone();
    assert!(generate(&doc, default()).is_err());
    assert!(doc.clips.is_empty());
}
