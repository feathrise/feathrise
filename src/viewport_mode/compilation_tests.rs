//! 停止保留模式、明确返回意图与原按钮输入隔离回归；真实Cargo停止由专项窗口验收另证。

use super::*;
use crate::{embedded_viewport::EmbeddedStatus, viewport_mode::{ViewportModeAvailability, ViewportModeChanged}};
use feathrise_editor_scene::standalone::{RunSavedProject, SavedPlayFeedback};

fn app() -> App {
    let mut app = App::new();
    app.insert_resource(ViewportModeState { selected:ViewportMode::EmbeddedWorld, revision:1, status:String::new() })
        .insert_resource(CompilationReturn { selection_revision:Some(1), return_to_editor:false })
        .init_resource::<ViewportModeAvailability>()
        .init_resource::<EmbeddedStatus>()
        .insert_resource(feathrise_editor_core::ProjectLaunchSettings { preview:true, ..default() })
        .init_resource::<ProjectLaunchInterruption>()
        .add_message::<RequestViewportMode>()
        .add_message::<ViewportModeChanged>()
        .add_message::<SavedPlayFeedback>()
        .add_message::<RunSavedProject>()
        .add_systems(Update, (input, return_when_stopped, super::super::systems::apply).chain());
    app
}

#[test]
fn stop_return_waits_for_real_active_flag_and_existing_switch_gate() {
    let mut app = app();
    app.world_mut().resource_mut::<CompilationReturn>().return_to_editor = true;
    app.world_mut().resource_mut::<EmbeddedStatus>().active = true;
    app.update();
    assert_eq!(app.world().resource::<ViewportModeState>().selected, ViewportMode::EmbeddedWorld);
    app.world_mut().resource_mut::<EmbeddedStatus>().active = false;
    app.world_mut().resource_mut::<ViewportModeAvailability>().blocked_reason = Some("清理未确认".into());
    app.update();
    assert_eq!(app.world().resource::<ViewportModeState>().revision, 1);
    app.world_mut().resource_mut::<ViewportModeAvailability>().blocked_reason = None;
    app.update();
    assert_eq!(app.world().resource::<ViewportModeState>().selected, ViewportMode::SavedWorld);
    assert_eq!(app.world().resource::<ViewportModeState>().revision, 2);
    assert!(app.world().resource::<CompilationReturn>().selection_revision.is_none());
}

#[test]
fn stop_without_mode_request_keeps_project_3d_after_real_drain() {
    let mut app = app();
    app.world_mut().resource_mut::<EmbeddedStatus>().active = true;
    app.update();
    assert_eq!(app.world().resource::<CompilationReturn>().selection_revision, Some(1));
    app.world_mut().resource_mut::<EmbeddedStatus>().active = false;
    app.world_mut().resource_mut::<ViewportModeAvailability>().blocked_reason = Some("清理未确认".into());
    app.update();
    assert_eq!(app.world().resource::<CompilationReturn>().selection_revision, Some(1));
    app.world_mut().resource_mut::<ViewportModeAvailability>().blocked_reason = None;
    app.update();
    assert!(app.world().resource::<CompilationReturn>().selection_revision.is_none());
    assert!(app.world().resource::<Messages<RequestViewportMode>>().is_empty());
    assert_eq!(app.world().resource::<ViewportModeState>().selected, ViewportMode::EmbeddedWorld);
    assert_eq!(app.world().resource::<ViewportModeState>().revision, 1);
    assert!(app.world().resource::<ViewportModeState>().status.contains("点击“预览”可重试"));
}

#[test]
fn explicit_editor_selection_while_stopping_upgrades_only_the_return_intent() {
    let mut app = app();
    app.world_mut().resource_mut::<EmbeddedStatus>().active = true;
    app.world_mut().write_message(RequestViewportMode(ViewportMode::SavedWorld));
    app.update();
    assert!(app.world().resource::<CompilationReturn>().return_to_editor);
    assert_eq!(app.world().resource::<ViewportModeState>().selected, ViewportMode::EmbeddedWorld);
    assert_eq!(app.world().resource::<ViewportModeState>().revision, 1);
    app.world_mut().resource_mut::<EmbeddedStatus>().active = false;
    app.update();
    assert_eq!(app.world().resource::<ViewportModeState>().selected, ViewportMode::SavedWorld);
    assert_eq!(app.world().resource::<ViewportModeState>().revision, 2);
}

#[test]
fn stopping_consumes_original_launch_click_even_when_another_style_system_reenables_it() {
    let mut app = app();
    app.world_mut().resource_mut::<EmbeddedStatus>().active = true;
    let button = app.world_mut().spawn((ProjectLaunchButton, EditorButtonClick::triggered(), Node::default())).id();
    app.update();
    assert!(!app.world().get::<EditorButtonClick>(button).unwrap().is_clicked());
    assert!(app.world().resource::<Messages<RequestViewportMode>>().is_empty());
    assert_eq!(app.world().resource::<ViewportModeState>().revision, 1);
}

#[test]
fn pending_stop_never_changes_a_later_selection_revision() {
    let mut app = app();
    app.world_mut().resource_mut::<CompilationReturn>().return_to_editor = true;
    app.world_mut().resource_mut::<ViewportModeState>().revision = 3;
    app.update();
    assert!(app.world().resource::<CompilationReturn>().selection_revision.is_none());
    assert!(!app.world().resource::<CompilationReturn>().return_to_editor);
    assert_eq!(app.world().resource::<ViewportModeState>().selected, ViewportMode::EmbeddedWorld);
    assert_eq!(app.world().resource::<ViewportModeState>().revision, 3);
}

#[test]
fn compact_stop_projection_preserves_original_button_geometry_and_restores_its_icon() {
    let mut app = app();
    let glyph = app.world_mut().spawn((ProjectLaunchIcon, Text::new("▶"), TextColor::default(), Node::default())).id();
    let label = app.world_mut().spawn((ProjectLaunchLabel, Text::new("预览"))).id();
    let button = app.world_mut().spawn((ProjectLaunchButton, EditorButtonClick::triggered(), Node { width:px(64), height:px(26), ..default() }))
        .add_children(&[glyph,label]).id();
    present(app.world_mut());
    assert_eq!(app.world().get::<Text>(label).unwrap().as_str(), "正在停止");
    assert_eq!(app.world().get::<Node>(glyph).unwrap().display, Display::None);
    assert_eq!(app.world().get::<Node>(button).unwrap().width, px(64));
    assert!(app.world().get::<InteractionDisabled>(button).is_some());
    assert!(!app.world().get::<EditorButtonClick>(button).unwrap().is_clicked(), "动作语义改变须撤销旧按下代次");
    app.world_mut().entity_mut(button).remove::<InteractionDisabled>();
    present(app.world_mut());
    assert!(app.world().get::<InteractionDisabled>(button).is_some(), "原Close样式撤销禁用后仍须重新投影停止状态");
    app.world_mut().resource_mut::<CompilationReturn>().selection_revision = None;
    present(app.world_mut());
    assert_eq!(app.world().get::<Node>(glyph).unwrap().display, Display::Flex);
    assert_eq!(app.world().get::<Text>(label).unwrap().as_str(), "预览", "停止后保留工程3D，结束投影的同一帧应恢复预览文案与图标");
    assert!(app.world().get::<InteractionDisabled>(button).is_none());
    assert_eq!(*app.world().resource::<ProjectLaunchInterruption>(), ProjectLaunchInterruption::None);
}

fn saved_launch_button_fixture() -> (App, Entity, Entity, Entity) {
    use bevy::ui::RelativeCursorPosition;
    use feathrise_editor_ui::{EditorButtonInputPlugin, InteractionButton, UiInteraction};
    let mut app = app();
    app.add_plugins(EditorButtonInputPlugin)
        .init_resource::<ButtonInput<MouseButton>>();
    let world = app.world_mut();
    world.resource_mut::<ViewportModeState>().selected = ViewportMode::SavedWorld;
    world.resource_mut::<ProjectLaunchSettings>().preview = false;
    let glyph = world.spawn((ProjectLaunchIcon, Text::new("▶"), TextColor::default(), Node::default())).id();
    let label = world.spawn((ProjectLaunchLabel, Text::new("启动"))).id();
    // 精简夹具手工给出布局与命中结果，按下和释放交给生产按钮捕获系统。
    let button = world.spawn((
        ProjectLaunchButton,
        InteractionButton,
        UiInteraction::Hovered,
        InheritedVisibility::VISIBLE,
        RelativeCursorPosition { cursor_over: true, normalized: Some(Vec2::splat(0.5)) },
        ComputedNode { size: Vec2::new(64.0, 26.0), ..default() },
        Node { width: px(64), ..default() },
    )).add_children(&[glyph, label]).id();
    (app, button, glyph, label)
}

fn launch_mouse_edge(world: &mut World, button: Entity, pressed: bool) {
    use feathrise_editor_ui::UiInteraction;
    *world.get_mut::<UiInteraction>(button).unwrap() = if pressed { UiInteraction::Pressed } else { UiInteraction::Hovered };
    let mut mouse = world.resource_mut::<ButtonInput<MouseButton>>();
    mouse.clear();
    if pressed {
        mouse.press(MouseButton::Left);
    } else {
        mouse.release(MouseButton::Left);
    }
}

#[test]
fn saved_launch_stop_keeps_the_original_button_and_only_dispatches_cancel() {
    use crate::native_play::{NativePlayStatus, record_saved_launch_receipt_for_test};
    let (mut app, button, glyph, label) = saved_launch_button_fixture();
    let world = app.world_mut();
    world.insert_resource(NativePlayStatus { active: true, preparing: true, ..default() });
    let _receipt = record_saved_launch_receipt_for_test(world);
    present(world);
    assert_eq!(world.get::<Text>(label).unwrap().as_str(), "停止");
    assert_eq!(world.get::<Text>(glyph).unwrap().as_str(), "■");
    assert_eq!(world.get::<Node>(glyph).unwrap().display, Display::Flex);
    assert!(world.get::<InteractionDisabled>(button).is_none());

    launch_mouse_edge(world, button, true);
    app.update();
    assert!(app.world().resource::<Messages<RunSavedProject>>().is_empty());

    // 在释放帧推进后台状态，上一帧显示的停止动作仍只能发出取消。
    let world = app.world_mut();
    world.resource_mut::<NativePlayStatus>().preparing = false;
    launch_mouse_edge(world, button, false);
    app.update();
    let world = app.world_mut();
    assert!(!world.get::<EditorButtonClick>(button).unwrap().is_clicked());
    let requests: Vec<_> = world.resource_mut::<Messages<RunSavedProject>>().drain().collect();
    assert_eq!(requests.len(), 1);
    assert!(requests[0].stop_only);

    world.resource_mut::<NativePlayStatus>().stopping_preparation = true;
    present(world);
    assert_eq!(world.get::<Text>(label).unwrap().as_str(), "正在停止");
    assert!(world.get::<InteractionDisabled>(button).is_some());
    world.entity_mut(button).remove::<InteractionDisabled>().insert(EditorButtonClick::triggered());
    input(world);
    assert!(world.resource::<Messages<RunSavedProject>>().is_empty());

    *world.resource_mut::<NativePlayStatus>() = default();
    present(world);
    assert_eq!(world.get::<Text>(label).unwrap().as_str(), "启动");
    assert_eq!(world.get::<Text>(glyph).unwrap().as_str(), "▶");
    assert_eq!(world.get::<Node>(button).unwrap().width, px(64));
    assert!(world.get::<InteractionDisabled>(button).is_none());
}

#[cfg(feature = "validation")]
#[test]
fn saved_launch_wait_shows_stop_and_cancels_only_the_shown_request() {
    use feathrise_editor_scene::standalone::validation_fixture::request_waiting_saved_play;

    for waiting_for_save in [true, false] {
        let (mut app, button, glyph, label) = saved_launch_button_fixture();
        let world = app.world_mut();
        request_waiting_saved_play(world, waiting_for_save);
        let first = world.resource::<StandaloneEditorMode>().pending_launch_revision().unwrap();
        present(world);
        assert_eq!(world.get::<Text>(label).unwrap().as_str(), "停止");
        assert_eq!(world.get::<Text>(glyph).unwrap().as_str(), "■");
        assert_eq!(world.get::<Node>(glyph).unwrap().display, Display::Flex);
        assert!(world.get::<InteractionDisabled>(button).is_none());

        launch_mouse_edge(world, button, true);
        app.update();
        let world = app.world_mut();
        // 模拟等待过程中键盘取消并发起下一次启动，旧画面释放只能消费原停止意图。
        request_waiting_saved_play(world, waiting_for_save);
        request_waiting_saved_play(world, waiting_for_save);
        let next = world.resource::<StandaloneEditorMode>().pending_launch_revision().unwrap();
        assert_ne!(first, next);
        launch_mouse_edge(world, button, false);
        app.update();
        let world = app.world_mut();
        assert_eq!(world.resource::<StandaloneEditorMode>().pending_launch_revision(), Some(next));
        assert!(!world.get::<EditorButtonClick>(button).unwrap().is_clicked());
        assert!(world.resource::<Messages<SavedPlayFeedback>>().is_empty());

        present(world);
        launch_mouse_edge(world, button, true);
        app.update();
        launch_mouse_edge(app.world_mut(), button, false);
        app.update();
        let world = app.world_mut();
        assert_eq!(world.resource::<StandaloneEditorMode>().pending_launch_revision(), None);
        assert!(!world.get::<EditorButtonClick>(button).unwrap().is_clicked());
        assert!(world.resource::<Messages<RunSavedProject>>().is_empty());
        let feedback = world.resource_mut::<Messages<SavedPlayFeedback>>().drain().next().unwrap();
        assert_eq!(feedback.0, "已取消本次启动，作者现场保留");
        present(world);
        assert_eq!(world.get::<Text>(label).unwrap().as_str(), "启动");
        assert_eq!(world.get::<Text>(glyph).unwrap().as_str(), "▶");
    }
}
