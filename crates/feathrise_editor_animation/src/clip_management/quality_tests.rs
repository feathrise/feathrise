//! 通过动作管理的真实点击和后台检查验证报告定位，使用修复测试的同一份双片段 GLB。
use super::{Action, ClipButton, ClipManagement, ClipMenu, MenuList, input, sync};
use crate::{
    components::{AnimationAction, AnimationButton, QualityAction},
    control, drive, editor_tests::run_until_idle,
    quality::{current, repair, ui},
    resources::AnimationEditorState,
    types::PoseProperty,
};
use bevy::prelude::*;
use feathrise_editor_animation_model::request::GlbTreeSelection;
use feathrise_editor_core::animation_timeline::PlaybackMode;
use feathrise_editor_ui::{EditorButtonClick, localization::EditorLocale};
use std::sync::Arc;

fn state(app: &App) -> &AnimationEditorState { app.world().resource() }

fn inspect(app: &mut App, clip: usize) {
    app.init_resource::<ClipManagement>()
        .init_resource::<GlbTreeSelection>()
        .add_systems(Update, (control::input, input, sync).chain().before(drive::drive));
    {
        let mut state = app.world_mut().resource_mut::<AnimationEditorState>();
        state.current_mut().unwrap().select_clip(clip);
        assert!(state.select_current_clip() && state.enter_animation_edit());
        state.fps = 30;
        state.playback = PlaybackMode::Once;
    }
    let menu = app.world_mut().spawn((ClipMenu, Node::default())).id();
    let list = app.world_mut().spawn((MenuList, Node::default(), ChildOf(menu))).id();
    for action in [Action::Toggle, Action::Quality] {
        let revision = state(app).revision;
        app.world_mut().spawn((ClipButton { action, revision }, EditorButtonClick::triggered(), ChildOf(list)));
        run_until_idle(app);
    }
    assert!(current(state(app)).is_some(), "{}", state(app).status);
}

pub(crate) fn click(app: &mut App, op: QualityAction) {
    press(app, AnimationAction::Quality(op));
}

pub(crate) fn press(app: &mut App, action: AnimationAction) {
    let binding = state(app).revision;
    app.world_mut().spawn((AnimationButton { action, binding }, EditorButtonClick::triggered()));
    run_until_idle(app);
}

#[test]
fn report_locates_subframe_and_previews_without_touching_the_document() {
    use QualityAction::*;
    let (mut app, _directory) = repair::tests::fixture();
    let before = state(&app).document_snapshot().unwrap();
    inspect(&mut app, 1);
    let report = current(state(&app)).unwrap();
    assert_eq!((report.items.len(), report.gait_skipped.len()), (1, 2));
    assert_eq!(state(&app).active_clip(), 1, "仅检查不应跳转");
    let detail = ui::summary(state(&app), EditorLocale::Chinese);
    for expected in ["缩放异常", "手腕", "第 7.23 帧", "异常缩放", "未检查接缝"] {
        assert!(detail.contains(expected), "{detail}");
    }
    app.world_mut().resource_mut::<AnimationEditorState>().fps = 60;
    let detail = ui::summary(state(&app), EditorLocale::English);
    assert!(detail.contains("Frame 14.46") && detail.contains("手腕"), "{detail}");
    click(&mut app, Locate);
    let session = state(&app).current().unwrap();
    assert_eq!((session.clip, session.selected_node, session.position), (0, Some(1), 0.241));
    assert_eq!(session.document.clips[0].channels[session.channel.unwrap()].path, "scale");
    let tree = app.world().resource::<GlbTreeSelection>();
    assert_eq!(tree.pending_node(state(&app).source().unwrap()), Some(1));

    // 同片段已放大到别处时仍需把定位帧滚回视区。没有视口发布回执，不能提前确认。
    app.world_mut().resource_mut::<AnimationEditorState>().current_mut().unwrap().window_start = 1.;
    click(&mut app, Preview);
    let session = state(&app).current().unwrap();
    assert!((session.window_start..=session.window_start + session.window_span).contains(&session.position));
    assert!(repair::active(state(&app)));
    assert!(!ui::enabled(state(&app), Confirm) && !ui::enabled(state(&app), Next));
    click(&mut app, Confirm);
    assert!(repair::active(state(&app)));
    click(&mut app, Cancel);
    assert!(!repair::active(state(&app)));
    click(&mut app, Close);
    assert!(state(&app).quality.is_none());
    assert!(Arc::ptr_eq(&before, &state(&app).document_snapshot().unwrap()));
    assert!(!state(&app).current().unwrap().dirty());
}

#[test]
fn hidden_or_locked_tracks_allow_read_only_location_without_changing_collection_history() {
    use crate::data::BoneCollectionEdit::*;
    use QualityAction::*;
    for (edit, hidden, label) in [
        (SetSolo { index: 0, solo: true }, true, "rig.collection.is_hidden"),
        (Add { index: 0, nodes: Arc::from([1]) }, false, "rig.collection.is_locked"),
    ] {
        let (mut app, _directory) = repair::tests::fixture();
        let path = state(&app).source().unwrap().to_owned();
        let disk = std::fs::read(&path).unwrap();
        app.world_mut().resource_mut::<AnimationEditorState>().queue_structure_edit(&path, move |draft|
            draft.edit_bone_collection(edit).map(drop)).unwrap();
        run_until_idle(&mut app);
        let before = state(&app).document_snapshot().unwrap();
        assert_eq!((before.bone_visible(1), before.bone_locked(1)), (!hidden, !hidden));
        inspect(&mut app, 1);
        let issue = current(state(&app)).unwrap().items[0];
        assert_eq!((issue.node, issue.repair_key), (1, None), "受保护的异常仍须报告");
        for locale in [EditorLocale::Chinese, EditorLocale::English] {
            assert!(ui::summary(state(&app), locale).contains(locale.text(label)));
        }
        // 已禁用的修复按钮即使收到释放，也不能先改变片段、选骨或时间。
        assert!(!ui::enabled(state(&app), Preview));
        click(&mut app, Preview);
        assert_eq!(state(&app).active_clip(), 1);
        click(&mut app, Locate);
        click(&mut app, Preview);
        click(&mut app, Confirm);
        let s = state(&app).current().unwrap();
        assert_eq!((s.clip, s.selected_node, s.position), (0, Some(1), 0.241));
        assert_eq!(app.world().resource::<GlbTreeSelection>().pending_node(&path), Some(1));
        assert_eq!((s.cursor, s.history.len()), (1, 1));
        assert!(s.pose.is_none() && !repair::active(state(&app)) && Arc::ptr_eq(&s.document, &before));
        assert!(repair::repaired_copy(&before, 0, issue.channel.unwrap(), 1,
            &std::sync::atomic::AtomicBool::new(false)).is_err());
        assert_eq!(std::fs::read(path).unwrap(), disk);
    }
}

#[test]
fn skipped_gait_stays_distinct_and_stale_clicks_cannot_discard_a_pose() {
    use QualityAction::*;
    let (mut app, _directory) = repair::tests::fixture();
    inspect(&mut app, 1);
    let binding = state(&app).revision;
    click(&mut app, Next);
    assert!(ui::summary(state(&app), EditorLocale::Chinese).contains("已跳过滑步检查"));
    assert!(!ui::enabled(state(&app), Locate) && !ui::enabled(state(&app), Preview));
    click(&mut app, Previous);
    app.world_mut().spawn((AnimationButton { action: AnimationAction::Quality(Locate), binding }, EditorButtonClick::triggered()));
    app.update();
    assert_eq!(state(&app).active_clip(), 1, "上一份绑定的点击已失效");
    app.world_mut().resource_mut::<AnimationEditorState>().current_mut().unwrap()
        .set_pose(1, Transform::from_scale(Vec3::splat(1.1)), PoseProperty::Scale);
    click(&mut app, Locate);
    click(&mut app, Preview);
    assert_eq!(state(&app).active_clip(), 1);
    assert!(state(&app).current().unwrap().pose.is_some());
    assert!(!repair::active(state(&app)));
}

#[test]
fn unparsed_tracks_are_disclosed_even_when_no_issue_is_locatable() {
    // 侧栏的同一菜单也要收到报告。无效 sampler 被真实解析器保留为警告，不得冒充完整通过。
    let (mut app, path, _) = crate::editor_tests::app_context();
    app.add_systems(Update, drive::drive);
    let doc = crate::data::tests::test_scene(&serde_json::json!({
        "asset": {"version":"2.0"}, "nodes":[{"name":"根"}],
        "animations":[{"name":"缺失采样器", "channels":[
            {"sampler":0, "target":{"node":0, "path":"rotation"}}
        ], "samplers":[]}]
    }));
    assert_eq!(doc.warnings.len(), 1);
    app.world_mut().resource_mut::<AnimationEditorState>().sessions.insert(path, crate::resources::Session::new(doc));
    inspect(&mut app, 0);
    let report = ui::summary(state(&app), EditorLocale::Chinese);
    assert!(report.contains("异常 0 项") && report.contains("源文档有 1 条警告"), "{report}");
    assert!(!ui::enabled(state(&app), QualityAction::Locate));
    assert!(!ui::enabled(state(&app), QualityAction::Preview));
}
