//! 作者命令及真实系统回归：精确撤销三次切线、保存点、迟到任务与只读输入门。

use feathrise_editor_animation_model::{
    host::{AnimationHost, SceneEditorNumericScrubMouseGuard},
    media::{AssetPreviewContent, AssetPreviewModelSession, AssetPreviewPhase, AssetPreviewState, AssetPreviewWorkspace},
};
use feathrise_editor_core::{EditorTextInput, EditorTextInputGuard};
use super::{
    components::*,
    control,
    data::{AnimationDocument, Keyframe, tests::test_document},
    drive,
    resources::*,
    types::PoseProperty,
};
use bevy::{input::mouse::MouseWheel, prelude::*, tasks::IoTaskPool};
use feathrise_editor_ui::{
    EditorButtonClick, NumericInputCommitOutcome, NumericInputCommitSource, NumericInputCommitted,
    NumericValue,
};
use std::{
    path::PathBuf,
    sync::Arc,
    time::{Duration, Instant},
};

fn changed_key(document: &AnimationDocument, value: f32) -> Edit {
    let before = document.clips[0].channels[0].keys[0].clone();
    let mut after = before.clone();
    after.value[0] = value;
    Edit::Key {
        clip: 0,
        channel: 0,
        before: Some(before),
        after: Some(after),
    }
}

#[test]
fn closing_timeline_preserves_drafts_and_can_be_opened_again() {
    use AnimationAction::*;
    let (mut app, _, _) = app_context();
    let mut state = app.world_mut().resource_mut::<AnimationEditorState>();
    assert!(!Session::new(test_document()).timeline_open);
    assert!(state.close_animation_timeline()); // 共享测试夹具原本已进入动画编辑。
    assert!(state.select_current_clip() && state.enter_animation_edit());
    assert!(state.current().unwrap().timeline_open);

    let edit = changed_key(&state.current().unwrap().document, 3.0);
    let session = state.current_mut().unwrap();
    edit.apply(Arc::make_mut(&mut session.document), true).unwrap();
    session.history.push(edit);
    session.cursor = 1;
    let document = session.document.clone();

    session.set_pose(0, Transform::from_xyz(2.0, 0.0, 0.0), PoseProperty::Translation);
    control::action(&mut state, CloseTimeline);
    assert!(state.current().unwrap().timeline_open && state.editing_animation());
    assert!(state.status.contains("临时姿势"));
    assert!(state.revert_temporary_pose());
    control::action(&mut state, CloseTimeline);
    assert!(!state.current().unwrap().timeline_open && !state.editing_animation());
    assert!(state.current().unwrap().dirty());
    assert!(Arc::ptr_eq(&document, &state.current().unwrap().document));
    assert_eq!(state.current().unwrap().cursor, 1);

    assert!(state.select_current_clip() && state.enter_animation_edit());
    assert!(state.current().unwrap().timeline_open && state.editing_animation());
    assert_eq!(state.current().unwrap().cursor, 1);
}

#[test]
fn timeline_clip_navigation_routes_the_same_buttons_to_the_active_document() {
    use feathrise_editor_animation_model::assembly::{SceneClipCommand, SceneTimelineHost};
    use AnimationAction::{CreateClip, NextClip, PreviousClip};
    let (mut app, _, _) = app_context();
    let scene = SceneTimelineHost {
        open: true, editable: true, editing: true, identity: Some(3), can_create: true,
        view: crate::types::AnimationView { clip_count: 2, ..default() }, ..default()
    };
    let binding = scene.button_binding();
    app.insert_resource(scene).add_systems(Update, control::input);
    let press = |app: &mut App, action| {
        app.world_mut().spawn((AnimationButton { action, binding }, EditorButtonClick::triggered()));
        app.update();
        app.world_mut().resource_mut::<SceneTimelineHost>().command.take()
    };
    assert!(press(&mut app, PreviousClip).is_none());
    assert!(matches!(press(&mut app, NextClip), Some(SceneClipCommand::Select(1))));
    assert!(matches!(press(&mut app, CreateClip), Some(SceneClipCommand::Create)));
    app.world_mut().resource_mut::<SceneTimelineHost>().identity = Some(5);
    assert!(press(&mut app, NextClip).is_none(), "换片段后不能执行旧按钮");
    assert_eq!(app.world().resource::<AnimationEditorState>().active_clip(), 0);
    app.world_mut().resource_mut::<SceneTimelineHost>().open = false;
    let mut state = app.world_mut().resource_mut::<AnimationEditorState>();
    control::action(&mut state, NextClip);
    assert_eq!(state.active_clip(), 1);
    control::action(&mut state, NextClip);
    assert_eq!(state.active_clip(), 1, "末项的后动作按钮不能绕回开头");
    control::action(&mut state, PreviousClip);
    assert_eq!(state.active_clip(), 0);
}

#[test]
fn timeline_close_remains_available_when_geometry_owns_the_canvas() {
    use feathrise_editor_animation_model::media::{AssetPreviewModelTarget, ExpandedAssetPreview};
    use feathrise_editor_core::PresetWorkspaceTab;

    let (mut app, _, _) = app_context();
    {
        let mut host = app.world_mut().resource_mut::<AnimationHost>();
        host.tab = PresetWorkspaceTab::AssetPreview;
        host.geometry_owns_viewport = true;
    }
    app.world_mut().resource_mut::<AssetPreviewWorkspace>().expanded = Some(ExpandedAssetPreview {
        id: 1, path: "animation-regression-alpha.glb".into(), return_tab: PresetWorkspaceTab::Scene,
        view: default(), image: default(), framed: false,
        target: AssetPreviewModelTarget::Scene0, audio_position: 0.0,
    });
    let binding = app.world().resource::<AnimationEditorState>().revision();
    app.world_mut().spawn((AnimationButton { action: AnimationAction::CloseTimeline, binding },
        EditorButtonClick::triggered()));
    app.add_systems(Update, control::input);
    app.update();
    let state = app.world().resource::<AnimationEditorState>();
    assert!(!state.timeline_shown() && !state.editing_animation());
    assert!(state.mouse_owned);
}

fn cubic_document() -> AnimationDocument {
    let mut document = test_document();
    let channel = &mut document.clips[0].channels[0];
    channel
        .set_interpolation("CUBICSPLINE")
        .expect("设置三次插值");
    channel.keys = vec![
        Keyframe {
            time: 0.0,
            value: vec![0.0, 0.0, 0.0],
            in_tangent: vec![9.0, 8.0, 7.0],
            out_tangent: vec![1.0, 2.0, 3.0],
        },
        Keyframe {
            time: 1.0,
            value: vec![2.0, 4.0, 1.0],
            in_tangent: vec![-5.0, 2.0, 1.0],
            out_tangent: vec![4.0, -3.0, 2.0],
        },
        Keyframe {
            time: 2.0,
            value: vec![3.0, 2.0, 4.0],
            in_tangent: vec![1.0, 0.0, 2.0],
            out_tangent: vec![6.0, 5.0, 4.0],
        },
    ];
    document
}

#[test]
fn deleting_and_undoing_a_cubic_key_restores_exact_tangents_and_curve() {
    let mut document = cubic_document();
    let original = document.clips[0].channels[0].clone();
    let edit = Edit::Key {
        clip: 0,
        channel: 0,
        before: Some(original.keys[1].clone()),
        after: None,
    };
    edit.apply(&mut document, true).expect("删除中间三次帧");
    assert_eq!(document.clips[0].channels[0].keys.len(), 2);
    let selected = edit.apply(&mut document, false).expect("撤销删除");
    assert_eq!(selected, Some(1));
    assert_eq!(
        document.clips[0].channels[0], original,
        "恢复关键帧必须采用历史中的原切线"
    );
    for time in [0.25, 0.75, 1.25, 1.75] {
        assert_eq!(
            document.clips[0].channels[0].sample(time),
            original.sample(time)
        );
    }
}

#[test]
fn moving_a_cubic_key_across_neighbors_and_undo_keeps_the_whole_key() {
    let mut document = cubic_document();
    let original = document.clips[0].channels[0].clone();
    let before = original.keys[1].clone();
    let mut after = before.clone();
    after.time = 3.0;
    let edit = Edit::Key {
        clip: 0,
        channel: 0,
        before: Some(before),
        after: Some(after.clone()),
    };
    assert_eq!(edit.apply(&mut document, true).expect("移动"), Some(2));
    assert_eq!(document.clips[0].channels[0].keys[2], after);
    assert_eq!(edit.apply(&mut document, false).expect("撤销移动"), Some(1));
    assert_eq!(document.clips[0].channels[0], original);
}

#[test]
fn an_insert_command_cannot_replace_an_existing_key() {
    let authoritative = Arc::new(test_document());
    let original = authoritative.clips[0].channels[0].clone();
    let mut replacement = original.keys[0].clone();
    replacement.value[0] = 100.0;
    let edit = Edit::Key {
        clip: 0,
        channel: 0,
        before: None,
        after: Some(replacement),
    };
    let mut candidate = (*authoritative).clone();
    assert!(
        edit.apply(&mut candidate, true).is_err(),
        "插入命令不得悄悄变成替换现有帧"
    );
    assert_eq!(authoritative.clips[0].channels[0], original);
}

#[test]
fn failed_candidate_edits_leave_the_authoritative_arc_document_available() {
    let authoritative = Arc::new(cubic_document());
    let original = authoritative.clips[0].channels[0].clone();
    let before = original.keys[1].clone();
    let mut after = before.clone();
    after.time = 2.0;
    let collision = Edit::Key {
        clip: 0,
        channel: 0,
        before: Some(before.clone()),
        after: Some(after),
    };
    let mut candidate = (*authoritative).clone();
    assert!(collision.apply(&mut candidate, true).is_err());
    let invalid = Edit::Key {
        clip: 0,
        channel: 0,
        before: Some(before),
        after: Some(Keyframe {
            time: 1.0,
            value: vec![f32::NAN; 3],
            in_tangent: vec![0.0; 3],
            out_tangent: vec![0.0; 3],
        }),
    };
    assert!(invalid.apply(&mut candidate, true).is_err());
    assert_eq!(authoritative.clips[0].channels[0], original);
    assert_eq!(
        authoritative.clips[0].channels[0].sample(0.5),
        original.sample(0.5)
    );
}

#[test]
fn undoing_quaternion_value_edit_restores_author_values_without_renormalizing_them() {
    let mut document = test_document();
    let channel = &mut document.clips[0].channels[0];
    channel.path = "rotation".into();
    channel.keys[0].value = vec![0.0, 0.0, 0.0, 0.9999999];
    channel.keys[1].value = vec![0.0, 1.0, 0.0, 0.0];
    let original = channel.clone();
    let before = original.keys[0].clone();
    let mut after = before.clone();
    after.value = vec![0.0, 2.0, 0.0, 2.0];
    let edit = Edit::Key {
        clip: 0,
        channel: 0,
        before: Some(before),
        after: Some(after),
    };
    edit.apply(&mut document, true).expect("编辑旋转");
    assert!(
        (document.clips[0].channels[0].keys[0]
            .value
            .iter()
            .map(|value| value * value)
            .sum::<f32>()
            - 1.0)
            .abs()
            < 0.00001
    );
    edit.apply(&mut document, false).expect("撤销旋转");
    assert_eq!(document.clips[0].channels[0], original);
}

pub(super) fn app_context() -> (App, PathBuf, PathBuf) {
    let mut app = App::new();
    app.add_plugins(MinimalPlugins)
        .init_resource::<SceneEditorNumericScrubMouseGuard>()
        .init_resource::<AssetPreviewWorkspace>()
        .init_resource::<ButtonInput<MouseButton>>()
        .add_message::<MouseWheel>()
        .add_message::<NumericInputCommitted>();
    let root = feathrise_editor_core::workspace_asset_root();
    let alpha = root.join("animation-regression-alpha.glb");
    let beta = root.join("animation-regression-beta.glb");
    let host = AnimationHost {
        asset_root: root,
        open: true,
        selected_asset: Some("animation-regression-alpha.glb".into()),
        sidebar_assets_visible: true,
        ..default()
    };
    let mut state = AnimationEditorState::default();
    state.active = Some(alpha.clone());
    state.visible = true;
    state
        .sessions
        .insert(alpha.clone(), Session::new(test_document()));
    state
        .sessions
        .insert(beta.clone(), Session::new(test_document()));
    assert!(state.select_current_clip() && state.enter_animation_edit()); // 原作者回归明确取得编辑权限。
    app.insert_resource(host)
        .insert_resource(state)
        .insert_resource(AssetPreviewState {
            selected_path: Some("animation-regression-alpha.glb".into()),
            content: AssetPreviewContent::Model {
                handle: Handle::default(),
                root: Entity::PLACEHOLDER,
                phase: AssetPreviewPhase::Ready,
            },
            ..default()
        });
    (app, alpha, beta)
}

pub(super) fn run_until_idle(app: &mut App) {
    let deadline = Instant::now() + Duration::from_secs(5);
    loop {
        app.update();
        if !app.world().resource::<AnimationEditorState>().busy() {
            return;
        }
        assert!(
            Instant::now() < deadline,
            "后台作者任务应能在测试期限内非阻塞完成"
        );
        std::thread::yield_now(); // 仅测试线程等待，不进入生产帧关键路径。
    }
}

#[test]
fn selection_then_explicit_edit_is_required_to_change_the_draft() {
    use AnimationAction::*;
    let (mut app, _, _) = app_context();
    app.add_systems(Update, drive::drive);
    {
        let mut state = app.world_mut().resource_mut::<AnimationEditorState>();
        state.return_to_animation_preview();
        state.seek(0.5);
        control::action(&mut state, ToggleEditing);
        assert!(!state.editable());
        control::action(&mut state, NextClip);
        assert!(!state.can_edit_selected(), "浏览其他内嵌片段只能预览");
        control::action(&mut state, PreviousClip);
        assert!(!state.can_edit_selected(), "回到内嵌片段也不能授予编辑资格");
        state.seek(0.5);
        control::action(&mut state, InsertKey);
        assert!(state.pending.is_none());
        assert!(state.select_current_clip()); // 模拟正式文件片段已采用后的选中回执。
        assert!(state.can_edit_selected() && !state.editable());
        control::action(&mut state, InsertKey);
        assert!(state.pending.is_none() && !state.current().unwrap().dirty());
        control::action(&mut state, ToggleEditing);
        assert!(state.editable());
        control::action(&mut state, InsertKey);
    }
    run_until_idle(&mut app);
    let mut state = app.world_mut().resource_mut::<AnimationEditorState>();
    assert!(state.current().unwrap().dirty());
    assert_eq!(state.current().unwrap().document.clips[0].channels[0].keys.len(), 3);
    control::action(&mut state, ToggleEditing);
    assert!(state.can_edit_selected() && !state.editable());
    state.return_to_animation_preview(); // 同一标签再次打开也须重新明确选动作。
    assert!(!state.can_edit_selected() && state.current().unwrap().dirty());
}

#[test]
fn tab_switch_keeps_explicit_clip_on_its_session_only() {
    use feathrise_editor_core::PresetWorkspaceTab::{AssetPreview, Scene};
    let (mut app, alpha, beta) = app_context();
    let mut state = app.world_mut().resource_mut::<AnimationEditorState>();
    state.sync_animation_scope(AssetPreview, true, false);
    state.sync_animation_scope(Scene, true, false);
    assert!(!state.editing_animation());
    state.active = Some(beta);
    assert!(!state.can_edit_selected());
    state.active = Some(alpha.clone());
    state.sync_animation_scope(AssetPreview, true, false);
    assert!(state.can_edit_selected() && !state.editing_animation());
    assert!(state.enter_animation_edit());
    assert!(state.close_animation_timeline());
    assert!(!state.can_edit_selected());
    assert!(state.select_current_clip());
    state.sessions.insert(alpha, Session::new(test_document()));
    assert!(!state.can_edit_selected(), "同路径的新文件会话不得继承旧片段选择");
}

#[test]
fn creating_the_first_clip_keeps_preview_until_edit_and_supports_redo() {
    use AnimationAction::*;
    let (mut app, source, _) = app_context();
    app.add_systems(Update, drive::drive);
    let fixture = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("tests/fixtures/animation_preview/skinned_rig.glb");
    let document = AnimationDocument::load(&fixture).expect("读取已有的零动作蒙皮夹具");
    assert!(document.clips.is_empty());
    {
        let mut state = app.world_mut().resource_mut::<AnimationEditorState>();
        state.return_to_animation_preview();
        state.sessions.insert(source, Session::new(document));
        assert!(state.can_create_clip());
        control::action(&mut state, CreateClip);
    }
    run_until_idle(&mut app);
    {
        let mut state = app.world_mut().resource_mut::<AnimationEditorState>();
        assert!(state.can_edit_selected() && !state.editable());
        assert!(state.timeline_shown(), "显式新建动作应打开时间轴");
        assert_eq!(state.current().unwrap().document.clips.len(), 1);
        assert!(state.current().unwrap().dirty());
        control::action(&mut state, ToggleEditing);
        control::action(&mut state, Undo);
    }
    run_until_idle(&mut app);
    {
        let mut state = app.world_mut().resource_mut::<AnimationEditorState>();
        assert!(state.editable() && state.view().can_redo);
        assert!(state.current().unwrap().document.clips.is_empty());
        control::action(&mut state, Redo);
    }
    run_until_idle(&mut app);
    let state = app.world().resource::<AnimationEditorState>();
    assert!(state.editable());
    assert_eq!(state.current().unwrap().document.clips.len(), 1);
}

#[test]
fn scene_source_edit_creates_and_saves_the_first_clip() {
    use feathrise_editor_animation_model::{
        media::ExpandedAssetPreview,
        request::{DirectoryAnimationAction, SourceAnimationNode},
    };
    use feathrise_editor_core::PresetWorkspaceTab;
    use super::data::tests::TemporaryDirectory;

    for (select_node, recheck_during_creation) in [(false, false), (true, true)] {
        let fixture = TemporaryDirectory::new();
        let root = fixture.0.clone();
        let source = root.join("animation-regression-alpha.glb");
        let bytes = include_bytes!("../../../tests/fixtures/scene/probe.glb");
        let texture = include_bytes!("../../../tests/fixtures/scene/albedo.png");
        std::fs::write(&source, bytes).unwrap();
        // 原 GLB 引用同目录纹理，复制完整资产才能取得可写的冻结来源。
        std::fs::write(root.join("albedo.png"), texture).unwrap();

        let (mut app, _, _) = app_context();
        let world = app.world_mut();
        let mut host = world.resource_mut::<AnimationHost>();
        host.asset_root = root.clone();
        host.tab = PresetWorkspaceTab::AssetPreview;
        world.resource_mut::<AssetPreviewWorkspace>().expanded = Some(ExpandedAssetPreview {
            id: 7,
            path: "animation-regression-alpha.glb".into(),
            return_tab: PresetWorkspaceTab::Scene,
            view: default(), image: default(), framed: false,
            target: default(), audio_position: 0.0,
        });
        let mut state = world.resource_mut::<AnimationEditorState>();
        *state = AnimationEditorState::default();
        let node = select_node.then(|| SourceAnimationNode {
            index: 0, path: vec!["ProjectAssetNode".into()], mesh_index: Some(0),
        });
        state.queue_directory_animation(root.clone(), source.clone(), 7,
            DirectoryAnimationAction::Edit { clip: None, node });
        app.add_systems(Update, drive::drive);
        if recheck_during_creation {
            let deadline = Instant::now() + Duration::from_secs(5);
            loop {
                app.update();
                let mut state = app.world_mut().resource_mut::<AnimationEditorState>();
                if state.directory_pick.as_ref().is_some_and(|pick|
                    matches!(pick.action, DirectoryAnimationAction::EnterCreated { .. }))
                {
                    // 模型预览可能在创建后台任务期间换代；先复验磁盘，再完成原编辑意图。
                    let session = state.current_mut().unwrap();
                    session.source_changed = true;
                    session.external_change_confirmed = false;
                    break;
                }
                assert!(Instant::now() < deadline, "应启动新动画的后台创建");
                std::thread::yield_now();
            }
        }
        run_until_idle(&mut app);

        {
            let mut state = app.world_mut().resource_mut::<AnimationEditorState>();
            assert!(state.editable(), "场景源动画应进入编辑，节点选择={select_node}：{}", state.status);
            assert!(state.current().is_some_and(Session::dirty), "新动画应保留为草稿");
            assert_eq!(state.current().unwrap().document.clips.len(), 1);
            if select_node {
                assert_eq!(state.current().unwrap().selected_node, Some(0));
            }
            assert_eq!(std::fs::read(&source).unwrap().as_slice(), bytes, "进入编辑只创建草稿");
            state.seek(0.5);
            control::action(&mut state, AnimationAction::InsertKey);
        }
        run_until_idle(&mut app);
        let state = app.world().resource::<AnimationEditorState>();
        assert!(state.current().unwrap().document.clips[0].channels.iter()
            .any(|channel| channel.keys.iter().any(|key| key.time == 0.5)));
        queue(&mut app, PendingAction::Save);
        let saved = AnimationDocument::load(&source).unwrap();
        assert_eq!(saved.clips.len(), 1);
        assert!(saved.clips[0].channels.iter().any(|channel| channel.keys.iter().any(|key| key.time == 0.5)));
        assert_eq!(std::fs::read(root.join("albedo.png")).unwrap().as_slice(), texture);

        app.world_mut().resource_mut::<AnimationEditorState>().queue_directory_animation(
            root, source, 7, DirectoryAnimationAction::Edit { clip: None, node: None },
        );
        run_until_idle(&mut app);
        let state = app.world().resource::<AnimationEditorState>();
        assert!(state.editable());
        assert_eq!(state.current().unwrap().document.clips.len(), 1, "再次编辑应复用已有片段");
    }
}

#[test]
fn insert_key_keeps_the_exact_playhead_at_both_display_rates() {
    let time = 1.0 / 24.0;
    for fps in [30, 60] {
        let (mut app, _, _) = app_context();
        app.add_systems(Update, drive::drive);
        {
            let mut state = app.world_mut().resource_mut::<AnimationEditorState>();
            state.fps = fps;
            state.seek(time); // 源 GLB 可使用与显示帧率不同的时间网格。
            control::action(&mut state, AnimationAction::InsertKey);
        }
        run_until_idle(&mut app);
        let mut state = app.world_mut().resource_mut::<AnimationEditorState>();
        let session = state.current().unwrap();
        let keys = &session.document.clips[0].channels[0].keys;
        assert_eq!(keys.iter().map(|key| key.time).collect::<Vec<_>>(), [0.0, time, 2.0]);
        assert_eq!(session.position, time);
        control::action(&mut state, AnimationAction::InsertKey);
        assert!(state.pending.is_none(), "已有精确时间的键不应再插入");
    }
}

#[test]
fn playback_waits_for_the_complete_draft_scene_and_its_published_pose() {
    use bevy::time::TimeUpdateStrategy;
    use feathrise_editor_animation_model::{
        media::{AssetPreviewModelBounds, DisplayedModelDocument, ExpandedAssetPreview},
        preview::{Pose, PreviewRuntime}, types::{BindingIdentity, BindingTarget, ModelBank, SkeletonMapping},
    };
    use feathrise_editor_core::PresetWorkspaceTab;

    let (mut app, source, _) = app_context();
    app.insert_resource(TimeUpdateStrategy::ManualDuration(Duration::from_millis(40)))
        .add_systems(Update, drive::drive);
    app.world_mut().resource_mut::<AnimationHost>().tab = PresetWorkspaceTab::AssetPreview;
    app.world_mut().resource_mut::<AssetPreviewWorkspace>().expanded = Some(ExpandedAssetPreview {
        id: 1, path: "animation-regression-alpha.glb".into(), return_tab: PresetWorkspaceTab::Scene,
        view: default(), image: default(), framed: false,
        target: default(), audio_position: 0.0,
    });
    app.world_mut().resource_mut::<AssetPreviewWorkspace>().central_active = true;
    let root = Entity::PLACEHOLDER;
    let (document, clip, position, revision, request) = {
        let mut state = app.world_mut().resource_mut::<AnimationEditorState>();
        state.seek(0.25);
        state.playing = true;
        let session = state.current().unwrap();
        (session.document.clone(), session.clip, session.position,
            state.source_revision(), state.model_binding_revision)
    };
    {
        let mut preview = app.world_mut().resource_mut::<AssetPreviewState>();
        let mut model = AssetPreviewModelSession::new(1, default());
        model.scene_ready = true;
        model.scene_mesh_count = 1;
        preview.model = Some(model);
        preview.render_visible = true;
        preview.displayed_document = Some(DisplayedModelDocument { document: document.clone(), root,
            generation: 1, gltf: default(), scene: default(), valid: true, complete_root: false });
    }
    let pose = Arc::new(Pose { document: Arc::downgrade(&document), clip, draft: None, time: position,
        local: default(), materials: Default::default(), morph_weights: default(), model_local: None, world: default(), rig: Default::default(), model_world: None,
        skeleton: Arc::from([]), bounds: AssetPreviewModelBounds { minimum: Vec3::ZERO, maximum: Vec3::ONE } });
    let identity = BindingIdentity { source, revision, request, model: "animation-regression-alpha.glb".into(),
        retarget: false, embedded_generation: Some(1), target: Some(BindingTarget { root, generation: 1,
            scene: default(), document: Arc::downgrade(&document) }) };
    app.insert_resource(BindingState { identity: Some(identity), active: true, handle: Some(default()),
        mapping: Some(SkeletonMapping { names: default(), retarget: None, embedded_nodes: default() }),
        banks: std::array::from_fn(|_| ModelBank { scanned: true, ..default() }), ..default() });
    app.insert_resource(PreviewRuntime { published_pose: Some(pose), in_place_hidden_scene: Some(root), ..default() });
    app.update();
    app.update();
    assert_eq!(app.world().resource::<AnimationEditorState>().position(), position,
        "旧姿态即使仍留在运行时，局部根未升级前也不能推进播放头");
    app.world_mut().resource_mut::<AssetPreviewState>().displayed_document.as_mut().unwrap().complete_root = true;
    app.update();
    assert!(app.world().resource::<AnimationEditorState>().position() > position,
        "同版完整根和已发布姿态齐备后应继续播放");
}

#[test]
fn numeric_controls_follow_the_bound_target_and_never_write_a_background_clip() {
    use feathrise_editor_animation_model::assembly::{SceneClipCommand, SceneTimelineHost};
    let (mut app, _, _) = app_context();
    app.add_systems(Update, control::input);
    let mut scene = SceneTimelineHost { open: true, editing: true, editable: true, identity: Some(3), ..default() };
    scene.view.editable = true;
    scene.view.binding = !7;
    scene.path = Some("baseColorFactor");
    scene.view.key_values = vec![0.; 3];
    let field = app.world_mut().spawn(AnimationNumericInput {
        field: AnimationNumericField::Color(0), binding: scene.view.binding,
    }).id();
    app.insert_resource(scene);
    let commit = |app: &mut App| {
        app.world_mut().write_message(NumericInputCommitted {
            entity: field, value: NumericValue::F32(2.), outcome: NumericInputCommitOutcome::Accepted,
            source: NumericInputCommitSource::Text, changed: true, edited: true,
        });
        app.update();
        app.world_mut().resource_mut::<SceneTimelineHost>().command.take()
    };
    assert!(matches!(commit(&mut app), Some(SceneClipCommand::SetMaterial(0, 2.))));
    app.world_mut().resource_mut::<SceneTimelineHost>().path = Some("translation");
    assert!(commit(&mut app).is_none(), "材质控件不能写入变换轨");
    app.world_mut().resource_mut::<SceneTimelineHost>().path = Some("baseColorFactor");
    app.world_mut().resource_mut::<SceneTimelineHost>().view.binding = !8;
    assert!(commit(&mut app).is_none(), "旧通道的提交不能改写新通道");
    use feathrise_editor_animation_model::assembly::ClipFrameField;
    let range = AnimationNumericField::Range(ClipFrameField::Frame);
    let binding = range.scene_binding(app.world().resource::<SceneTimelineHost>());
    app.world_mut().entity_mut(field).insert(AnimationNumericInput { field: range, binding });
    app.world_mut().resource_mut::<SceneTimelineHost>().view.binding = !9;
    assert!(matches!(commit(&mut app), Some(SceneClipCommand::Frame(ClipFrameField::Frame, 2.))));
    app.world_mut().resource_mut::<SceneTimelineHost>().identity = Some(5);
    assert!(commit(&mut app).is_none(), "换片段时必须拒绝旧的播放头输入");
    app.world_mut().resource_mut::<SceneTimelineHost>().open = false;
    assert!(commit(&mut app).is_none());
    assert!(app.world().resource::<AnimationEditorState>().pending.is_none());
}

pub(super) fn commit_numeric_value(app: &mut App, field: AnimationNumericField, value: f32) {
    let binding = app.world().resource::<AnimationEditorState>().revision();
    let entity = app.world_mut().spawn(AnimationNumericInput {
        field,
        binding,
    }).id();
    app.world_mut().write_message(NumericInputCommitted {
        entity,
        value: NumericValue::F32(value),
        outcome: NumericInputCommitOutcome::Accepted,
        source: NumericInputCommitSource::Text,
        changed: true,
        edited: true,
    });
    run_until_idle(app);
}

fn material_context() -> (App, usize) {
    use feathrise_editor_animation_model::data::tests::test_scene;
    let (mut app, alpha, _) = app_context();
    app.add_systems(Update, (control::input, drive::drive).chain());
    let mut doc = test_scene(&serde_json::json!({
        "asset":{"version":"2.0"}, "nodes":[{"mesh":0}], "scenes":[{"nodes":[0]}],
        "meshes":[{"primitives":[{"attributes":{"POSITION":0}}]}]
    }));
    doc.clips.push(doc.create_clip().unwrap());
    let mut session = Session::new(doc);
    let row = session.document.clips[0].channels.iter().position(|c| c.path == "baseColorFactor").unwrap();
    session.select_channel_row(0, Some(row));
    app.world_mut().resource_mut::<AnimationEditorState>().sessions.insert(alpha, session);
    (app, row)
}

#[test]
fn material_fields_key_the_current_mesh_and_undo_returns_to_the_base_value() {
    let (mut app, row) = material_context();
    commit_numeric_value(&mut app, AnimationNumericField::Roughness, 0.5);
    assert!(!app.world().resource::<AnimationEditorState>().current().unwrap().dirty());
    commit_numeric_value(&mut app, AnimationNumericField::Color(1), 0.25);
    let view = app.world().resource::<AnimationEditorState>().view();
    assert_eq!(view.key_values, [1.0, 0.25, 1.0]);
    queue(&mut app, PendingAction::Undo);
    let state = app.world().resource::<AnimationEditorState>();
    assert!(!state.current().unwrap().dirty());
    assert!(state.current().unwrap().document.clips[0].channels[row].keys.is_empty());
    queue(&mut app, PendingAction::Redo);
    assert_eq!(app.world().resource::<AnimationEditorState>().view().key_values, [1.0, 0.25, 1.0]);
}

#[test]
fn manual_material_edits_require_an_existing_key_at_the_exact_time() {
    let (mut app, _) = material_context();
    app.world_mut().resource_mut::<AnimationEditorState>().auto_key = false;
    let green = AnimationNumericField::Color(1);
    commit_numeric_value(&mut app, green, 0.25);
    assert!(!app.world().resource::<AnimationEditorState>().current().unwrap().dirty());
    control::action(&mut app.world_mut().resource_mut::<AnimationEditorState>(), AnimationAction::InsertKey);
    run_until_idle(&mut app);
    commit_numeric_value(&mut app, green, 0.25);
    let state = app.world().resource::<AnimationEditorState>();
    assert_eq!(state.view().key_values, [1.0, 0.25, 1.0]);
    app.world_mut().resource_mut::<AnimationEditorState>().seek(0.00001);
    commit_numeric_value(&mut app, green, 0.75);
    assert_eq!(app.world().resource::<AnimationEditorState>().current().unwrap().cursor, 2);
}

#[test]
fn selected_mesh_channels_insert_together_and_pose_only_captures_trs() {
    use feathrise_editor_ui::animation_timeline::panel::RowId;
    let (mut app, color) = material_context();
    let mut state = app.world_mut().resource_mut::<AnimationEditorState>();
    let original = state.current().unwrap().document.clips[0].channels.clone();
    let row = |path| original.iter().position(|channel| channel.path == path).unwrap();
    let roughness = row("roughnessFactor");
    let position = row("translation");
    let time = 1.0 / 24.0;
    for index in [roughness, position] {
        super::timeline::choose_row(&mut state, RowId::Track(index), false, true);
    }
    state.seek(time);
    control::action(&mut state, AnimationAction::InsertKey);
    run_until_idle(&mut app);
    let session = app.world().resource::<AnimationEditorState>().current().unwrap();
    assert_eq!(session.cursor, 1);
    let channels = &session.document.clips[0].channels;
    assert_eq!(channels[color].keys[0].value, [1.0; 3]);
    assert_eq!(channels[roughness].keys[0].value, [1.0]);
    for (index, channel) in channels.iter().enumerate() {
        let keyed = [color, roughness, position].contains(&index);
        assert_eq!(channel.keys.iter().any(|k| k.time == time), keyed);
        assert_eq!(session.selected.contains(index, time), keyed);
        assert_eq!(session.keying_tracks.contains(index), keyed);
    }
    queue(&mut app, PendingAction::Undo);
    let session = app.world().resource::<AnimationEditorState>().current().unwrap();
    assert_eq!(session.document.clips[0].channels, original);
    // 首帧位置已有键，材质仍应补齐，原变换曲线完全保留。
    let mut state = app.world_mut().resource_mut::<AnimationEditorState>();
    state.seek(0.0);
    control::action(&mut state, AnimationAction::InsertKey);
    run_until_idle(&mut app);
    let session = app.world().resource::<AnimationEditorState>().current().unwrap();
    assert_eq!(session.document.clips[0].channels[position], original[position]);
    assert_eq!(session.selected.0.len(), 2);
    let mut state = app.world_mut().resource_mut::<AnimationEditorState>();
    state.seek(time);
    control::action(&mut state, AnimationAction::InsertPose);
    run_until_idle(&mut app);
    let session = app.world().resource::<AnimationEditorState>().current().unwrap();
    for channel in &session.document.clips[0].channels {
        assert_eq!(channel.keys.iter().any(|k| k.time == time), PoseProperty::from_path(&channel.path).is_some());
    }
}

#[test]
fn morph_track_button_adds_and_selects_the_same_source_draft_channel() {
    use feathrise_editor_animation_model::{data::{ContentKind, tests::test_scene}, request::GlbTreeSelection};
    use serde_json::json;

    let (mut app, alpha, beta) = app_context();
    app.add_systems(Update, (control::input, drive::drive).chain());
    let mut document = test_scene(&json!({
        "asset": {"version": "2.0"},
        "scenes": [{"nodes": [0, 1]}],
        "nodes": [{"name": "共用网格", "mesh": 0}, {"name": "表情", "mesh": 0, "weights": [0.75, -0.25]}],
        "meshes": [{"weights": [0.25, 0.5], "primitives": [{
            "attributes": {"POSITION": 0}, "targets": [{"POSITION": 0}, {"POSITION": 0}]
        }]}],
        "accessors": [{"componentType": 5126, "count": 3, "type": "VEC3", "min": [0, 0, 0], "max": [0, 0, 0]}]
    }));
    let (other, _) = document.content_at(ContentKind::Node, 0).unwrap();
    let (node, _) = document.content_at(ContentKind::Node, 1).unwrap();
    document.clips.push(document.create_clip().unwrap());
    let session = Session::new(document);
    let original = session.document.clips[0].channels.clone();
    app.world_mut().resource_mut::<AnimationEditorState>().sessions.insert(alpha.clone(), session);

    let mut selection = GlbTreeSelection::default();
    let state = app.world().resource::<AnimationEditorState>();
    selection.select(alpha.clone(), Some(other), false, false, false);
    let old_target = control::morph_track_target(state, Some(&selection)).unwrap();
    selection.select(alpha.clone(), Some(node), false, false, false);
    let current_target = control::morph_track_target(state, Some(&selection)).unwrap();
    app.insert_resource(selection);

    // 两个节点共用同一网格。切换选区后，旧按钮释放不能给任一节点添加轨道。
    for target in [old_target, current_target] {
        let binding = app.world().resource::<AnimationEditorState>().revision();
        app.world_mut().spawn((AnimationButton { action: AnimationAction::CreateMorphTrack, binding },
            MorphTrackTarget(Some(target)), EditorButtonClick::triggered()));
        run_until_idle(&mut app);
        assert_eq!(app.world().resource::<AnimationEditorState>().current().unwrap().dirty(), target == current_target);
    }

    let state = app.world().resource::<AnimationEditorState>();
    assert_eq!(state.source(), Some(alpha.as_path()));
    assert!(!state.sessions[&beta].dirty());
    let session = state.current().unwrap();
    assert_eq!(session.selected_node, Some(node.id));
    assert_eq!(session.channel, Some(original.len()));
    let channels = &session.document.clips[0].channels;
    assert_eq!(&channels[..original.len()], original.as_slice());
    assert_eq!(channels.len(), original.len() + 1);
    let added = &channels[original.len()];
    assert_eq!((added.node, added.path.as_str()), (node.id, "weights"));
    assert_eq!(added.keys[0].value, [0.75, -0.25]);

    queue(&mut app, PendingAction::Undo);
    let session = app.world().resource::<AnimationEditorState>().current().unwrap();
    assert_eq!(session.document.clips[0].channels, original);
    assert!(!session.dirty());
}

#[test]
fn morph_numeric_input_edits_a_fifth_weight_and_preserves_other_values_and_tangents() {
    let (mut app, alpha, _) = app_context();
    app.add_systems(Update, (control::input, drive::drive).chain());
    let mut document = cubic_document();
    let channel = &mut document.clips[0].channels[0];
    channel.path = "weights".into();
    for key in &mut channel.keys {
        key.value.extend([0.75, -0.25]);
        key.in_tangent.extend([0.15, 0.25]);
        key.out_tangent.extend([-0.15, -0.25]);
    }
    let original = channel.clone();
    {
        let mut state = app.world_mut().resource_mut::<AnimationEditorState>();
        state.sessions.insert(alpha, Session::new(document));
        state.current_mut().unwrap().select_channel_row(original.node, Some(0));
        for _ in 0..4 {
            control::action(&mut state, AnimationAction::NextMorphTarget);
        }
        control::action(&mut state, AnimationAction::ToggleAutoKey);
        state.seek(0.5);
    }
    commit_numeric_value(&mut app, AnimationNumericField::MorphWeight, 0.4);
    {
        let mut state = app.world_mut().resource_mut::<AnimationEditorState>();
        assert_eq!(state.current().unwrap().document.clips[0].channels[0], original);
        state.seek(1.0);
    }
    commit_numeric_value(&mut app, AnimationNumericField::MorphWeight, 0.4);
    {
        let mut state = app.world_mut().resource_mut::<AnimationEditorState>();
        let edited = &state.current().unwrap().document.clips[0].channels[0].keys[1];
        let mut expected = original.keys[1].clone();
        expected.value[4] = 0.4;
        assert_eq!(*edited, expected);
        state.seek(0.5);
        control::action(&mut state, AnimationAction::ToggleAutoKey);
    }
    commit_numeric_value(&mut app, AnimationNumericField::MorphWeight, 0.6);
    let state = app.world().resource::<AnimationEditorState>();
    let inserted = &state.current().unwrap().document.clips[0].channels[0].keys[1];
    let mut expected = original.sample(0.5);
    expected[4] = 0.6;
    assert_eq!(inserted.time, 0.5);
    assert_eq!(inserted.value, expected);
}

#[test]
fn key_frame_moves_only_the_selected_key_and_preserves_cubic_tangents() {
    let (mut app, alpha, _) = app_context();
    app.add_systems(Update, (control::input, drive::drive).chain());
    let mut session = Session::new(cubic_document());
    session.key = Some(1);
    session.position = 0.0;
    let mut expected = session.document.clips[0].channels[0].keys.clone();
    {
        let mut state = app.world_mut().resource_mut::<AnimationEditorState>();
        state.sessions.insert(alpha, session);
        expected[1].time = 15.5 / state.fps as f32;
        assert!(state.view().key_values.is_empty(), "变换轨不向底栏投影 XYZ");
    }
    commit_numeric_value(&mut app, AnimationNumericField::Frame, 15.5);
    let state = app.world().resource::<AnimationEditorState>();
    assert_eq!(state.current().unwrap().document.clips[0].channels[0].keys, expected);
    assert_eq!(state.current().unwrap().selected, crate::types::KeySelection::single(0, expected[1].time));
}

// 与属性栏相同，基于已经显示的局部姿势提交变换，保留这一帧先前的草稿。
fn edit_selected_pose(app: &mut App, edit: impl FnOnce(&mut Transform)) {
    let mut state = app.world_mut().resource_mut::<AnimationEditorState>();
    let session = state.current().unwrap();
    let node = session.selected_node.unwrap();
    let preview = super::preview::for_input_tests_at(session.document.clone(), session.clip, session.position, session.pose.clone());
    let before = preview.published_pose.unwrap().local[node];
    let mut after = before;
    edit(&mut after);
    state.edit_pose(node, before, after);
    drop(state);
    run_until_idle(app);
}

#[test]
fn property_auto_key_edits_one_curve_and_retains_pending_manual_pose() {
    let (mut app, alpha, _) = app_context();
    app.add_systems(Update, (control::input, drive::drive).chain());
    let mut document = test_document();
    // 同一骨骼的三次旋转若被误补键，曲线会改变，即便新增的旋转值是当前采样值。
    let rotation = &mut document.clips[0].channels[1];
    rotation.node = 0;
    rotation.path = "rotation".into();
    rotation.keys[0].value = vec![0.0, 0.0, 0.0, 1.0];
    rotation.keys[1].value = vec![0.0, 0.0, 1.0, 0.0];
    rotation.set_interpolation("CUBICSPLINE").unwrap();
    // 合法的权重目标带有网格，进入会话时会追加材质轨。撤销应还原编辑前的全部轨道。
    let session = Session::new(document);
    let original = session.document.clips[0].channels.clone();
    {
        let mut state = app.world_mut().resource_mut::<AnimationEditorState>();
        state.sessions.insert(alpha, session);
        state.seek(0.5);
    }
    edit_selected_pose(&mut app, |pose| pose.translation.x = 9.0);
    let edited = {
        let mut state = app.world_mut().resource_mut::<AnimationEditorState>();
        let session = state.current().unwrap();
        let channels = &session.document.clips[0].channels;
        assert_eq!(channels[0].keys[1].time, 0.5);
        assert_eq!(channels[0].keys[1].value[0], 9.0);
        assert_eq!(channels[1], original[1]);
        assert_eq!(session.cursor, 1);
        let edited = channels.clone();
        control::action(&mut state, AnimationAction::Undo);
        edited
    };
    run_until_idle(&mut app);
    {
        let mut state = app.world_mut().resource_mut::<AnimationEditorState>();
        assert_eq!(state.current().unwrap().document.clips[0].channels, original);
        control::action(&mut state, AnimationAction::Redo);
    }
    run_until_idle(&mut app);
    {
        let mut state = app.world_mut().resource_mut::<AnimationEditorState>();
        assert_eq!(state.current().unwrap().document.clips[0].channels, edited);
        state.seek(1.0);
        control::action(&mut state, AnimationAction::ToggleAutoKey);
    }
    edit_selected_pose(&mut app, |pose| pose.translation.x = 11.0);
    {
        let mut state = app.world_mut().resource_mut::<AnimationEditorState>();
        let session = state.current().unwrap();
        assert_eq!(session.document.clips[0].channels, edited);
        assert_eq!(session.pose.as_ref().unwrap().get(0).unwrap().transform.translation.x, 11.0);
        assert_eq!(session.cursor, 1);
        control::action(&mut state, AnimationAction::ToggleAutoKey);
    }
    edit_selected_pose(&mut app, |pose| pose.translation.y = 14.0);
    let state = app.world().resource::<AnimationEditorState>();
    let session = state.current().unwrap();
    let channels = &session.document.clips[0].channels;
    assert_eq!(channels[0].keys[2].time, 1.0);
    assert_eq!(&channels[0].keys[2].value[..2], &[11.0, 14.0]);
    assert_eq!(channels[1], original[1], "插入姿势只修改实际编辑的属性");
    assert!(session.pose.is_none());
    assert_eq!(session.cursor, 2);
}

#[test]
fn manual_pose_keeps_two_bones_at_one_frame_and_inserts_one_history_entry() {
    use AnimationAction::*;
    let (mut app, _, _) = app_context();
    crate::install_controls(&mut app);
    app.add_systems(Update, drive::drive.after(feathrise_editor_animation_model::assembly::AnimationSystems::Input));
    let lane = crate::test_support::spawn_timeline_track(&mut app, None, Vec2::ZERO);
    let root = app.world().get::<ChildOf>(lane).unwrap().parent();
    let next = crate::test_support::action_button(app.world_mut(), root, feathrise_editor_ui::animation_timeline::panel::Action::NextFrame);
    let original = {
        let mut state = app.world_mut().resource_mut::<AnimationEditorState>();
        state.seek(0.5);
        control::action(&mut state, ToggleAutoKey);
        state.active_document().unwrap().clips[0].channels.clone()
    };
    edit_selected_pose(&mut app, |pose| pose.translation.x = 9.0);
    control::action(&mut app.world_mut().resource_mut::<AnimationEditorState>(), NextBone);
    edit_selected_pose(&mut app, |pose| pose.scale.z = 3.0);
    let apply = |app: &mut App, action| {
        control::action(&mut app.world_mut().resource_mut::<AnimationEditorState>(), action);
        run_until_idle(app);
    };
    app.world_mut().entity_mut(next).insert(EditorButtonClick::triggered());
    app.update();
    {
        let state = app.world().resource::<AnimationEditorState>();
        let session = state.current().unwrap();
        let draft = session.pose.as_ref().unwrap();
        assert_eq!(session.position, 0.5);
        assert_eq!(session.selected_node, Some(1));
        assert_eq!(draft.len(), 2);
        assert_eq!(draft.get(0).unwrap().transform.translation.x, 9.0);
        assert_eq!(draft.get(1).unwrap().transform.scale.z, 3.0);
        assert_eq!(session.document.clips[0].channels, original);
        assert_eq!(session.cursor, 0);
    }
    apply(&mut app, InsertPose);
    let edited = {
        let state = app.world().resource::<AnimationEditorState>();
        let session = state.current().unwrap();
        let channels = &session.document.clips[0].channels;
        assert_eq!(session.cursor, 1);
        assert!(session.pose.is_none());
        assert_eq!((session.selected_node, session.channel), (Some(1), Some(1)));
        assert_eq!(channels[0].sample(0.5)[0], 9.0);
        assert_eq!(channels[1].sample(0.5)[2], 3.0);
        channels.clone()
    };
    apply(&mut app, Undo);
    let session = app.world().resource::<AnimationEditorState>().current().unwrap();
    assert_eq!(session.cursor, 0);
    assert_eq!((session.selected_node, session.channel), (Some(1), Some(1)));
    assert_eq!(session.document.clips[0].channels, original);
    apply(&mut app, Redo);
    let session = app.world().resource::<AnimationEditorState>().current().unwrap();
    assert_eq!(session.cursor, 1);
    assert_eq!((session.selected_node, session.channel), (Some(1), Some(1)));
    assert_eq!(session.document.clips[0].channels, edited);
}

#[test]
fn property_rotation_keeps_cubic_samples_in_the_original_hemisphere() {
    for auto_key in [true, false] {
        let (mut app, alpha, _) = app_context();
        app.add_systems(Update, (control::input, drive::drive).chain());
        let mut document = test_document();
        let channel = &mut document.clips[0].channels[0];
        channel.path = "rotation".into();
        channel.interpolation = "CUBICSPLINE".into();
        // 源四元数都取负半球且切线为零。编辑中间键时翻号会使小角度变化变成半圈旋转。
        channel.keys = [0.0, 0.5, 1.0].into_iter().map(|time| Keyframe {
            time,
            value: vec![0.0, 0.0, 0.0, -1.0],
            in_tangent: vec![0.0; 4],
            out_tangent: vec![0.0; 4],
        }).collect();
        {
            let mut state = app.world_mut().resource_mut::<AnimationEditorState>();
            state.sessions.insert(alpha, Session::new(document));
            state.auto_key = auto_key;
            state.seek(0.5);
        }
        edit_selected_pose(&mut app, |pose| pose.rotation = Quat::from_rotation_z(1.0_f32.to_radians()));
        if !auto_key {
            let mut state = app.world_mut().resource_mut::<AnimationEditorState>();
            assert!(state.current().unwrap().pose.is_some());
            control::action(&mut state, AnimationAction::InsertPose);
            drop(state);
            run_until_idle(&mut app);
        }
        let state = app.world().resource::<AnimationEditorState>();
        let channel = &state.active_document().unwrap().clips[0].channels[0];
        assert_eq!(channel.keys.len(), 3);
        assert!(channel.keys[1].value[3] < 0.0);
        let midpoint = Quat::from_array(channel.sample(0.25).try_into().unwrap());
        let angle = midpoint.to_euler(EulerRot::XYZ).2.to_degrees();
        assert!((angle - 0.5).abs() < 0.01, "三次曲线的中间采样应为约 0.5°，实际为 {angle}°");
    }
}

#[test]
fn directory_clip_adopts_latest_source_index_without_losing_drafts_and_expires_on_tab_change() {
    use feathrise_editor_animation_model::media::ExpandedAssetPreview;
    use super::data::tests::{TemporaryDirectory, write_directory_clip_fixture};
    use feathrise_editor_core::PresetWorkspaceTab;

    let (mut app, _, _) = app_context();
    let fixture = TemporaryDirectory::new();
    let root = fixture.0.clone();
    let alpha = root.join("animation-regression-alpha.glb");
    write_directory_clip_fixture(&alpha, "待机");
    let mut document = AnimationDocument::load(&alpha).unwrap();
    let snapshot = document.duplicate_clip(1).unwrap();
    Edit::ClipSlot { position: 2, snapshot, insert_forward: true }.apply(&mut document, true).unwrap();
    let snapshot = document.snapshot_clip(0).unwrap();
    Edit::ClipSlot { position: 0, snapshot, insert_forward: false }.apply(&mut document, true).unwrap();
    let mut draft = Session::new(document.save_rebased(&alpha).unwrap());
    draft.saved_cursor = None;
    let snapshot = draft.document.clone();
    let world = app.world_mut();
    world.resource_mut::<AnimationHost>().asset_root = root.clone();
    world.resource_mut::<AnimationHost>().tab = PresetWorkspaceTab::AssetPreview;
    world.resource_mut::<AssetPreviewWorkspace>().expanded = Some(ExpandedAssetPreview {
        id: 7,
        path: "animation-regression-alpha.glb".into(),
        return_tab: PresetWorkspaceTab::Scene,
        view: default(),
        image: default(), framed: false,
        target: default(),
        audio_position: 0.0,
    });
    {
        let mut state = world.resource_mut::<AnimationEditorState>();
        state.sessions.insert(alpha.clone(), draft);
        state.queue_directory_pick(root.clone(), alpha.clone(), 7, 0);
        state.queue_directory_pick(root.clone(), alpha.clone(), 7, 1);
    }
    app.add_systems(Update, drive::drive);
    run_until_idle(&mut app);
    let pose = Transform::from_xyz(2.0, 0.0, 0.0);
    {
        let mut state = app.world_mut().resource_mut::<AnimationEditorState>();
        assert_eq!(state.active_clip(), 1);
        assert_eq!(state.current().unwrap().document.clips[1].source_index, 2);
        assert!(state.playing);
        assert!(Arc::ptr_eq(&snapshot, &state.current().unwrap().document));
        assert!(state.current().unwrap().dirty());
        state.playing = false;
        state.current_mut().unwrap().set_pose(0, pose, PoseProperty::Translation);
        state.queue_directory_pick(root.clone(), alpha.clone(), 7, 0);
    }
    app.update();
    {
        let mut state = app.world_mut().resource_mut::<AnimationEditorState>();
        assert_eq!(state.active_clip(), 1);
        assert!(!state.playing);
        assert_eq!(state.current().unwrap().pose.as_ref().unwrap().get(0).unwrap().transform, pose);
        assert!(state.status.contains("临时姿势"));
        state.current_mut().unwrap().pose = None;
        state.queue_directory_pick(root.clone(), alpha.clone(), 7, 0);
    }
    write_directory_clip_fixture(&alpha, "外部替换");
    run_until_idle(&mut app);
    {
        let mut state = app.world_mut().resource_mut::<AnimationEditorState>();
        assert_eq!(state.active_clip(), 1, "同路径替换不能把新目录索引应用于旧草稿");
        assert!(Arc::ptr_eq(&snapshot, &state.current().unwrap().document));
        assert!(!state.playing);
        assert!(state.status.contains("外部更新"));
        state.queue_directory_pick(root, alpha, 7, 0);
    }
    app.world_mut().resource_mut::<AssetPreviewWorkspace>().expanded.as_mut().unwrap().id = 8;
    app.update();
    let state = app.world().resource::<AnimationEditorState>();
    assert!(state.directory_pick.is_none(), "同一路径的新标签不能接受旧点击");
    assert_eq!(state.active_clip(), 1);
    assert!(!state.playing);
}

#[test]
fn pose_toolbar_click_switches_tools_without_modifying_animation() {
    let (mut app, _, _) = app_context();
    app.add_systems(Update, control::input);
    let document = app.world().resource::<AnimationEditorState>().document_snapshot().unwrap();
    use super::types::PoseTool;
    for (action, tool) in [
        (AnimationAction::SelectPose, PoseTool::Select),
        (AnimationAction::RotatePose, PoseTool::Rotate),
        (AnimationAction::ScalePose, PoseTool::Scale),
        (AnimationAction::TransformPose, PoseTool::Transform),
        (AnimationAction::MovePose, PoseTool::Move),
    ] {
        let binding = app.world().resource::<AnimationEditorState>().revision;
        let button = app.world_mut().spawn((AnimationButton { action, binding }, EditorButtonClick::triggered())).id();
        app.update();
        let state = app.world().resource::<AnimationEditorState>();
        assert_eq!(state.pose_tool, tool);
        assert!(state.pending.is_none());
        assert!(!state.current().unwrap().dirty());
        assert!(Arc::ptr_eq(&document, &state.document_snapshot().unwrap()));
        app.world_mut().entity_mut(button).despawn();
    }
}

pub(super) fn queue(app: &mut App, action: PendingAction) {
    app.world_mut()
        .resource_mut::<AnimationEditorState>()
        .pending = Some(action);
    run_until_idle(app);
}

#[test]
fn clip_timing_keeps_the_playhead_pose_and_selected_track_through_resize_and_undo() {
    use super::types::Command;
    let (mut app, source, _) = app_context();
    app.add_systems(Update, drive::drive);
    let mut document = test_document();
    let mut track = document.create_pose_tracks(&document.clips[1], &[(1, PoseProperty::Scale)]).unwrap().remove(0);
    track.insert_key(0.0, vec![1.0; 3]).unwrap();
    track.insert_key(2.0, vec![2.0; 3]).unwrap();
    let pose = track.sample(0.75);
    document.clips[1].channels.push(track);
    let mut session = Session::new(document);
    session.select_clip(1);
    session.select_channel_row(1, Some(1));
    session.key = Some(1);
    session.position = 0.75;
    session.window_start = 0.5;
    session.window_span = 0.5;
    {
        let mut state = app.world_mut().resource_mut::<AnimationEditorState>();
        state.sessions.insert(source, session);
        assert!(state.select_current_clip() && state.enter_animation_edit());
    }
    for (action, ratio, cursor) in [
        (PendingAction::Command(Command::ScaleClipDuration { id: 1, duration: 4.0 }), 2., 1),
        (PendingAction::Undo, 1., 0), (PendingAction::Redo, 2., 1),
    ] {
        queue(&mut app, action);
        let session = app.world().resource::<AnimationEditorState>().current().unwrap();
        assert_eq!((session.clip, session.channel, session.key, session.cursor), (1, Some(1), Some(1), cursor));
        assert_eq!((session.window_start, session.window_span, session.position), (0.5 * ratio, 0.5 * ratio, 0.75 * ratio));
        assert_eq!(session.document.clips[1].channels[1].sample(session.position), pose);
        assert!(session.selected.contains(1, 2.0 * ratio));
    }
    queue(&mut app, PendingAction::Command(Command::TrimClip { id: 1, start: 0.5, end: 2.5 }));
    let session = app.world().resource::<AnimationEditorState>().current().unwrap();
    assert_eq!((session.clip, session.position, session.window_start, session.window_span), (2, 0.0, 0.0, 2.0));
    assert_eq!(session.document.clips[2].name, "待机-裁剪");
}

#[test]
fn channel_tree_keeps_all_nodes_and_locates_selected_bone_after_collapse() {
    let document = test_document();
    let mut session = Session::new(document);
    let count = session.document.clips[0].channels.len();
    let nodes = session.document.clips[0].channels.iter().map(|channel| channel.node)
        .collect::<std::collections::HashSet<_>>().len();
    assert_eq!(session.tree_len(), count + nodes);
    let first = session.document.clips[0].channels[0].node;
    let other = session.document.clips[0].channels.iter().find(|channel| channel.node != first).unwrap().node;
    let first_count = session.metadata.channels_by_node[0][&first].len();
    session.toggle_group(first);
    assert_eq!(session.tree_len(), count + nodes - first_count);
    assert!(session.visible_tree_rows().iter().any(|row| matches!(row, ChannelTreeRow::Group { node, .. } if *node == other)));
    session.select_node(first);
    assert_eq!(session.tree_len(), count + nodes);
    assert!(matches!(session.visible_tree_rows().first(), Some(ChannelTreeRow::Group { node, expanded: true }) if *node == first));
    assert!(session.channel.is_some());
}

#[test]
fn unkeyed_skin_joint_can_be_selected_in_channels_and_keyed_at_the_playhead() {
    let mut document = super::data::tests::test_scene(&serde_json::json!({
        "asset": {"version": "2.0"}, "scenes": [{"nodes": [0]}],
        "nodes": [{"name": "模型", "children": [1]}, {"name": "髋", "children": [2]}, {"name": "手"}],
        "skins": [{"joints": [1, 2]}]
    }));
    let mut clip = document.create_clip().unwrap();
    clip.channels.retain(|channel| channel.node == 1);
    document.clips.push(clip);
    let (mut app, source, _) = app_context();
    app.add_systems(Update, drive::drive);
    {
        let mut state = app.world_mut().resource_mut::<AnimationEditorState>();
        let mut session = Session::new(document);
        session.position = 0.5;
        session.select_node(1);
        assert!(!session.metadata.joints.contains(&0), "场景包装节点不是骨骼");
        state.sessions.insert(source, session);
        let session = state.current().unwrap();
        assert!(session.visible_tree_rows().iter().any(|row| matches!(row, ChannelTreeRow::Group {node: 2, ..})));
        assert!(!session.metadata.channels_by_node[session.clip].contains_key(&2));
        super::timeline::choose_row(&mut state, feathrise_editor_ui::animation_timeline::panel::RowId::Group(2), false, false);
    }
    app.update();
    {
        let mut state = app.world_mut().resource_mut::<AnimationEditorState>();
        let session = state.current_mut().unwrap();
        assert_eq!((session.selected_node, session.channel, session.position), (Some(2), None, 0.5));
        assert!(!session.dirty());
        assert!(session.set_pose(2, Transform::from_xyz(1.0, 2.0, 3.0), PoseProperty::Translation));
        control::action(&mut state, AnimationAction::InsertPose);
    }
    run_until_idle(&mut app);
    let session = app.world().resource::<AnimationEditorState>().current().unwrap();
    let indices = &session.metadata.channels_by_node[0][&2];
    assert_eq!(indices.len(), 1);
    let track = &session.document.clips[0].channels[indices[0]];
    assert_eq!(track.path, "translation");
    assert_eq!(track.sample(0.5), [1.0, 2.0, 3.0]);
}

#[test]
fn large_channel_tree_only_projects_visible_slots() {
    let mut document = test_document();
    let original_node = document.nodes[0].clone();
    let original_channel = document.clips[0].channels[0].clone();
    for i in 0..4096 {
        let node = document.nodes.len();
        let mut value = original_node.clone();
        value.name = format!("骨骼{i}");
        document.nodes.push(value);
        let mut channel = original_channel.clone();
        channel.node = node;
        document.clips[0].channels.push(channel);
    }
    let last = document.nodes.len() - 1;
    let mut session = Session::new(document);
    session.select_node(last);
    assert!(session.visible_tree_rows().len() <= CHANNEL_SLOTS);
    assert!(matches!(session.visible_tree_rows().first(), Some(ChannelTreeRow::Group { node, expanded: true }) if *node == last));
    let full = session.tree_len();
    session.toggle_group(last);
    assert_eq!(session.tree_len(), full - 1);
    session.select_node(last);
    assert_eq!(session.tree_len(), full);
}

#[test]
fn undo_from_another_clip_returns_to_the_edited_clip_channel_and_key() {
    let (mut app, alpha, _) = app_context();
    app.add_systems(Update, drive::drive);
    let document = test_document();
    let edit = changed_key(&document, 17.0);
    {
        let mut state = app.world_mut().resource_mut::<AnimationEditorState>();
        let session = state.sessions.get_mut(&alpha).unwrap();
        let mut candidate = document.clone();
        edit.apply(&mut candidate, true).unwrap();
        session.document = Arc::new(candidate);
        session.history.push(edit);
        session.cursor = 1;
        session.clip = 1;
        session.channel = Some(0);
        session.key = None;
        session.page = 99;
    }
    queue(&mut app, PendingAction::Undo);
    let state = app.world().resource::<AnimationEditorState>();
    let session = state.sessions.get(&alpha).unwrap();
    assert_eq!(session.clip, 0);
    assert_eq!(session.channel, Some(0));
    assert_eq!(session.key, Some(0));
    assert_eq!(session.page, 0);
    assert_eq!(session.cursor, 0);
    assert_eq!(
        session.document.clips[0].channels[0],
        document.clips[0].channels[0]
    );
    assert_eq!(
        session.document.clips[1].channels[0],
        document.clips[1].channels[0]
    );
}

#[test]
fn branching_after_undo_does_not_reuse_a_saved_history_position() {
    let (mut app, alpha, _) = app_context();
    app.add_systems(Update, drive::drive);
    let edit = changed_key(&test_document(), 17.0);
    queue(&mut app, PendingAction::Edit(edit));
    {
        let mut state = app.world_mut().resource_mut::<AnimationEditorState>();
        let session = state.sessions.get_mut(&alpha).unwrap();
        session.saved_cursor = Some(session.cursor);
        assert!(!session.dirty());
    }
    queue(&mut app, PendingAction::Undo);
    let edit = changed_key(
        app.world()
            .resource::<AnimationEditorState>()
            .active_document()
            .unwrap(),
        23.0,
    );
    queue(&mut app, PendingAction::Edit(edit));
    let state = app.world().resource::<AnimationEditorState>();
    let session = state.sessions.get(&alpha).unwrap();
    assert_eq!(session.cursor, 1);
    assert_eq!(session.history.len(), 1);
    assert_eq!(
        session.saved_cursor, None,
        "分支历史的相同序号不等于原保存内容"
    );
    assert!(session.dirty());
    assert_eq!(session.document.clips[0].channels[0].keys[0].value[0], 23.0);
}

#[test]
fn source_switch_keeps_inflight_credit_and_late_edit_updates_only_its_original_session() {
    let (mut app, alpha, beta) = app_context();
    app.add_systems(Update, drive::drive);
    // Beta 是已停放的脏草稿，切回时必须保留；本测试不发起真实磁盘刷新。
    app.world_mut()
        .resource_mut::<AnimationEditorState>()
        .sessions
        .get_mut(&beta)
        .unwrap()
        .saved_cursor = None;
    let document = test_document();
    let edit = changed_key(&document, 31.0);
    let mut candidate = document.clone();
    let key = edit.apply(&mut candidate, true).unwrap();
    let metadata = Metadata::new(&candidate);
    let (sender, receiver) = std::sync::mpsc::channel();
    app.world_mut().resource_mut::<AnimationEditorState>().work = Some(Work {
        path: alpha.clone(),
        generation: None,
        task: IoTaskPool::get()
            .spawn(async move { receiver.recv().expect("测试发送真实完成结果") }),
    });
    app.world_mut()
        .resource_mut::<AssetPreviewState>()
        .selected_path = Some("animation-regression-beta.glb".into());
    app.world_mut()
        .resource_mut::<AnimationHost>()
        .selected_asset = Some("animation-regression-beta.glb".into());
    app.update();
    {
        let state = app.world().resource::<AnimationEditorState>();
        assert_eq!(state.active.as_ref(), Some(&beta));
        assert_eq!(
            state.work.as_ref().unwrap().path,
            alpha,
            "换源不得提前释放旧任务槽"
        );
        assert_eq!(state.sessions.get(&beta).unwrap().cursor, 0);
    }
    sender
        .send(TaskResult::Edit {
            document: Ok((candidate, Some(metadata))),
            action: PendingAction::Edit(edit),
            key,
            target: (0, 0),
            selection: None,
            feedback: None,
        })
        .unwrap_or_else(|_| panic!("单槽后台接收者应仍存活"));
    run_until_idle(&mut app);
    let state = app.world().resource::<AnimationEditorState>();
    assert_eq!(state.active.as_ref(), Some(&beta));
    assert_eq!(
        state.sessions.get(&alpha).unwrap().document.clips[0].channels[0].keys[0].value[0],
        31.0
    );
    assert_eq!(state.sessions.get(&alpha).unwrap().cursor, 1);
    assert_eq!(
        state.sessions.get(&beta).unwrap().document.clips[0].channels[0],
        document.clips[0].channels[0]
    );
    assert_eq!(state.sessions.get(&beta).unwrap().cursor, 0);
    assert!(
        !state.status.contains("草稿已更新"),
        "后台原文件的回执不得冒充当前文件的回执"
    );
}

#[test]
fn failed_save_preserves_the_exact_draft_history_and_savepoint() {
    let (mut app, alpha, _) = app_context();
    app.add_systems(Update, drive::drive);
    queue(
        &mut app,
        PendingAction::Edit(changed_key(&test_document(), 41.0)),
    );
    let snapshot = app
        .world()
        .resource::<AnimationEditorState>()
        .document_snapshot()
        .unwrap();
    app.world_mut().resource_mut::<AnimationEditorState>().work = Some(Work {
        path: alpha.clone(),
        generation: None,
        task: IoTaskPool::get()
            .spawn(async { TaskResult::Save { result: Err("磁盘动画文件已被外部修改".into()), entered_save: true, write: super::data::GlbWrite::Conflict, origin: None } }),
    });
    run_until_idle(&mut app);
    let state = app.world().resource::<AnimationEditorState>();
    let session = state.sessions.get(&alpha).unwrap();
    assert!(Arc::ptr_eq(&snapshot, &session.document));
    assert_eq!(session.cursor, 1);
    assert_eq!(session.saved_cursor, Some(0));
    assert!(session.dirty());
    assert!(state.status.contains("保存失败"));
    assert!(state.status.contains("外部修改"));
}

#[test]
fn hot_reloaded_node_indices_reject_a_captured_old_paste_command() {
    use super::editing::{self, Command};
    use super::types::KeySelection;

    let (mut app, alpha, _) = app_context();
    app.add_systems(Update, drive::drive);
    app.world_mut()
        .resource_mut::<AnimationEditorState>()
        .sessions
        .insert(alpha.clone(), Session::new(super::data::tests::clipboard_document(false)));
    queue(
        &mut app,
        PendingAction::Command(Command::Copy {
            clip: 0,
            selection: KeySelection::single(0, 0.0),
            source: alpha.clone(),
        }),
    );
    let clipboard = app
        .world()
        .resource::<AnimationEditorState>()
        .clipboard
        .clone()
        .expect("正式后台复制应发布剪贴板");
    let replacement = super::data::tests::clipboard_document(true);
    app.world_mut().resource_mut::<AnimationEditorState>().work = Some(Work {
        path: alpha.clone(),
        generation: None,
        task: IoTaskPool::get()
            .spawn(async move { TaskResult::Load(Ok(Session::new(replacement))) }),
    });
    run_until_idle(&mut app);
    let reloaded = app
        .world()
        .resource::<AnimationEditorState>()
        .document_snapshot()
        .unwrap();
    assert!(editing::build(
        &reloaded,
        Command::Paste {
            clip: 0,
            at: 5.0,
            source: alpha.clone(),
            clipboard: clipboard.clone(),
        },
    )
    .is_err());
    {
        let mut state = app.world_mut().resource_mut::<AnimationEditorState>();
        assert!(!state.editable(), "来源重新解析后应重新确认动画编辑");
        assert!(state.select_current_clip() && state.enter_animation_edit());
    }
    // 故意保留并提交换代前已捕获的命令，证明后台入口的保护不依赖清空UI剪贴板。
    queue(
        &mut app,
        PendingAction::Command(Command::Paste {
            clip: 0,
            at: 5.0,
            source: alpha.clone(),
            clipboard: clipboard.clone(),
        }),
    );
    {
        let state = app.world().resource::<AnimationEditorState>();
        let session = state.sessions.get(&alpha).unwrap();
        assert!(Arc::ptr_eq(&reloaded, &session.document));
        assert!(Arc::ptr_eq(&clipboard, state.clipboard.as_ref().unwrap()));
        assert_eq!(session.cursor, 0);
        assert_eq!(session.saved_cursor, Some(0));
        assert!(!session.dirty());
        assert!(state.status.contains("重新复制"));
    }
    queue(
        &mut app,
        PendingAction::Command(Command::Copy {
            clip: 0,
            selection: KeySelection::single(0, 0.0),
            source: alpha.clone(),
        }),
    );
    let clipboard = app
        .world()
        .resource::<AnimationEditorState>()
        .clipboard
        .clone()
        .unwrap();
    queue(
        &mut app,
        PendingAction::Command(Command::Paste {
            clip: 1,
            at: 5.0,
            source: alpha.clone(),
            clipboard,
        }),
    );
    let state = app.world().resource::<AnimationEditorState>();
    let session = state.sessions.get(&alpha).unwrap();
    assert_eq!(session.cursor, 1, "重新复制后仍允许同源跨动作粘贴");
    assert_eq!(session.document.clips[1].channels[0].keys.last().unwrap().time, 5.0);
    assert_eq!(session.document.clips[1].channels[0].node_name, "骨架");
}

#[test]
fn ordinary_static_models_have_no_animation_panel() {
    let (mut app, alpha, _) = app_context();
    let mut document = test_document();
    document.clips.clear();
    {
        let mut state = app.world_mut().resource_mut::<AnimationEditorState>();
        state.return_to_animation_preview();
        state.sessions.insert(alpha, Session::new(document));
    }
    let state = app.world().resource::<AnimationEditorState>();
    let view = state.view();
    assert!(!state.visible(), "普通静态模型也不应生成动画骨架覆盖");
    assert!(!view.visible);
    assert_eq!(view.clip_count, 0);
    assert!(state.current().unwrap().visible_tree_rows().is_empty());
}

#[test]
fn readonly_documents_reject_real_numeric_commits_and_edit_buttons() {
    let (mut app, alpha, _) = app_context();
    app.add_systems(Update, control::input);
    let revision;
    {
        let mut state = app.world_mut().resource_mut::<AnimationEditorState>();
        let session = state.sessions.get_mut(&alpha).unwrap();
        let mut document = (*session.document).clone();
        document.read_only = true;
        session.document = Arc::new(document);
        session.key = Some(0);
        revision = state.revision;
    }
    let field = app
        .world_mut()
        .spawn(AnimationNumericInput {
            field: AnimationNumericField::Frame,
            binding: revision,
        })
        .id();
    app.world_mut().write_message(NumericInputCommitted {
        entity: field,
        value: NumericValue::F32(99.0),
        outcome: NumericInputCommitOutcome::Accepted,
        source: NumericInputCommitSource::Text,
        changed: true,
        edited: true,
    });
    app.world_mut().spawn((
        AnimationButton {
            action: AnimationAction::DeleteKey,
            binding: revision,
        },
        EditorButtonClick::triggered(),
    ));
    app.update();
    let state = app.world().resource::<AnimationEditorState>();
    assert!(
        state.pending.is_none(),
        "只读必须在业务输入层拒绝，不能只依赖灰色表现"
    );
    assert!(!state.busy());
    assert!(!state.current().unwrap().dirty());
    assert_eq!(
        state.current().unwrap().document.clips[0].channels[0].keys[0].value[0],
        0.0
    );
}

fn assert_new_source_generation_survives_older_result(completed: TaskResult) {
    let (mut app, alpha, _) = app_context();
    app.add_systems(Update, drive::drive);
    let snapshot = app
        .world()
        .resource::<AnimationEditorState>()
        .document_snapshot()
        .unwrap();
    app.world_mut().resource_mut::<AssetPreviewState>().model =
        Some(AssetPreviewModelSession::new(2, Handle::default()));
    let task = IoTaskPool::get().spawn(async move { completed });
    let deadline = Instant::now() + Duration::from_secs(5);
    while !task.is_finished() {
        assert!(Instant::now() < deadline, "旧来源任务须在测试期限内完成");
        std::thread::yield_now();
    }
    {
        let mut state = app.world_mut().resource_mut::<AnimationEditorState>();
        state.model_generation = Some((alpha.clone(), 1));
        state.work = Some(Work {
            path: alpha.clone(),
            generation: Some(1),
            task,
        });
    }
    // 本帧先收到同源 gen2，再消费已完成的 gen1 结果；这是实际事件顺序中的竞态窗口。
    app.update();
    let state = app.world().resource::<AnimationEditorState>();
    let session = state.sessions.get(&alpha).unwrap();
    assert!(session.source_changed, "旧结果不得清除第二次热更新标记");
    assert!(
        Arc::ptr_eq(&snapshot, &session.document),
        "迟到读取不得替换新代校验中的旧有效作者版本"
    );
    let work = state.work.as_ref().expect("新代校验应沿同一任务槽继续");
    assert_eq!(work.path, alpha);
    assert_eq!(work.generation, Some(2));
    assert!(state.failed.is_none(), "旧错误不能阻止新来源再次校验");
}

#[test]
fn newer_hot_reload_survives_a_late_unchanged_result() {
    assert_new_source_generation_survives_older_result(TaskResult::Unchanged);
}

#[test]
fn structure_edit_rechecks_frozen_document_before_queue_and_adoption() {
    use feathrise_editor_animation_model::media::ExpandedAssetPreview;
    use feathrise_editor_core::PresetWorkspaceTab;

    let (mut app, path, _) = app_context();
    let old = app.world().resource::<AnimationEditorState>().current().unwrap().document.clone();
    let current = Arc::new((*old).clone());
    {
        let mut state = app.world_mut().resource_mut::<AnimationEditorState>();
        state.current_mut().unwrap().document = current.clone();
        assert!(state.queue_structure_edit_from(&path, &old, |_| Ok(())).is_err());
        assert!(!state.busy());
        state.model_generation = Some((path.clone(), 1));
    }
    app.world_mut().resource_mut::<AnimationHost>().tab = PresetWorkspaceTab::AssetPreview;
    app.world_mut().resource_mut::<AssetPreviewWorkspace>().expanded = Some(ExpandedAssetPreview {
        id: 1, path: "animation-regression-alpha.glb".into(), return_tab: PresetWorkspaceTab::Scene,
        view: default(), image: default(), framed: false, target: default(),
        audio_position: 0.0,
    });
    app.world_mut().resource_mut::<AssetPreviewState>().model = Some(AssetPreviewModelSession::new(1, Handle::default()));

    // 模拟事务启动后当前草稿被其他合法操作替换，再送达已经完成的旧结果。
    let after = Arc::new((*old).clone());
    let result = TaskResult::Edit {
        document: Ok(((*after).clone(), None)),
        action: PendingAction::Edit(Edit::Structure { before: old, after, origin: StructureOrigin::General }),
        key: None, target: (0, 0), selection: None, feedback: None,
    };
    let task = IoTaskPool::get().spawn(async move { result });
    let deadline = Instant::now() + Duration::from_secs(5);
    while !task.is_finished() { assert!(Instant::now() < deadline); std::thread::yield_now(); }
    app.world_mut().resource_mut::<AnimationEditorState>().work = Some(Work {
        path: path.clone(), generation: Some(1), task,
    });
    app.add_systems(Update, drive::drive);
    app.update();
    let state = app.world().resource::<AnimationEditorState>();
    let session = state.sessions.get(&path).unwrap();
    assert!(Arc::ptr_eq(&session.document, &current));
    assert_eq!(session.cursor, 0);
    assert!(state.status.contains("草稿已变化"));
}

#[test]
fn model_structure_result_requires_the_same_weight_canvas_and_document() {
    use feathrise_editor_animation_model::media::ExpandedAssetPreview;
    use feathrise_editor_core::PresetWorkspaceTab;

    for change in ["none", "mounted", "remounted", "root", "tab", "generation", "document", "sidebar"] {
        let (mut app, path, _) = app_context();
        let root = Entity::from_raw_u32(1).unwrap();
        let owner = ModelEditOwner { tab: 7, root, generation: 1 };
        {
            let mut host = app.world_mut().resource_mut::<AnimationHost>();
            host.tab = PresetWorkspaceTab::AssetPreview;
            host.weights_own_viewport = true;
        }
        app.world_mut().resource_mut::<AssetPreviewWorkspace>().expanded = Some(ExpandedAssetPreview {
            id: owner.tab, path: "animation-regression-alpha.glb".into(), return_tab: PresetWorkspaceTab::Scene,
            view: default(), image: default(), framed: false, target: default(),
            audio_position: 0.0,
        });
        if matches!(change, "mounted" | "remounted") {
            app.world_mut().resource_mut::<AnimationHost>().tab = PresetWorkspaceTab::Scene;
            let mut media = app.world_mut().resource_mut::<AssetPreviewWorkspace>();
            media.expanded.as_mut().unwrap().id = 2; // 停放的同源文件不能冒领场景工具的回执。
            media.scene_animation = Some(feathrise_editor_animation_model::media::SceneAnimationTarget {
                id: owner.tab, scene: default(), asset_root: path.parent().unwrap().into(), path: "animation-regression-alpha.glb".into(),
                instance: "one".into(), index: 0, root, world: Mat4::IDENTITY, layer: 0, model_tool: true,
            });
            app.world_mut().resource_mut::<AssetPreviewState>().selected_tab = Some(owner.tab);
        }
        {
            let mut preview = app.world_mut().resource_mut::<AssetPreviewState>();
            preview.content = AssetPreviewContent::Model { handle: default(), root, phase: AssetPreviewPhase::Ready };
            preview.model = Some(AssetPreviewModelSession::new(owner.generation, default()));
        }
        let before = {
            let mut state = app.world_mut().resource_mut::<AnimationEditorState>();
            state.model_generation = Some((path.clone(), owner.generation));
            let before = state.sessions[&path].document.clone();
            state.queue_model_structure_edit_from(&path, &before, owner,
                |structure| structure.rename_node(0, "蒙皮历史测试")).unwrap();
            before
        };
        let deadline = Instant::now() + Duration::from_secs(5);
        while !app.world().resource::<AnimationEditorState>().work.as_ref().unwrap().task.is_finished() {
            assert!(Instant::now() < deadline);
            std::thread::yield_now();
        }
        match change {
            "root" => app.world_mut().resource_mut::<AssetPreviewState>().content = AssetPreviewContent::Model {
                handle: default(), root: Entity::PLACEHOLDER, phase: AssetPreviewPhase::Ready },
            "tab" => app.world_mut().resource_mut::<AssetPreviewWorkspace>().expanded.as_mut().unwrap().id += 1,
            "remounted" => app.world_mut().resource_mut::<AssetPreviewWorkspace>().scene_animation.as_mut().unwrap().id += 1,
            "generation" => app.world_mut().resource_mut::<AssetPreviewState>().model.as_mut().unwrap().generation += 1,
            "document" => app.world_mut().resource_mut::<AnimationEditorState>().sessions.get_mut(&path).unwrap().document = Arc::new((*before).clone()),
            "sidebar" => app.world_mut().resource_mut::<AnimationHost>().weights_own_viewport = false,
            _ => {}
        }
        app.add_systems(Update, drive::drive);
        app.update();
        let state = app.world().resource::<AnimationEditorState>();
        let session = &state.sessions[&path];
        if matches!(change, "none" | "mounted") {
            assert_eq!(session.cursor, 1);
            assert_eq!(session.document.nodes[0].name, "蒙皮历史测试");
        } else {
            assert_eq!(session.cursor, 0, "{change}");
            assert_ne!(session.document.nodes[0].name, "蒙皮历史测试", "{change}");
        }
    }
}

#[test]
fn confirmed_weight_result_survives_sidebar_change_only_for_the_same_model() {
    use feathrise_editor_animation_model::media::ExpandedAssetPreview;
    use feathrise_editor_core::PresetWorkspaceTab;

    for change in ["none", "root", "tab", "generation", "document", "geometry"] {
        let (mut app, path, _) = app_context();
        let root = Entity::from_raw_u32(1).unwrap();
        let owner = ModelEditOwner { tab: 7, root, generation: 1 };
        {
            let mut host = app.world_mut().resource_mut::<AnimationHost>();
            host.tab = PresetWorkspaceTab::AssetPreview;
            host.weights_own_viewport = true;
        }
        app.world_mut().resource_mut::<AssetPreviewWorkspace>().expanded = Some(ExpandedAssetPreview {
            id: owner.tab, path: "animation-regression-alpha.glb".into(), return_tab: PresetWorkspaceTab::Scene,
            view: default(), image: default(), framed: false, target: default(),
            audio_position: 0.0,
        });
        {
            let mut preview = app.world_mut().resource_mut::<AssetPreviewState>();
            preview.content = AssetPreviewContent::Model { handle: default(), root, phase: AssetPreviewPhase::Ready };
            preview.model = Some(AssetPreviewModelSession::new(owner.generation, default()));
        }
        let before = {
            let mut state = app.world_mut().resource_mut::<AnimationEditorState>();
            state.model_generation = Some((path.clone(), owner.generation));
            let before = state.sessions[&path].document.clone();
            // 使用真实的权重结构事务；普通结构事务仍由上一项回归验证侧栏门禁。
            state.queue_model_weight_edit_from(&path, &before, owner, None,
                |structure| structure.rename_node(0, "隐藏后的权重事务")).unwrap();
            before
        };
        let deadline = Instant::now() + Duration::from_secs(5);
        while !app.world().resource::<AnimationEditorState>().work.as_ref().unwrap().task.is_finished() {
            assert!(Instant::now() < deadline);
            std::thread::yield_now();
        }
        app.world_mut().resource_mut::<AnimationHost>().weights_own_viewport = false;
        match change {
            "root" => app.world_mut().resource_mut::<AssetPreviewState>().content = AssetPreviewContent::Model {
                handle: default(), root: Entity::PLACEHOLDER, phase: AssetPreviewPhase::Ready },
            "tab" => app.world_mut().resource_mut::<AssetPreviewWorkspace>().expanded.as_mut().unwrap().id += 1,
            "generation" => app.world_mut().resource_mut::<AssetPreviewState>().model.as_mut().unwrap().generation += 1,
            "document" => app.world_mut().resource_mut::<AnimationEditorState>().sessions.get_mut(&path).unwrap().document = Arc::new((*before).clone()),
            "geometry" => app.world_mut().resource_mut::<AnimationHost>().geometry_owns_viewport = true,
            _ => {}
        }
        app.add_systems(Update, drive::drive);
        app.update();
        let state = app.world().resource::<AnimationEditorState>();
        let session = &state.sessions[&path];
        if change == "none" {
            assert_eq!(session.cursor, 1);
            assert_eq!(session.document.nodes[0].name, "隐藏后的权重事务");
            assert!(matches!(&session.history[0], Edit::Structure { origin: StructureOrigin::Weights, .. }));
        } else {
            assert_eq!(session.cursor, 0, "{change}");
            assert_ne!(session.document.nodes[0].name, "隐藏后的权重事务", "{change}");
        }
    }
}

#[test]
fn weight_history_rejects_a_changed_pose_binding_or_displayed_document() {
    use feathrise_editor_animation_model::{
        media::{AssetPreviewModelBounds, DisplayedModelDocument, ExpandedAssetPreview},
        preview::{Pose, PreviewRuntime, WeightPoseTicket},
        types::{BindingIdentity, BindingTarget, ModelBank, SkeletonMapping},
    };
    use feathrise_editor_core::PresetWorkspaceTab;

    for change in ["none", "frame", "binding", "scene", "display"] {
        let (mut app, path, _) = app_context();
        let root = Entity::from_raw_u32(1).unwrap();
        let pose_root = Entity::from_raw_u32(2).unwrap();
        let owner = ModelEditOwner { tab: 7, root, generation: 1 };
        {
            let mut host = app.world_mut().resource_mut::<AnimationHost>();
            host.tab = PresetWorkspaceTab::AssetPreview;
            host.weights_own_viewport = false;
        }
        app.world_mut().resource_mut::<AssetPreviewWorkspace>().expanded = Some(ExpandedAssetPreview {
            id: owner.tab, path: "animation-regression-alpha.glb".into(), return_tab: PresetWorkspaceTab::Scene,
            view: default(), image: default(), framed: false, target: default(),
            audio_position: 0.0,
        });
        let (source, frame, pose, revision, request) = {
            let mut state = app.world_mut().resource_mut::<AnimationEditorState>();
            state.model_generation = Some((path.clone(), owner.generation));
            state.embedded_motion = true;
            let session = &state.sessions[&path];
            let source = session.document.clone();
            let pose = Arc::new(Pose { document: Arc::downgrade(&source), clip: session.clip,
                draft: session.pose.clone(), time: session.position, local: Vec::new(), materials: Default::default(), morph_weights: default(),
                model_local: None, world: Vec::new(), rig: Default::default(), model_world: None, skeleton: Arc::from([]),
                bounds: AssetPreviewModelBounds { minimum: Vec3::ZERO, maximum: Vec3::ONE } });
            (source, state.weight_frame(session.position).unwrap(), pose, state.source_revision(), state.model_binding_revision)
        };
        {
            let mut preview = app.world_mut().resource_mut::<AssetPreviewState>();
            preview.content = AssetPreviewContent::Model { handle: default(), root, phase: AssetPreviewPhase::Ready };
            let mut model = AssetPreviewModelSession::new(owner.generation, default());
            model.scene_ready = true;
            preview.model = Some(model);
            preview.render_visible = true;
            preview.displayed_document = Some(DisplayedModelDocument { document: source.clone(), root,
                generation: owner.generation, gltf: default(), scene: default(), valid: true, complete_root: true });
        }
        let identity = BindingIdentity { source: path.clone(), revision, request,
            model: "animation-regression-alpha.glb".into(), retarget: false, target: None,
            embedded_generation: Some(owner.generation) };
        let binding = BindingState { identity: Some(identity.clone()), active: true, handle: Some(default()),
            mapping: Some(SkeletonMapping { names: default(), retarget: None, embedded_nodes: default() }),
            banks: [ModelBank { root: Some(pose_root), scanned: true, ..default() },
                ModelBank { scanned: true, ..default() }], ..default() };
        let runtime = PreviewRuntime { published_pose: Some(pose.clone()), in_place_hidden_scene: Some(root),
            binding_revision: binding.revision, ..default() };
        let ticket = WeightPoseTicket { frame, root: pose_root, pose: Arc::downgrade(&pose),
            model: identity.model.clone(), binding: identity, scene: binding.handle.clone().unwrap() };
        assert!(ticket.current(app.world().resource::<AnimationEditorState>(), &runtime, &binding));
        app.insert_resource(runtime).insert_resource(binding);
        app.world_mut().resource_mut::<AnimationEditorState>().queue_model_weight_edit_from(
            &path, &source, owner, Some(ticket), |structure| structure.rename_node(0, "姿态笔画事务")).unwrap();
        let deadline = Instant::now() + Duration::from_secs(5);
        while !app.world().resource::<AnimationEditorState>().work.as_ref().unwrap().task.is_finished() {
            assert!(Instant::now() < deadline);
            std::thread::yield_now();
        }
        match change {
            "frame" => app.world_mut().resource_mut::<AnimationEditorState>().seek(frame.time + 0.25),
            "binding" => app.world_mut().resource_mut::<BindingState>().identity.as_mut().unwrap().target =
                Some(BindingTarget { root, generation: owner.generation, scene: default(), document: Arc::downgrade(&source) }),
            "scene" => app.world_mut().resource_mut::<BindingState>().handle = None,
            "display" => app.world_mut().resource_mut::<AssetPreviewState>().displayed_document.as_mut().unwrap().document = Arc::new((*source).clone()),
            _ => {}
        }
        app.add_systems(Update, drive::drive);
        app.update();
        let state = app.world().resource::<AnimationEditorState>();
        let session = &state.sessions[&path];
        if change == "none" {
            assert_eq!(session.cursor, 1);
            assert_eq!(session.document.nodes[0].name, "姿态笔画事务");
        } else {
            assert_eq!(session.cursor, 0, "{change}");
            assert_ne!(session.document.nodes[0].name, "姿态笔画事务", "{change}");
        }
    }
}

#[test]
fn mounted_morph_uses_the_source_history_and_saves_without_a_file_tab() {
    use feathrise_editor_animation_model::media::SceneAnimationTarget;
    use feathrise_editor_core::PresetWorkspaceTab;
    let folder = super::data::tests::TemporaryDirectory::new();
    let root = folder.0.canonicalize().unwrap();
    let path = root.join("rig.glb");
    std::fs::copy(PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/animation_preview/skinned_rig.glb"), &path).unwrap();
    let (mut app, _, _) = app_context();
    let entity = Entity::from_raw_u32(1).unwrap();
    app.insert_resource(AnimationHost { tab: PresetWorkspaceTab::Scene, asset_root: root.clone(), open: true,
        geometry_owns_viewport: true, ..default() })
        .insert_resource(AssetPreviewWorkspace { scene_animation: Some(SceneAnimationTarget {
            id: 7, scene: default(), asset_root: root, path: "rig.glb".into(), instance: "one".into(),
            index: 0, root: entity, world: Mat4::IDENTITY, layer: 0, model_tool: true,
        }), ..default() })
        .insert_resource(AssetPreviewState {
            selected_tab: Some(7), selected_path: Some("rig.glb".into()), scene_animation_tab: Some(7), scene_tool_layer: Some(0),
            content: AssetPreviewContent::Model { handle: default(), root: entity, phase: AssetPreviewPhase::Ready },
            model: Some(AssetPreviewModelSession::new(1, default())), ..default()
        }).add_systems(Update, drive::drive);
    let mut state = AnimationEditorState { active: Some(path.clone()), model_generation: Some((path.clone(), 1)), ..default() };
    let session = Session::new(AnimationDocument::load(&path).unwrap());
    let source = session.document.clone();
    state.sessions.insert(path.clone(), session);
    state.queue_structure_edit_if_changed(&path, &source, |structure| {
        structure.append_position_morph(5, 0, &[0], Vec3::Y * 0.05)?;
        Ok(true)
    }).unwrap();
    app.insert_resource(state);
    run_until_idle(&mut app);
    assert_eq!(app.world().resource::<AnimationEditorState>().sessions[&path].cursor, 1);
    assert!(AnimationDocument::load(&path).unwrap().morph_target_names(5).is_none());
    for (action, index) in [(PendingAction::Undo, 0), (PendingAction::Redo, 1), (PendingAction::Save, 1)] {
        app.world_mut().resource_mut::<AnimationEditorState>().pending = Some(action);
        run_until_idle(&mut app);
        assert_eq!(app.world().resource::<AnimationEditorState>().sessions[&path].cursor, index);
    }
    let saved = AnimationDocument::load(&path).unwrap();
    assert_eq!(saved.morph_target_names(5).unwrap().len(), 1);
    assert_eq!(saved.clips.len(), source.clips.len());
    assert!(!app.world().resource::<AnimationEditorState>().sessions[&path].dirty());
}

#[test]
fn model_edit_uses_the_same_undo_redo_and_save_history() {
    use feathrise_editor_animation_model::media::ExpandedAssetPreview;
    use feathrise_editor_core::PresetWorkspaceTab;
    use super::data::tests::{TemporaryDirectory, write_directory_clip_fixture};

    let folder = TemporaryDirectory::new();
    let root = folder.0.canonicalize().unwrap();
    let path = root.join("skin.glb");
    write_directory_clip_fixture(&path, "动作");
    let original = AnimationDocument::load(&path).unwrap();
    let original_name = original.nodes[0].name.clone();
    let (mut app, _, _) = app_context();
    app.add_systems(Update, drive::drive);
    let owner = ModelEditOwner { tab: 9, root: Entity::from_raw_u32(1).unwrap(), generation: 1 };
    {
        let mut host = app.world_mut().resource_mut::<AnimationHost>();
        host.tab = PresetWorkspaceTab::AssetPreview;
        host.asset_root = root;
        host.selected_asset = Some("skin.glb".into());
        host.weights_own_viewport = true;
    }
    app.world_mut().resource_mut::<AssetPreviewWorkspace>().expanded = Some(ExpandedAssetPreview {
        id: owner.tab, path: "skin.glb".into(), return_tab: PresetWorkspaceTab::Scene,
        view: default(), image: default(), framed: false, target: default(),
        audio_position: 0.0,
    });
    {
        let mut preview = app.world_mut().resource_mut::<AssetPreviewState>();
        preview.selected_path = Some("skin.glb".into());
        preview.content = AssetPreviewContent::Model { handle: default(), root: owner.root, phase: AssetPreviewPhase::Ready };
        preview.model = Some(AssetPreviewModelSession::new(owner.generation, default()));
    }
    {
        let mut state = app.world_mut().resource_mut::<AnimationEditorState>();
        state.active = Some(path.clone());
        state.model_generation = Some((path.clone(), owner.generation));
        state.sessions.insert(path.clone(), Session::new(original));
        let source = state.sessions[&path].document.clone();
        state.queue_model_structure_edit_from(&path, &source, owner,
            |structure| structure.rename_node(0, "调权后的模型")).unwrap();
    }
    run_until_idle(&mut app);
    for (action, expected, cursor) in [
        (ModelDocumentAction::Undo, original_name.as_str(), 0),
        (ModelDocumentAction::Redo, "调权后的模型", 1),
        (ModelDocumentAction::Save, "调权后的模型", 1),
    ] {
        {
            let mut state = app.world_mut().resource_mut::<AnimationEditorState>();
            let source = state.sessions[&path].document.clone();
            state.queue_model_document_action(&path, &source, owner, action).unwrap();
        }
        run_until_idle(&mut app);
        let state = app.world().resource::<AnimationEditorState>();
        let model = &state.sessions[&path];
        assert_eq!(model.cursor, cursor);
        assert_eq!(model.document.nodes[0].name, expected);
    }
    let state = app.world().resource::<AnimationEditorState>();
    assert!(state.project_save_receipt.as_ref().is_some_and(|(saved, result)| saved == &path && result.is_ok()));
    assert!(!state.sessions[&path].dirty());
    assert_eq!(AnimationDocument::load(&path).unwrap().nodes[0].name, "调权后的模型");
}

#[test]
fn a_model_asset_notification_during_material_undo_keeps_the_document_transaction() {
    use feathrise_editor_animation_model::{data::MaterialSlot,media::ExpandedAssetPreview};
    use feathrise_editor_core::PresetWorkspaceTab;
    let (mut app, path, _) = app_context();
    app.add_systems(Update,drive::drive);
    let slot = MaterialSlot { node:0,primitive:0 };
    let mut doc = super::data::tests::test_scene(&serde_json::json!({
        "asset":{"version":"2.0"},"nodes":[{"mesh":0}],"meshes":[{"primitives":[{"attributes":{},"material":0}]}],"materials":[{},{}]
    }));
    let edit = Edit::MaterialSlot(doc.plan_material(slot,1).unwrap());
    edit.apply(&mut doc,true).unwrap();
    let mut candidate = doc.clone();
    edit.apply(&mut candidate,false).unwrap();
    let mut session = Session::new(doc);
    session.history.push(edit);
    session.cursor=1;
    let completed=TaskResult::Edit { document:Ok((candidate,None)),action:PendingAction::Undo,key:None,target:(0,0),selection:None,feedback:None };
    let task=IoTaskPool::get().spawn(async move {completed});
    let deadline=Instant::now()+Duration::from_secs(5);
    while !task.is_finished() {assert!(Instant::now()<deadline); std::thread::yield_now();}
    {
        let mut state=app.world_mut().resource_mut::<AnimationEditorState>();
        state.sessions.insert(path.clone(),session);
        state.model_generation=Some((path.clone(),1));
        state.work=Some(Work {path,generation:Some(1),task});
    }
    app.world_mut().resource_mut::<AnimationHost>().tab=PresetWorkspaceTab::AssetPreview;
    app.world_mut().resource_mut::<AssetPreviewWorkspace>().expanded=Some(ExpandedAssetPreview {
        id:1,path:"animation-regression-alpha.glb".into(),return_tab:PresetWorkspaceTab::Scene,view:default(),image:default(),framed:false,target:default(),audio_position:0.
    });
    app.world_mut().resource_mut::<AssetPreviewState>().model=Some(AssetPreviewModelSession::new(2,Handle::default()));
    app.update();
    let s=app.world().resource::<AnimationEditorState>().current().unwrap();
    assert_eq!(s.cursor,0);
    assert_eq!(s.document.slot_material(slot),Some(Some(0)));
    assert!(s.source_changed); // 已受理的撤销和待执行的磁盘复验分别保留。
}

#[test]
fn dirty_document_checks_model_generations_against_real_disk_bytes() {
    use super::data::tests::{TemporaryDirectory,write_directory_clip_fixture};
    let folder = TemporaryDirectory::new();
    let root = folder.0.canonicalize().unwrap();
    let file = root.join("material.glb");
    write_directory_clip_fixture(&file,"原动作");
    let mut doc = AnimationDocument::load(&file).unwrap();
    let edit = Edit::AppendClip(Arc::new(doc.create_clip().unwrap()));
    edit.apply(&mut doc,true).unwrap();
    let mut session = Session::new(doc);
    session.history.push(edit);
    session.cursor = 1;
    let draft = session.document.clone();
    let (mut app,_,_) = app_context();
    app.add_systems(Update,drive::drive);
    {
        let mut host = app.world_mut().resource_mut::<AnimationHost>();
        host.asset_root = root;
        host.selected_asset = Some("material.glb".into());
    }
    {
        let mut state = app.world_mut().resource_mut::<AnimationEditorState>();
        state.active = Some(file.clone());
        state.model_generation = Some((file.clone(),1));
        state.sessions.insert(file.clone(),session);
    }
    app.world_mut().resource_mut::<AssetPreviewState>().selected_path = Some("material.glb".into());
    for (generation,name,conflict) in [(2,"原动作",false),(3,"外部改名",true),(4,"原动作",false)] {
        write_directory_clip_fixture(&file,name);
        app.world_mut().resource_mut::<AssetPreviewState>().model = Some(AssetPreviewModelSession::new(generation,Handle::default()));
        run_until_idle(&mut app);
        let state = app.world().resource::<AnimationEditorState>();
        let s = state.current().unwrap();
        assert_eq!((s.source_changed,s.external_change_confirmed),(conflict,conflict));
        assert!(Arc::ptr_eq(&draft,&s.document));
        assert!(s.dirty() && s.cursor==1 && s.document.clips.len()==3);
    }
}

#[test]
fn newer_hot_reload_rejects_a_late_loaded_document() {
    let mut old_document = test_document();
    old_document.clips[0].channels[0].keys[0].value[0] = 99.0;
    assert_new_source_generation_survives_older_result(TaskResult::Load(Ok(Session::new(
        old_document,
    ))));
}

#[test]
fn newer_hot_reload_is_not_blocked_by_a_late_load_failure() {
    assert_new_source_generation_survives_older_result(TaskResult::Load(Err(
        "上一代临时读取失败".into()
    )));
}

#[test]
fn retired_documents_wait_for_the_unique_work_slot_and_drop_on_its_worker() {
    let (mut app, alpha, _) = app_context();
    app.add_systems(Update, drive::drive);
    let main_thread = std::thread::current().id();
    let released_on = Arc::new(std::sync::Mutex::new(None));
    let observed = released_on.clone();
    let document = Arc::new(test_document());
    let weak = Arc::downgrade(&document);
    let (sender, receiver) = std::sync::mpsc::channel();
    let revision;
    {
        let mut state = app.world_mut().resource_mut::<AnimationEditorState>();
        state.status = "原作者回执".into();
        revision = state.revision;
        // 测试探针在同一释放任务内持有真正的最后文档 Arc，记录实际析构线程。
        state.retired = Some(Retired::ReleaseProbe(Box::new(move || {
            drop(document);
            *observed.lock().expect("测试线程记录锁") = Some(std::thread::current().id());
        })));
        state.work = Some(Work {
            path: alpha.clone(),
            generation: None,
            task: IoTaskPool::get()
                .spawn(async move { receiver.recv().expect("测试释放原工作槽") }),
        });
    }
    app.update();
    {
        let state = app.world().resource::<AnimationEditorState>();
        assert!(state.retired.is_some(), "原任务完成前不得另开释放任务");
        assert_eq!(state.work.as_ref().unwrap().path, alpha);
        assert!(weak.upgrade().is_some());
        assert!(released_on.lock().unwrap().is_none());
    }
    sender
        .send(TaskResult::Released)
        .unwrap_or_else(|_| panic!("唯一原任务仍存活"));
    run_until_idle(&mut app);
    assert!(weak.upgrade().is_none(), "完整释放任务应归还最后一份旧文档");
    assert_ne!(
        *released_on.lock().unwrap(),
        Some(main_thread),
        "大文档析构不能回到 App::update 主线程"
    );
    let state = app.world().resource::<AnimationEditorState>();
    assert_eq!(state.revision, revision, "释放回执不更换作者绑定或历史身份");
    assert_eq!(state.status, "原作者回执");
    assert!(!state.current().unwrap().dirty());
}

#[test]
fn ordinary_text_focus_blocks_timeline_shortcuts_without_an_ime_guard() {
    use bevy::input_focus::{FocusCause, InputFocus};

    for native in [false, true] {
        for key in [KeyCode::KeyZ, KeyCode::Home] {
            let (mut app, _, _) = app_context();
            app.init_resource::<ButtonInput<KeyCode>>()
                .init_resource::<InputFocus>()
                .init_resource::<EditorTextInputGuard>();
            crate::install_controls(&mut app);
            app.world_mut().spawn((Window { focused: true, ..default() }, bevy::window::PrimaryWindow));
            {
                let mut state = app.world_mut().resource_mut::<AnimationEditorState>();
                let session = state.current_mut().unwrap();
                session.history.push(Edit::Interpolation {
                    clip: 0,
                    channel: 0,
                    before: "STEP".into(),
                    after: "LINEAR".into(),
                });
                session.cursor = 1;
                session.window_start = 0.5;
                session.window_span = 0.25;
            }
            crate::test_support::spawn_timeline_track(&mut app, None, Vec2::ZERO);
            let field = if native {
                app.world_mut().spawn(bevy::text::EditableText::new("Search")).id()
            } else {
                app.world_mut().spawn(EditorTextInput).id()
            };
            app.world_mut().resource_mut::<InputFocus>().set(field, FocusCause::Navigated);
            // 不模拟IME/数值门：普通英文输入仍聚焦，仅移动鼠标到时间轴就必须隔离键盘。
            app.world_mut()
                .resource_mut::<EditorTextInputGuard>()
                .block_shortcuts = false;
            {
                let mut keyboard = app.world_mut().resource_mut::<ButtonInput<KeyCode>>();
                if key == KeyCode::KeyZ {
                    keyboard.press(KeyCode::ControlLeft);
                }
                keyboard.press(key);
            }
            app.update();
            {
                let state = app.world().resource::<AnimationEditorState>();
                assert!(state.pending.is_none(), "普通文字焦点不得发起动画撤销");
                let session = state.current().unwrap();
                assert_eq!(session.cursor, 1);
                assert_eq!(session.window_start, 0.5);
                assert_eq!(session.window_span, 0.25);
                assert!(app.world().resource::<ButtonInput<KeyCode>>().just_pressed(key),
                    "文字控件拥有的按键不能被时间轴消费");
            }
            app.world_mut().resource_mut::<InputFocus>().clear();
            {
                let mut keyboard = app.world_mut().resource_mut::<ButtonInput<KeyCode>>();
                keyboard.reset_all();
                if key == KeyCode::KeyZ {
                    keyboard.press(KeyCode::ControlLeft);
                }
                keyboard.press(key);
            }
            app.update();
            let state = app.world().resource::<AnimationEditorState>();
            if key == KeyCode::KeyZ {
                assert!(matches!(state.pending, Some(PendingAction::Undo)));
            } else {
                assert_eq!(state.current().unwrap().window_start, 0.0);
                assert_eq!(state.current().unwrap().window_span, 2.0);
            }
            assert!(!app.world().resource::<ButtonInput<KeyCode>>().just_pressed(key));
        }
    }
}

/// 真实写盘之后，迟到的模型事件必须在外部动作占用作者会话时仍能完成复验。
#[test]
fn repeated_model_saves_revalidate_during_external_motion_and_preserve_conflicts() {
    use super::data::tests::{TemporaryDirectory, write_directory_clip_fixture};
    use feathrise_editor_animation_model::{
        host::AnimationProjectIdentity,
        media::{AssetPreviewModelTarget, ExpandedAssetPreview},
        request::PreviewRigAnimation,
    };
    use feathrise_editor_core::PresetWorkspaceTab;

    let folder = TemporaryDirectory::new();
    let root = folder.0.canonicalize().unwrap();
    let model = root.join("model.glb");
    let motion = root.join("motion.glb");
    write_directory_clip_fixture(&model, "原模型动作");
    write_directory_clip_fixture(&motion, "外部动作");
    let project = AnimationProjectIdentity { asset_root: root.clone(), context: Some(26) };
    let (mut app, _, _) = app_context();
    app.add_systems(Update, drive::drive);
    {
        let mut host = app.world_mut().resource_mut::<AnimationHost>();
        host.asset_root = root.clone();
        host.project_identity = Some(project.clone());
        host.selected_asset = Some("model.glb".into());
        host.tab = PresetWorkspaceTab::AssetPreview;
    }
    {
        let mut preview = app.world_mut().resource_mut::<AssetPreviewState>();
        preview.selected_path = Some("model.glb".into());
        preview.model = Some(AssetPreviewModelSession::new(1, Handle::default()));
    }
    app.world_mut().resource_mut::<AssetPreviewWorkspace>().expanded = Some(ExpandedAssetPreview {
        id: 1, path: "model.glb".into(), return_tab: PresetWorkspaceTab::Scene,
        view: default(), image: default(), framed: false,
        target: AssetPreviewModelTarget::Scene0, audio_position: 0.,
    });
    {
        let mut state = app.world_mut().resource_mut::<AnimationEditorState>();
        state.active = Some(model.clone());
        state.model_generation = Some((model.clone(), 1));
        state.sessions.insert(model.clone(), Session::new(AnimationDocument::load(&model).unwrap()));
    }

    let rename = |app: &mut App, name: &str| {
        let mut state = app.world_mut().resource_mut::<AnimationEditorState>();
        let session = state.sessions.get_mut(&model).unwrap();
        let clip = &session.document.clips[0];
        let edit = Edit::RenameClip { clip: 0, id: clip.source_index, before: clip.name.clone(), after: name.into() };
        edit.apply(Arc::make_mut(&mut session.document), true).unwrap();
        let cursor = session.cursor;
        session.history.truncate(cursor);
        session.history.push(edit);
        session.cursor += 1;
        assert!(session.dirty());
    };
    let request = PreviewRigAnimation {
        model_path: "model.glb".into(), animation_path: "motion.glb".into(), clip_index: 0,
        host_path: "model.glb".into(), host_generation: 1, host_tab: 1,
        asset_root: root.clone(), recheck_source: true,
    };

    rename(&mut app, "第一次保存");
    drive::launch_save(&mut app.world_mut().resource_mut::<AnimationEditorState>(), &model, Some(&project)).unwrap();
    run_until_idle(&mut app);
    assert_eq!(AnimationDocument::load(&model).unwrap().clips[0].name, "第一次保存");
    super::request::select(&mut app.world_mut().resource_mut::<AnimationEditorState>(), request.clone(), motion.clone());
    run_until_idle(&mut app);
    assert!(app.world().resource::<AnimationEditorState>().rig_preview.as_ref().unwrap().ready);

    // 外部动作已就绪后再次更改并真实保存模型，再模拟源 GLB 的迟到资源事件。
    rename(&mut app, "第二次保存");
    drive::launch_save(&mut app.world_mut().resource_mut::<AnimationEditorState>(), &model, Some(&project)).unwrap();
    run_until_idle(&mut app);
    assert_eq!(AnimationDocument::load(&model).unwrap().clips[0].name, "第二次保存");
    let saved = app.world().resource::<AnimationEditorState>().sessions[&model].document.clone();
    {
        let mut state = app.world_mut().resource_mut::<AnimationEditorState>();
        assert!(state.project_save_receipt.as_ref().is_some_and(|(path, result)| path == &model && result.is_ok()));
        state.sessions.get_mut(&model).unwrap().source_changed = true;
        super::request::select(&mut state, request, motion.clone());
    }
    run_until_idle(&mut app);
    {
        let state = app.world().resource::<AnimationEditorState>();
        assert_eq!(state.author_path(), Some(motion.as_path()));
        assert!(state.rig_preview.as_ref().unwrap().ready);
        assert!(!state.sessions[&model].source_changed);
        assert!(Arc::ptr_eq(&saved, &state.sessions[&model].document), "自己的保存不应替换已核对文档或历史");
    }

    // 真实外部变更：干净模型可重载，脏模型必须保留草稿并报告冲突。
    let before_external = std::fs::read(&model).unwrap();
    write_directory_clip_fixture(&model, "外部更新");
    assert_ne!(std::fs::read(&model).unwrap(), before_external);
    app.world_mut().resource_mut::<AnimationEditorState>().sessions.get_mut(&model).unwrap().source_changed = true;
    run_until_idle(&mut app);
    {
        let state = app.world().resource::<AnimationEditorState>();
        assert!(!state.sessions[&model].source_changed);
        assert_eq!(state.sessions[&model].document.clips[1].name, "外部更新");
        assert!(!Arc::ptr_eq(&saved, &state.sessions[&model].document));
        assert_eq!(state.author_path(), Some(motion.as_path()));
    }
    rename(&mut app, "未保存草稿");
    let draft = app.world().resource::<AnimationEditorState>().sessions[&model].document.clone();
    write_directory_clip_fixture(&model, "另一份外部更新");
    app.world_mut().resource_mut::<AnimationEditorState>().sessions.get_mut(&model).unwrap().source_changed = true;
    run_until_idle(&mut app);
    for _ in 0..3 { app.update(); }
    let state = app.world().resource::<AnimationEditorState>();
    let session = &state.sessions[&model];
    assert!(session.source_changed && session.external_change_confirmed && session.dirty());
    assert!(Arc::ptr_eq(&draft, &session.document));
    assert_eq!(session.document.clips[0].name, "未保存草稿");
    assert!(state.model_status.contains("草稿与历史已保留"));
    assert!(state.work.is_none(), "确认冲突后不得每帧反复读取");
}
