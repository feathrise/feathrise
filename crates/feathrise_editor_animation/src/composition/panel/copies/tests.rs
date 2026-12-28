//! 原属性按钮、内容树主键、文档工作槽与历史的回归。只暂停领取阶段，任务仍运行真实计算与 IO。

use super::*;
use crate::{
    data::{ContentItem, tests::{TemporaryDirectory, test_scene, write_directory_clip_fixture}},
    editor_tests::{app_context, run_until_idle},
    resources::{Edit, Session},
};
use feathrise_editor_animation_model::{media::ExpandedAssetPreview, request::{GlbTreeAction, GlbTreeProperties}};
use feathrise_editor_core::PresetWorkspaceTab;
use std::{fs, time::{Duration, Instant}};

#[derive(Resource, Default)]
struct HoldReceipt(bool);

fn project_pair(selection: &mut GlbTreeSelection, path: &Path, shift: bool) {
    for id in 0..2 {
        let item = ContentItem { kind: ContentKind::Animation, id };
        selection.select(path.to_owned(), Some(item), id > 0 && !shift, id > 0 && shift, false);
    }
    // 与内容树相同，交付完整投影及有效条数，不能让测试只覆盖最后点中的单条动画。
    selection.begin_visible();
    selection.finish_visible(Arc::from([ContentSpan { kind: ContentKind::Animation, first: 0, last: 1 }]), 2, true);
}

fn fixture() -> (TemporaryDirectory, App, PathBuf) {
    let dir = TemporaryDirectory::new();
    let root = dir.0.canonicalize().unwrap();
    let name = "共用采样器.glb";
    let path = root.join(name);
    write_directory_clip_fixture(&path, "待机");
    let (mut app, _, _) = app_context();
    let mut state = AnimationEditorState::default();
    state.active = Some(path.clone());
    state.sessions.insert(path.clone(), Session::new(AnimationDocument::load(&path).unwrap()));
    let mut selection = GlbTreeSelection::default();
    project_pair(&mut selection, &path, false);
    app.insert_resource(state).insert_resource(selection)
        .init_resource::<ButtonInput<KeyCode>>().init_resource::<HoldReceipt>()
        .init_resource::<GlbObjectMenu>().add_message::<GlbObjectCommand>()
        .init_resource::<State>().init_resource::<GarmentClipboard>()
        .add_systems(Update, (input, crate::drive::drive.run_if(|pause: Res<HoldReceipt>| !pause.0),
            dependencies::poll, sync, view::feedback).chain());
    let world = app.world_mut();
    let mut host = world.resource_mut::<AnimationHost>();
    host.asset_root = root.clone();
    host.project_identity = Some(AnimationProjectIdentity { asset_root: root, context: Some(1) });
    host.tab = PresetWorkspaceTab::AssetPreview;
    host.selected_asset = Some(name.into());
    let mut media = world.resource_mut::<AssetPreviewWorkspace>();
    media.central_active = true;
    media.expanded = Some(ExpandedAssetPreview {
        id: 9, path: name.into(), return_tab: PresetWorkspaceTab::Scene, view: default(),
        image: default(), framed: false, target: default(), audio_position: 0.,
    });
    let mut preview = world.resource_mut::<AssetPreviewState>();
    preview.selected_tab = Some(9);
    preview.selected_path = Some(name.into());
    for action in [Button::Duplicate, Button::CancelDuplicate, Button::RetryDuplicate] {
        world.spawn((action, EditorButtonClick::default(), Node::default(), BackgroundColor::default()));
    }
    world.spawn((Body, Node::default(), RelativeCursorPosition { cursor_over: true, normalized: Some(Vec2::ZERO) }));
    world.spawn((view::Feedback, Text::default(), Node::default()));
    app.update();
    app.update();
    (dir, app, path)
}

fn click(app: &mut App, action: Button) {
    let world = app.world_mut();
    let button = world.query::<(Entity, &Button, &Node)>().iter(world)
        .find_map(|(entity, b, node)| (*b == action && node.display == Display::Flex).then_some(entity))
        .expect("原属性按钮应当可见");
    world.entity_mut(button).insert(EditorButtonClick::triggered());
    app.update();
    app.world_mut().get_mut::<EditorButtonClick>(button).unwrap().invalidate();
}

fn finish(app: &mut App) {
    app.world_mut().resource_mut::<HoldReceipt>().0 = false;
    run_until_idle(app);
    app.update(); // 面板在下一帧 Input 领取刚完成的回执。
    assert!(app.world().resource::<State>().copies.is_none());
}

fn expect_panel(app: &mut App, action: Option<Button>, message: Option<&str>) {
    // 状态字段正确时，属性区仍可能残留旧按钮或隐藏回执。按展示系统写出的节点逐项检查。
    let world = app.world_mut();
    assert_eq!(world.query_filtered::<&Node, With<Body>>().single(world).unwrap().display, Display::Flex);
    for (button, node) in world.query::<(&Button, &Node)>().iter(world) {
        assert_eq!(node.display == Display::Flex, Some(*button) == action);
    }
    let (text, node) = world.query_filtered::<(&Text, &Node), With<view::Feedback>>().single(world).unwrap();
    assert_eq!((node.display == Display::Flex).then_some(text.as_str()), message);
}

fn ready(app: &mut App) {
    app.world_mut().resource_mut::<HoldReceipt>().0 = true;
    click(app, Button::Duplicate);
    let state = app.world().resource::<AnimationEditorState>();
    assert!(state.status.contains("正在为所选动画创建副本"), "{}", state.status);
    let deadline = Instant::now() + Duration::from_secs(5);
    while !state.work.as_ref().unwrap().task.is_finished() {
        assert!(Instant::now() < deadline);
        std::thread::yield_now();
    }
}

fn cancel_click(app: &mut App) {
    // 上一帧发起复制的点击已结束。即便本帧同时按 Esc，取消按钮仍要消费鼠标且只变更一次状态。
    let mut state = app.world_mut().resource_mut::<AnimationEditorState>();
    state.mouse_owned = false;
    let revision = state.revision;
    click(app, Button::CancelDuplicate);
    expect_panel(app, None, Some("正在取消创建动画副本…"));
    let state = app.world().resource::<AnimationEditorState>();
    assert!(state.mouse_owned);
    assert_eq!(state.revision, revision + 1);
    assert!(state.busy() && state.status.contains("正在取消"));
    assert!(state.transfer_work.as_ref().unwrap().cancel.load(std::sync::atomic::Ordering::Acquire));
}

#[test]
fn escape_and_cancel_click_share_one_cancellation_and_claim_the_mouse() {
    let (_dir, mut app, path) = fixture();
    let initial = fs::read(&path).unwrap();
    ready(&mut app);
    app.world_mut().resource_mut::<ButtonInput<KeyCode>>().press(KeyCode::Escape);
    cancel_click(&mut app);
    app.world_mut().resource_mut::<ButtonInput<KeyCode>>().reset_all();
    finish(&mut app);
    expect_panel(&mut app, Some(Button::RetryDuplicate), Some("已取消创建动画副本，草稿已保留"));
    let state = app.world().resource::<AnimationEditorState>();
    assert!(state.current().unwrap().history.is_empty() && state.glb_publication_sequence == 0);
    assert_eq!(fs::read(&path).unwrap(), initial);
}

#[test]
fn cancellation_beats_ready_result_holds_slot_and_retry_is_one_real_saveable_edit() {
    let (_dir, mut app, path) = fixture();
    let initial = fs::read(&path).unwrap();
    ready(&mut app);
    cancel_click(&mut app);
    finish(&mut app);
    let state = app.world().resource::<AnimationEditorState>();
    assert!(state.status.contains("已取消创建动画副本"), "{}", state.status);
    assert!(!state.current().unwrap().dirty() && state.current().unwrap().history.is_empty());
    assert!(!state.current().unwrap().transfer_dirty());
    assert_eq!(fs::read(&path).unwrap(), initial);
    click(&mut app, Button::RetryDuplicate);
    finish(&mut app);
    let state = app.world().resource::<AnimationEditorState>();
    assert!(matches!(state.current().unwrap().history.as_slice(),
        [Edit::Structure { origin: StructureOrigin::ClipCopies, .. }]), "{}", state.status);
    assert_eq!(state.current().unwrap().document.clips.len(), 4);
    assert!(state.current().unwrap().transfer_dirty());
    assert_eq!(fs::read(&path).unwrap(), initial);
    for (action, cursor, count) in [(PendingAction::Undo, 0, 2), (PendingAction::Redo, 1, 4), (PendingAction::Save, 1, 4)] {
        let needs_verification = matches!(action, PendingAction::Redo);
        app.world_mut().resource_mut::<AnimationEditorState>().pending = Some(action);
        finish(&mut app);
        let state = app.world().resource::<AnimationEditorState>();
        let session = state.current().unwrap();
        assert_eq!(session.transfer_dirty(), needs_verification);
        assert_eq!((session.cursor, session.history.len(), session.document.clips.len(), session.metadata.durations.len()),
            (cursor, 1, count, count), "{}", state.status);
    }
    let state = app.world().resource::<AnimationEditorState>();
    assert!(matches!(&state.project_save_receipt, Some((target, Ok(()))) if target == &path), "{}", state.status);
    let disk = AnimationDocument::load(&path).unwrap();
    assert_eq!(disk.clips.iter().map(|c| c.name.as_str()).collect::<Vec<_>>(), ["挥剑", "待机", "挥剑 副本", "待机 副本"]);
    assert_eq!(disk.clips[2].channels, disk.clips[0].channels);
    assert_eq!(disk.clips[3].channels, disk.clips[1].channels);
}

#[test]
fn ctrl_a_then_escape_retries_the_full_selection_with_live_panel_feedback() {
    let (_dir, mut app, path) = fixture();
    let initial = fs::read(&path).unwrap();
    app.insert_resource(feathrise_editor_ui::localization::EditorLocale::English);
    let item = ContentItem { kind: ContentKind::Animation, id: 1 };
    app.world_mut().resource_mut::<GlbTreeSelection>().select(path.clone(), Some(item), false, false, false);
    app.update();
    // 从单击最后一项开始，Ctrl+A 必须走原属性区快捷键，不能手工填入两个片段。
    let shortcut = |app: &mut App, key| {
        let mut keys = app.world_mut().resource_mut::<ButtonInput<KeyCode>>();
        keys.press(KeyCode::ControlLeft);
        keys.press(key);
        app.update();
        app.world_mut().resource_mut::<ButtonInput<KeyCode>>().reset_all();
    };
    shortcut(&mut app, KeyCode::KeyA);
    app.update();
    assert!(app.world().resource::<GlbTreeSelection>().explicit_all);
    ready(&mut app);
    // 忙时触发通用复制快捷键不能让“请等待”盖住当前副本进度和后续取消回执。
    shortcut(&mut app, KeyCode::KeyC);
    let running = Some("Duplicating selected clips and checking the source file…");
    expect_panel(&mut app, Some(Button::CancelDuplicate), running);
    assert!(app.world().resource::<State>().copied.is_none());
    // 模拟逐帧归还鼠标。输入法先消耗一次 Esc，第二次才应在工作槽仍被占用时显示取消中。
    app.world_mut().resource_mut::<AnimationEditorState>().mouse_owned = false;
    for block_shortcuts in [true, false] {
        app.insert_resource(feathrise_editor_core::EditorTextInputGuard { block_shortcuts });
        app.world_mut().resource_mut::<ButtonInput<KeyCode>>().press(KeyCode::Escape);
        app.update();
        app.world_mut().resource_mut::<ButtonInput<KeyCode>>().reset_all();
        assert!(!app.world().resource::<AnimationEditorState>().mouse_owned);
        if block_shortcuts {
            expect_panel(&mut app, Some(Button::CancelDuplicate), running);
        } else {
            expect_panel(&mut app, None, Some("Cancelling clip duplication…"));
        }
    }
    finish(&mut app);
    expect_panel(&mut app, Some(Button::RetryDuplicate), Some("Duplication cancelled. Your draft is unchanged."));
    assert!(app.world().resource::<AnimationEditorState>().current().unwrap().history.is_empty());
    click(&mut app, Button::RetryDuplicate);
    finish(&mut app);
    expect_panel(&mut app, None, Some("Selected clips duplicated. You can undo or save."));
    let session = app.world().resource::<AnimationEditorState>().current().unwrap();
    assert_eq!((session.cursor, session.history.len(), session.document.clips.len()), (1, 1, 4));
    assert_eq!(fs::read(&path).unwrap(), initial);
}

#[test]
fn a_new_animation_selection_revokes_both_a_ready_batch_and_a_pressed_retry() {
    let (_dir, mut app, path) = fixture();
    let before = app.world().resource::<AnimationEditorState>().document_snapshot().unwrap();
    ready(&mut app);
    let item = ContentItem { kind: ContentKind::Animation, id: 0 };
    app.world_mut().resource_mut::<GlbTreeSelection>().select(path.clone(), Some(item), false, false, false);
    finish(&mut app);
    expect_panel(&mut app, Some(Button::Duplicate), None);
    app.world_mut().resource_mut::<AnimationHost>().file_reserved_sources.push(path.clone());
    click(&mut app, Button::Duplicate);
    expect_panel(&mut app, Some(Button::RetryDuplicate), Some("请先处理来源更新或未确认的操作"));
    app.world_mut().resource_mut::<AnimationHost>().file_reserved_sources.clear();
    // 重试按住期间由单选换成 Shift 连选。旧手势没有权限提交新的两项。
    project_pair(&mut app.world_mut().resource_mut::<GlbTreeSelection>(), &path, true);
    click(&mut app, Button::RetryDuplicate);
    expect_panel(&mut app, Some(Button::Duplicate), None);
    let state = app.world().resource::<AnimationEditorState>();
    assert!(!state.busy() && state.current().unwrap().history.is_empty());
    assert!(Arc::ptr_eq(&before, &state.current().unwrap().document));
    click(&mut app, Button::Duplicate);
    finish(&mut app);
    let session = app.world().resource::<AnimationEditorState>().current().unwrap();
    assert_eq!((session.history.len(), session.document.clips.len()), (1, 4));
}

#[test]
fn malformed_second_clip_refuses_single_and_batch_without_history_or_rewriting_source() {
    for invalid in [serde_json::json!(17), serde_json::Value::Null] {
        let (_dir, mut app, path) = fixture();
        let source = test_scene(&serde_json::json!({
            "asset":{"version":"2.0"}, "animations":[{"name":"合法","channels":[],"samplers":[]}, invalid]
        }));
        fs::write(&path, source.disk_bytes().as_ref()).unwrap();
        let document = AnimationDocument::load(&path).unwrap();
        assert!(document.duplicate_clip(0).is_ok());
        assert!(document.duplicate_clip(1).unwrap_err().contains("不是有效对象"));
        app.world_mut().resource_mut::<AnimationEditorState>().sessions.insert(path.clone(), Session::new(document));
        app.update();
        project_pair(&mut app.world_mut().resource_mut::<GlbTreeSelection>(), &path, false);
        app.update();
        let before = app.world().resource::<AnimationEditorState>().document_snapshot().unwrap();
        click(&mut app, Button::Duplicate);
        finish(&mut app);
        let state = app.world().resource::<AnimationEditorState>();
        let session = state.current().unwrap();
        assert!(state.status.contains("不是有效对象"), "{}", state.status);
        assert!(session.history.is_empty() && !session.dirty());
        assert!(Arc::ptr_eq(&before, &session.document));
        assert_eq!(fs::read(&path).unwrap(), source.disk_bytes().as_ref());
    }
}

#[test]
fn duplicate_press_survives_mutable_access_but_not_a_new_selection_binding() {
    let (_dir, mut app, path) = fixture();
    let world = app.world_mut();
    let button = world.query::<(Entity, &Button)>().iter(world)
        .find_map(|(e, b)| (*b == Button::Duplicate).then_some(e)).unwrap();
    let pulse = |app: &App| *app.world().get::<EditorButtonClick>(button).unwrap();
    let before = pulse(&app);
    // 目录轮询会取得可变资源。点击组件代次须保持到松手，Input 已采用新选区时仍须撤下旧手势。
    app.world_mut().resource_mut::<GlbTreeSelection>().set_changed();
    app.update();
    assert_eq!(pulse(&app), before);
    let item = ContentItem { kind: ContentKind::Animation, id: 1 };
    app.world_mut().resource_mut::<GlbTreeSelection>().select(path, Some(item), false, false, false);
    app.update();
    assert_eq!(app.world().get::<Node>(button).unwrap().display, Display::Flex);
    assert_ne!(pulse(&app), before);
}

fn replace_before_click(app: &mut App, path: &Path, action: Button) {
    let revision = app.world().resource::<GlbTreeSelection>().revision;
    let replacement = Session::new(AnimationDocument::load(path).unwrap());
    app.world_mut().resource_mut::<AnimationEditorState>().sessions.insert(path.to_owned(), replacement);
    // 先释放旧按钮，再经过完整的展示帧。同路径、同编号、同条数不能令旧选区在下一帧恢复。
    click(app, action);
    app.update();
    let world = app.world_mut();
    let panel = world.resource::<State>();
    assert!(panel.duplicate_action.is_none() && !panel.retry_copies && panel.copies.is_none());
    let selection = world.resource::<GlbTreeSelection>();
    assert_eq!(selection.revision, revision);
    let state = world.resource::<AnimationEditorState>();
    assert!(!state.busy() && state.current().unwrap().history.is_empty());
    assert!(!panel.copy_selection_matches(selection, &state.current().unwrap().document));
    assert!(world.query::<(&Button, &Node)>().iter(world)
        .all(|(b, n)| !matches!(b, Button::Duplicate | Button::RetryDuplicate) || n.display == Display::None));
}

#[test]
fn single_click_binds_the_first_loaded_document_but_retry_requires_reselection_after_reopen() {
    let (_dir, mut app, path) = fixture();
    let select = |app: &mut App| {
        let item = ContentItem { kind: ContentKind::Animation, id: 1 };
        app.world_mut().resource_mut::<GlbTreeSelection>().select(path.clone(), Some(item), false, false, false);
    };
    // 目录先于会话就绪。显示阶段只有在首次拿到文档后才绑定单击，当时没有多选投影。
    app.world_mut().resource_mut::<HoldReceipt>().0 = true;
    let pending = app.world_mut().resource_mut::<AnimationEditorState>().sessions.remove(&path).unwrap();
    select(&mut app);
    app.update();
    assert!(app.world().resource::<GlbTreeSelection>().visible_count().is_none());
    assert!(app.world().resource::<State>().duplicate_action.is_none());
    app.world_mut().resource_mut::<AnimationEditorState>().sessions.insert(path.clone(), pending);
    app.world_mut().resource_mut::<HoldReceipt>().0 = false;
    app.update();
    app.update();
    app.world_mut().resource_mut::<AnimationHost>().file_reserved_sources.push(path.clone());
    click(&mut app, Button::Duplicate);
    app.world_mut().resource_mut::<AnimationHost>().file_reserved_sources.clear();
    app.update();
    replace_before_click(&mut app, &path, Button::RetryDuplicate);
    select(&mut app);
    app.update();
    click(&mut app, Button::Duplicate);
    finish(&mut app);
    let session = app.world().resource::<AnimationEditorState>().current().unwrap();
    assert_eq!((session.history.len(), session.document.clips.len()), (1, 3));
    assert_eq!(session.document.clips[2].name, "待机 副本");
}

fn second_clip_properties(name: &str) -> GlbTreeProperties {
    GlbTreeProperties {
        name: name.into(), kind: "动画片段", section: "片段属性", fields: vec![("资源编号", "Animation1".into())],
        local: None, action: Some(GlbTreeAction::OpenClip),
    }
}

#[test]
fn old_tree_pick_and_same_frame_reopen_require_a_fresh_name_projection_or_select_all_source() {
    for (gesture, name) in [("single", "起跳"), ("ctrl", "起跳"), ("ctrl", "待机"), ("all", "待机")] {
        let (_dir, mut app, path) = fixture();
        app.world_mut().resource_mut::<GlbTreeSelection>().clear();
        app.update();
        let old = app.world().resource::<State>().shown.clone().unwrap();
        let select = |app: &mut App, doc: &Arc<AnimationDocument>| {
            let mut pick = app.world_mut().resource_mut::<GlbTreeSelection>();
            if gesture == "ctrl" {
                project_pair(&mut pick, &path, false);
            } else {
                let item = ContentItem { kind: ContentKind::Animation, id: 1 };
                pick.select(path.clone(), Some(item), false, false, false);
            }
            pick.properties = Some(second_clip_properties(&doc.clips[1].name));
            if gesture == "all" { pick.all_in_document(doc, ContentKind::Animation); }
        };
        // 同一帧内先点旧目录再换会话；主项同名不能代替 Ctrl 的整组投影或 Ctrl+A 的原文档。
        select(&mut app, &old);
        write_directory_clip_fixture(&path, name);
        let replacement = Session::new(AnimationDocument::load(&path).unwrap());
        let doc = replacement.document.clone();
        app.world_mut().resource_mut::<AnimationEditorState>().sessions.insert(path.clone(), replacement);
        if gesture == "all" {
            let pick = app.world().resource::<GlbTreeSelection>();
            assert!(pick.projection_matches(&old) && !pick.projection_matches(&doc));
        }
        for _ in 0..2 {
            app.update();
            expect_panel(&mut app, None, None);
        }
        select(&mut app, &doc);
        app.update();
        click(&mut app, Button::Duplicate);
        finish(&mut app);
        let session = app.world().resource::<AnimationEditorState>().current().unwrap();
        assert_eq!((session.history.len(), session.document.clips.len()), (1, if gesture == "single" { 3 } else { 4 }));
        assert_eq!(session.document.clips.last().unwrap().name, format!("{name} 副本"));
        assert_eq!(fs::read(&path).unwrap(), doc.disk_bytes().as_ref());
    }
}

#[test]
fn refreshed_single_clip_drops_old_presses_retries_and_finished_work_on_same_path_reopen() {
    let item = ContentItem { kind: ContentKind::Animation, id: 1 };
    for (old, after_sync) in [
        (Button::Duplicate, false), (Button::Duplicate, true),
        (Button::RetryDuplicate, false), (Button::RetryDuplicate, true),
        (Button::CancelDuplicate, false),
    ] {
        let (_dir, mut app, path) = fixture();
        let bytes = fs::read(&path).unwrap();
        let mut pick = app.world_mut().resource_mut::<GlbTreeSelection>();
        pick.select(path.clone(), Some(item), false, false, false);
        pick.properties = Some(second_clip_properties("待机"));
        app.update();
        if old != Button::Duplicate {
            ready(&mut app);
            if old == Button::RetryDuplicate {
                cancel_click(&mut app);
                finish(&mut app);
            }
        }
        let world = app.world_mut();
        let button = world.query::<(Entity, &Button, &Node)>().iter(world)
            .find_map(|(e, b, n)| (*b == old && n.display == Display::Flex).then_some(e)).unwrap();
        let replacement = Session::new(AnimationDocument::load(&path).unwrap());
        let doc = replacement.document.clone();
        world.resource_mut::<AnimationEditorState>().sessions.insert(path.clone(), replacement);
        // 与 Index::reloaded_row / refresh_properties 一致：同号同名只刷新属性及修订，保留原单击区间。
        let mut pick = world.resource_mut::<GlbTreeSelection>();
        let clip = &doc.clips[item.id];
        assert_eq!(clip.source_index, item.id);
        assert_eq!(pick.properties.as_ref().unwrap().name, clip.name);
        pick.properties = Some(second_clip_properties(&clip.name));
        pick.revision = pick.revision.wrapping_add(1);
        assert_eq!(pick.single_item(), Some(item));
        if old == Button::CancelDuplicate {
            finish(&mut app); // 旧任务已算完，不能把其结果或重试票交给新会话。
        } else {
            // 旧释放可先到 Input，也可能在展示换绑后才到。同步必须令按下失效，输入还须复核旧脉冲。
            if !after_sync { world.entity_mut(button).insert(EditorButtonClick::triggered()); }
            let mut invalidated = *world.get::<EditorButtonClick>(button).unwrap();
            invalidated.invalidate();
            app.update();
            assert_eq!(*app.world().get::<EditorButtonClick>(button).unwrap(), invalidated);
            if after_sync { app.world_mut().entity_mut(button).insert(EditorButtonClick::triggered()); }
            app.update();
            app.world_mut().get_mut::<EditorButtonClick>(button).unwrap().invalidate();
        }
        app.update();
        expect_panel(&mut app, Some(Button::Duplicate), None);
        let state = app.world().resource::<AnimationEditorState>();
        assert!(!state.busy() && state.glb_publication_sequence == 0);
        assert!(state.current().unwrap().history.is_empty() && Arc::ptr_eq(&doc, &state.current().unwrap().document));
        click(&mut app, Button::Duplicate);
        finish(&mut app);
        let session = app.world().resource::<AnimationEditorState>().current().unwrap();
        assert_eq!((session.history.len(), session.document.clips.len()), (1, 3));
        assert_eq!(session.document.clips[2].name, "待机 副本");
        assert_eq!(fs::read(&path).unwrap(), bytes);
    }
}

#[test]
fn projected_pair_cannot_follow_a_same_path_replacement_until_reselected() {
    for retry in [false, true] {
        let (_dir, mut app, path) = fixture();
        let initial = fs::read(&path).unwrap();
        if retry {
            project_pair(&mut app.world_mut().resource_mut::<GlbTreeSelection>(), &path, true);
            app.update();
            ready(&mut app);
            click(&mut app, Button::CancelDuplicate);
            finish(&mut app);
        }
        replace_before_click(&mut app, &path, if retry { Button::RetryDuplicate } else { Button::Duplicate });
        project_pair(&mut app.world_mut().resource_mut::<GlbTreeSelection>(), &path, !retry);
        app.update();
        click(&mut app, Button::Duplicate);
        finish(&mut app);
        let state = app.world().resource::<AnimationEditorState>();
        let session = state.current().unwrap();
        assert_eq!((session.history.len(), session.document.clips.len()), (1, 4), "{}", state.status);
        assert_eq!(fs::read(&path).unwrap(), initial);
    }
}

#[test]
fn live_older_document_cannot_authorize_select_all_on_the_reopened_path() {
    let (_dir, mut app, path) = fixture();
    let held = app.world().resource::<AnimationEditorState>().current().unwrap().document.clone();
    app.world_mut().resource_mut::<GlbTreeSelection>().all_in_document(&held, ContentKind::Animation);
    app.update();
    let session = Session::new(AnimationDocument::load(&path).unwrap());
    app.world_mut().resource_mut::<AnimationEditorState>().sessions.insert(path, session);
    click(&mut app, Button::Duplicate);
    let world = app.world_mut();
    let state = world.resource::<AnimationEditorState>();
    assert!(!state.busy() && state.current().unwrap().history.is_empty());
    assert!(world.query::<(&Button, &Node)>().iter(world)
        .all(|(b,n)| *b != Button::Duplicate || n.display == Display::None));
    assert_eq!(held.clips.len(), 2);
}

#[test]
fn pending_projection_or_mixed_content_cannot_submit_a_stale_click() {
    let (_dir, mut app, path) = fixture();
    let bytes = fs::read(&path).unwrap();
    app.world_mut().resource_mut::<GlbTreeSelection>().begin_visible();
    // 按钮仍显示上一帧的动画选区，输入阶段必须复验。
    click(&mut app, Button::Duplicate);
    for mixed in ["projecting", "group", "node"] {
        let mut selection = app.world_mut().resource_mut::<GlbTreeSelection>();
        let animation = ContentSpan { kind: ContentKind::Animation, first: 0, last: 1 };
        match mixed {
            // 分组无 ContentItem。虽然区间只有动画，但三条可见行中只有两条有投影。
            "group" => selection.finish_visible(Arc::from([animation]), 2, false),
            "node" => {
                let node = ContentSpan { kind: ContentKind::Node, first: 0, last: 0 };
                selection.finish_visible(Arc::from([animation, node]), 3, true);
            }
            _ => assert!(selection.projecting),
        }
        assert!(!selection.only_animations());
        assert_eq!(selection.frozen_spans(&path).is_empty(), mixed != "node");
        app.update();
        let world = app.world_mut();
        assert!(world.query::<(&Button, &Node)>().iter(world)
            .all(|(b,n)| !matches!(b, Button::Duplicate | Button::RetryDuplicate) || n.display == Display::None));
        let state = world.resource::<AnimationEditorState>();
        assert!(!state.busy() && state.current().unwrap().history.is_empty());
        assert_eq!(fs::read(&path).unwrap(), bytes);
    }
}

#[test]
fn same_length_disk_change_rejects_the_whole_batch_and_retry_checks_again() {
    let (_dir, mut app, path) = fixture();
    let bytes = fs::read(&path).unwrap();
    let mut other = bytes.clone();
    *other.last_mut().unwrap() ^= 1;
    fs::write(&path, &other).unwrap();
    for button in [Button::Duplicate, Button::RetryDuplicate] {
        click(&mut app, button);
        finish(&mut app);
        let state = app.world().resource::<AnimationEditorState>();
        assert!(state.status.contains("外部修改"), "{}", state.status);
        assert!(state.current().unwrap().history.is_empty());
        assert_eq!(fs::read(&path).unwrap(), other);
    }
    fs::write(&path, &bytes).unwrap();
    click(&mut app, Button::RetryDuplicate);
    finish(&mut app);
    let state = app.world().resource::<AnimationEditorState>();
    assert_eq!(state.current().unwrap().cursor, 1, "{}", state.status);
    assert_eq!(fs::read(&path).unwrap(), bytes);
}

#[test]
fn same_frame_rename_and_unclaimed_preview_receipt_own_the_only_document_slot() {
    let (_dir, mut app, path) = fixture();
    let world = app.world_mut();
    let panel = world.resource::<State>();
    let work = Arc::new(TransferWork {
        project: panel.project.clone().unwrap(),
        model: panel.model, live_source: None, cancel: default(),
        target: TransferFile::capture(panel.tab.unwrap(), &path, world.resource::<AnimationEditorState>().current().unwrap()),
    });
    let revision = world.resource::<GlbTreeSelection>().revision;
    world.resource_mut::<AnimationEditorState>().queue_rename_preview(work.clone(), revision, |doc, cancel| {
        let clip = ContentItem { kind: ContentKind::Animation, id: 0 };
        doc.preview_content_renames(&[clip], |_, name| format!("预检{name}"), cancel)
    }).unwrap();
    click(&mut app, Button::Duplicate); // 同帧旧按钮尚未撤下，队列先被预检占用。
    run_until_idle(&mut app);
    click(&mut app, Button::Duplicate); // 后台已退出，但预检面板未认领回执。
    let mut state = app.world_mut().resource_mut::<AnimationEditorState>();
    assert!(matches!(state.take_local_receipt(&work), Some(LocalDocumentOutcome::RenamePreview { changed:true, .. })));
    assert!(!state.busy() && state.current().unwrap().history.is_empty());
    assert_eq!(state.current().unwrap().document.clips.len(), 2);
}

#[cfg(windows)]
#[test]
fn concurrent_alias_cannot_claim_the_target_file() {
    let (_dir, mut app, path) = fixture();
    let alias = path.with_extension("GLB");
    let mut session = Session::new(AnimationDocument::load(&path).unwrap());
    let rename = Edit::RenameClip { clip: 1, id: 1, before: "待机".into(), after: "别名草稿".into() };
    rename.apply(Arc::make_mut(&mut session.document), true).unwrap();
    session.history.push(rename);
    session.cursor += 1;
    app.world_mut().resource_mut::<AnimationEditorState>().sessions.insert(alias, session);
    click(&mut app, Button::Duplicate);
    let state = app.world().resource::<AnimationEditorState>();
    assert!(!state.busy() && state.current().unwrap().history.is_empty());
    assert!(app.world().resource::<State>().copies.is_none());
}

#[test]
fn same_path_new_draft_selection_project_tab_and_escape_discard_the_finished_candidate() {
    for change in ["draft", "selection", "projecting", "project", "tab", "scene", "reserved", "escape"] {
        let (_dir, mut app, path) = fixture();
        let bytes = fs::read(&path).unwrap();
        ready(&mut app);
        let world = app.world_mut();
        match change {
            "draft" => {
                let mut state = world.resource_mut::<AnimationEditorState>();
                let session = state.current_mut().unwrap();
                let rename = Edit::RenameClip { clip: 1, id: 1, before: "待机".into(), after: "新草稿".into() };
                rename.apply(Arc::make_mut(&mut session.document), true).unwrap();
                session.history.push(rename);
                session.cursor += 1;
            }
            "selection" => world.resource_mut::<GlbTreeSelection>().clear(),
            "projecting" => world.resource_mut::<GlbTreeSelection>().begin_visible(),
            "project" => world.resource_mut::<AnimationHost>().project_identity.as_mut().unwrap().context = Some(2),
            "tab" => world.resource_mut::<AssetPreviewWorkspace>().expanded.as_mut().unwrap().id += 1,
            "scene" => world.resource_mut::<AnimationEditorState>().transfer_blocked.push(path.clone()),
            "reserved" => world.resource_mut::<AnimationHost>().file_reserved_sources.push(path.clone()),
            _ => world.resource_mut::<ButtonInput<KeyCode>>().press(KeyCode::Escape),
        }
        let before = world.resource::<AnimationEditorState>().document_snapshot().unwrap();
        finish(&mut app);
        let state = app.world().resource::<AnimationEditorState>();
        assert!(Arc::ptr_eq(&before, &state.current().unwrap().document), "{change}");
        assert_eq!(state.current().unwrap().history.len(), usize::from(change == "draft"));
        assert_eq!(fs::read(&path).unwrap(), bytes);
    }
}
