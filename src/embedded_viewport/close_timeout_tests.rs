//! 驱动 F12 消息、关闭意图、协调系统与保存确认；仅用有界通道代替 OS 进程。

use super::*;
use feathrise_editor_protocol::Envelope;
use feathrise_editor_surface_model::SurfacePresetEditorState;

struct Fixture {
    world: World,
    schedule: Schedule,
    commands: mpsc::Receiver<Outgoing>,
    events: mpsc::SyncSender<Event>,
    release: mpsc::SyncSender<()>,
    control: crate::build_process::BuildControl,
}

fn fixture() -> Fixture {
    let (sender, commands) = mpsc::sync_channel(1);
    let (events, receiver) = mpsc::sync_channel(4);
    let (result_sender, result) = mpsc::sync_channel(1);
    let (release, wait) = mpsc::sync_channel(1);
    let control = crate::build_process::BuildControl::default();
    let mut runtime = Runtime::default();
    runtime.identity = Some(identity());
    runtime.active = Some(Active {
        control: control.clone(),
        sender,
        receiver,
        result,
        thread: thread::spawn(move || {
            let _ = wait.recv();
            let _ = result_sender.send(Ok(()));
        }),
    });
    let mut world = World::new();
    world.init_resource::<ViewportModeState>();
    world.resource_mut::<ViewportModeState>().selected = ViewportMode::EmbeddedWorld;
    world.init_resource::<ViewportGeometry>();
    world.init_resource::<ViewportModeAvailability>();
    world.init_resource::<Messages<RunSavedProject>>();
    world.init_resource::<Messages<SavedPlayFeedback>>();
    world.init_resource::<EmbeddedAuthorInput>();
    world.init_resource::<EmbeddedSnapshotState>();
    world.init_resource::<crate::native_play::NativePlayStatus>();
    world.init_resource::<crate::native_project_close::NativeProjectCloseState>();
    world.init_resource::<feathrise_editor_embedded_preview::embedded_overlay::EmbeddedOverlay>();
    world.init_resource::<feathrise_editor_embedded_preview::embedded_tools::EmbeddedAuthorTools>();
    world.insert_resource(crate::native_authoring_validation::dirty_surface_fixture());
    world.insert_resource(EmbeddedStatus {
        active: true,
        ready: true,
        playing: true,
        pid: 123,
        world_id: 55,
        ..default()
    });
    world.insert_non_send(runtime);
    let mut schedule = Schedule::default();
    schedule.add_systems(drive);
    Fixture { world, schedule, commands, events, release, control }
}

fn identity() -> SessionIdentity {
    SessionIdentity { project_id: "close-fixture".into(), session: 9, generation: 1 }
}

fn status(fixture: &Fixture, frame: u64) {
    fixture.events.send(Event::Protocol(Envelope::new(identity(), frame, Message::Status {
        world_id: 55,
        revision: 0,
        frame,
        ticks: frame,
        mode: Mode::Playing,
    }))).unwrap();
}

fn assert_draft_preserved(world: &World) {
    let surface = world.resource::<SurfacePresetEditorState>();
    assert!(surface.tabs[0].draft.dirty());
    assert_eq!(surface.tabs[0].draft.descriptor.label, "未保存地表·修改");
    assert_eq!(surface.tabs[0].draft.baseline.label, "未保存地表");
}

fn finish_worker(fixture: &mut Fixture) {
    fixture.release.send(()).unwrap();
    let deadline = Instant::now() + Duration::from_secs(2);
    while !fixture.world.non_send::<Runtime>().active.as_ref().unwrap().thread.is_finished() {
        assert!(Instant::now() < deadline, "仅等待测试工作槽结束，不能无限阻塞");
        thread::yield_now();
    }
    fixture.schedule.run(&mut fixture.world);
    assert!(fixture.world.non_send::<Runtime>().active.is_none());
}

fn publish_f12(fixture: &mut Fixture, stop_only: bool) {
    fixture.world.write_message(RunSavedProject {
        profile: default(), scene_id: None, has_unsaved_changes: true, stop_only,
    });
}

fn take_mode(fixture: &Fixture, expected: Mode) -> u64 {
    let Message::SetMode { request_id, mode, .. } = fixture.commands.try_recv().unwrap().message else {
        panic!("应收到模式切换命令");
    };
    assert_eq!(mode, expected);
    request_id
}

fn acknowledge_mode(fixture: &Fixture, sequence: u64, request_id: u64, mode: Mode) {
    fixture.events.send(Event::Protocol(Envelope::new(identity(), sequence, Message::ModeApplied {
        request_id, mode, revision: 0, world_id: 55,
    }))).unwrap();
}

fn reject_return(fixture: &Fixture, sequence: u64, request_id: u64) {
    fixture.events.send(Event::Protocol(Envelope::new(identity(), sequence, Message::Failure {
        request_id, code: feathrise_editor_protocol::RETURN_REJECTED_PLAYING.into(),
        message: "交接失败，原玩法窗口已恢复".into(),
    }))).unwrap();
}

fn request_return(fixture: &Fixture, sequence: u64) {
    fixture.events.send(Event::Protocol(Envelope::new(identity(), sequence, Message::RequestMode {
        mode: Mode::Editing,
    }))).unwrap();
}

#[test]
fn restored_window_can_return_and_play_again_without_restarting_the_session() {
    let mut fixture = fixture();
    fixture.world.resource_mut::<EmbeddedStatus>().pid = 0;
    publish_f12(&mut fixture, true);
    fixture.schedule.run(&mut fixture.world);
    let first = take_mode(&fixture, Mode::Editing);
    // 作者按 F12 后，游戏收到 SetMode 前也可能按 X。不能给同一次返回又排一个请求。
    request_return(&fixture, 1);
    fixture.schedule.run(&mut fixture.world);
    assert!(!fixture.world.non_send::<Runtime>().pending_edit);
    reject_return(&fixture, 2, first);
    fixture.schedule.run(&mut fixture.world);
    let status = fixture.world.resource::<EmbeddedStatus>();
    assert!(status.playing && status.error.is_none());
    assert!(!fixture.world.resource::<EmbeddedAuthorInput>().blocked());
    assert!(fixture.commands.try_recv().is_err());

    // 再按游戏工具条返回。旧失败不能释放本次等待，只有匹配的模式回执才交还编辑。
    request_return(&fixture, 3);
    fixture.schedule.run(&mut fixture.world);
    let retry = take_mode(&fixture, Mode::Editing);
    assert_ne!(first, retry);
    reject_return(&fixture, 4, first);
    fixture.schedule.run(&mut fixture.world);
    assert_eq!(fixture.world.non_send::<Runtime>().waiting_mode, Some((retry, Mode::Editing)));
    request_return(&fixture, 5);
    acknowledge_mode(&fixture, 6, retry, Mode::Editing);
    fixture.schedule.run(&mut fixture.world);
    assert!(!fixture.world.resource::<EmbeddedStatus>().playing);
    assert!(fixture.commands.try_recv().is_err());
    publish_f12(&mut fixture, false);
    fixture.schedule.run(&mut fixture.world);
    let play = take_mode(&fixture, Mode::Playing);
    acknowledge_mode(&fixture, 7, play, Mode::Playing);
    fixture.schedule.run(&mut fixture.world);
    let status = fixture.world.resource::<EmbeddedStatus>();
    assert!(status.playing && status.error.is_none() && !fixture.control.is_cancelled());
    assert_eq!((status.world_id, status.starts, status.completed), (55, 0, 0));
    assert_eq!(fixture.world.non_send::<Runtime>().identity.as_ref(), Some(&identity()));
    assert_draft_preserved(&fixture.world);
    finish_worker(&mut fixture);
}

#[test]
fn restored_window_does_not_clear_an_independent_failure_or_prevent_close() {
    let mut fixture = fixture();
    publish_f12(&mut fixture, true);
    fixture.schedule.run(&mut fixture.world);
    let id = take_mode(&fixture, Mode::Editing);
    fixture.world.resource_mut::<EmbeddedStatus>().error = Some("独立故障".into());
    reject_return(&fixture, 1, id);
    fixture.schedule.run(&mut fixture.world);
    assert_eq!(fixture.world.resource::<EmbeddedStatus>().error.as_deref(), Some("独立故障"));
    assert!(!crate::embedded_viewport::return_to_edit_before_close(&mut fixture.world));
    fixture.schedule.run(&mut fixture.world);
    reject_return(&fixture, 2, take_mode(&fixture, Mode::Editing));
    fixture.schedule.run(&mut fixture.world);
    assert!(fixture.control.is_cancelled());
    assert_draft_preserved(&fixture.world);
    finish_worker(&mut fixture);
}

#[test]
fn f12_stop_only_cannot_relaunch_a_worker_that_exits_in_the_same_frame() {
    let mut fixture = fixture();
    // 保留有效的编辑窗口及原构建选择，避免靠窗口缺失或取消标记掩盖重启。
    fixture.world.resource_mut::<ViewportGeometry>().parent_hwnd = 1;
    let selection = fixture.world.resource::<ViewportModeState>().revision;
    {
        let mut runtime = fixture.world.non_send_mut::<Runtime>();
        runtime.attempted_selection = selection;
        runtime.attempted_profile = Some(default());
    }
    publish_f12(&mut fixture, true);
    finish_worker(&mut fixture);
    fixture.schedule.run(&mut fixture.world);
    let status = fixture.world.resource::<EmbeddedStatus>();
    assert_eq!((status.completed, status.starts), (1, 0));
    assert!(!status.active && !status.playing);
    assert_draft_preserved(&fixture.world);
}

#[test]
fn f12_stop_only_is_consumed_during_and_on_ack_of_return_to_editing() {
    let mut fixture = fixture();
    fixture.world.resource_mut::<EmbeddedStatus>().pid = 0;
    publish_f12(&mut fixture, true);
    fixture.schedule.run(&mut fixture.world);
    let id = take_mode(&fixture, Mode::Editing);
    // 交接中只放行 F12，重复按下也不能给返回请求再排一份副本。
    publish_f12(&mut fixture, true);
    fixture.schedule.run(&mut fixture.world);
    assert!(!fixture.world.non_send::<Runtime>().pending_edit);
    publish_f12(&mut fixture, true);
    acknowledge_mode(&fixture, id, id, Mode::Editing);
    fixture.schedule.run(&mut fixture.world);
    let runtime = fixture.world.non_send::<Runtime>();
    assert!(runtime.waiting_mode.is_none() && !runtime.pending_play && !runtime.pending_edit);
    assert!(!fixture.world.resource::<EmbeddedStatus>().playing);
    assert!(fixture.commands.try_recv().is_err());
    assert_draft_preserved(&fixture.world);
    finish_worker(&mut fixture);
}

#[test]
fn fresh_f12_can_play_and_return_on_the_same_worker_after_real_mode_acknowledgements() {
    let mut fixture = fixture();
    {
        let mut status = fixture.world.resource_mut::<EmbeddedStatus>();
        status.playing = false;
        status.pid = 0; // 测试进程不申请原生前台激活。
    }
    fixture.world.init_resource::<StandaloneEditorMode>();
    for (stop_only, mode) in [(false, Mode::Playing), (true, Mode::Editing)] {
        publish_f12(&mut fixture, stop_only);
        fixture.schedule.run(&mut fixture.world);
        let id = take_mode(&fixture, mode);
        assert_eq!(fixture.world.resource::<EmbeddedStatus>().playing, stop_only);
        acknowledge_mode(&fixture, id, id, mode);
        fixture.schedule.run(&mut fixture.world);
        let status = fixture.world.resource::<EmbeddedStatus>();
        assert!(status.active && status.ready && status.world_id == 55);
        assert_eq!(status.playing, mode == Mode::Playing);
        assert_eq!(fixture.world.resource::<StandaloneEditorMode>().external_play_active(), status.playing);
        assert!(!fixture.world.resource::<EmbeddedAuthorInput>().blocked());
    }
    assert_draft_preserved(&fixture.world);
    finish_worker(&mut fixture);
}

#[test]
fn close_intent_times_out_with_full_control_queue_despite_continuing_status() {
    let mut fixture = fixture();
    // 普通控制帧占满唯一入口；返回编辑本身从未入队，因此旧mode_started预算不会启动。
    fixture.world.non_send::<Runtime>().active.as_ref().unwrap().sender
        .try_send(Outgoing::control(Message::SetOverlay { revision: 1, lines: Vec::new() })).unwrap();
    assert!(!crate::embedded_viewport::return_to_edit_before_close(&mut fixture.world));
    let started = fixture.world.non_send::<Runtime>().close_return_started.unwrap();
    for frame in 1..=3 {
        status(&fixture, frame);
        fixture.schedule.run(&mut fixture.world);
        assert!(!crate::embedded_viewport::return_to_edit_before_close(&mut fixture.world));
        let runtime = fixture.world.non_send::<Runtime>();
        assert_eq!(runtime.close_return_started, Some(started));
        assert!(runtime.pending_edit && runtime.waiting_mode.is_none() && runtime.mode_started.is_none());
        assert!(!fixture.control.is_cancelled());
        assert_eq!(fixture.world.resource::<EmbeddedStatus>().frames, frame);
    }
    // 只移动关闭时钟，不等待5秒；继续由真实drive处理Status和超时，不调用测试专用成功入口。
    fixture.world.non_send_mut::<Runtime>().close_return_started = Some(Instant::now() - Duration::from_secs(6));
    status(&fixture, 4);
    fixture.schedule.run(&mut fixture.world);
    assert!(fixture.control.is_cancelled());
    assert!(fixture.world.resource::<EmbeddedStatus>().playing, "停止意图不能伪造进程退出或Editing回执");
    assert_eq!(fixture.world.resource::<EmbeddedStatus>().frames, 4);
    assert!(fixture.world.non_send::<Runtime>().waiting_mode.is_none());
    let feedback_count = fixture.world.resource::<Messages<SavedPlayFeedback>>().len();
    status(&fixture, 5);
    fixture.schedule.run(&mut fixture.world);
    assert_eq!(fixture.world.resource::<Messages<SavedPlayFeedback>>().len(), feedback_count, "收口提示不能逐帧刷屏");
    assert_draft_preserved(&fixture.world);
    assert!(!crate::embedded_viewport::return_to_edit_before_close(&mut fixture.world));
    finish_worker(&mut fixture);
    assert!(crate::embedded_viewport::return_to_edit_before_close(&mut fixture.world));
    assert!(!crate::native_project_close::authorize_exit(&mut fixture.world, true));
    assert!(fixture.world.resource::<crate::native_project_close::NativeProjectCloseState>().active());
    assert_draft_preserved(&fixture.world);
}

#[test]
fn healthy_editing_ack_and_cancel_clear_close_budget_without_stopping_world() {
    let mut fixture = fixture();
    assert!(!crate::embedded_viewport::return_to_edit_before_close(&mut fixture.world));
    fixture.schedule.run(&mut fixture.world);
    let request_id = take_mode(&fixture, Mode::Editing);
    // 同一帧先采用可靠ACK，再检查过期时钟；健康的成功返回不能被迟到超时误杀。
    fixture.world.non_send_mut::<Runtime>().close_return_started = Some(Instant::now() - Duration::from_secs(6));
    acknowledge_mode(&fixture, request_id, request_id, Mode::Editing);
    fixture.schedule.run(&mut fixture.world);
    assert!(crate::embedded_viewport::return_to_edit_before_close(&mut fixture.world));
    assert!(!crate::native_project_close::authorize_exit(&mut fixture.world, true));
    crate::native_project_close::cancel_workspace_close(&mut fixture.world);
    assert!(!crate::native_project_close::authorize_exit(&mut fixture.world, false));
    crate::embedded_viewport::cancel_exit(&mut fixture.world);
    fixture.schedule.run(&mut fixture.world);
    let runtime = fixture.world.non_send::<Runtime>();
    assert!(runtime.close_return_started.is_none() && !runtime.close_return_requested);
    assert!(!fixture.control.is_cancelled());
    let game = fixture.world.resource::<EmbeddedStatus>();
    assert!(game.active && game.ready && !game.playing);
    assert_eq!((game.pid, game.world_id), (123, 55));
    assert_draft_preserved(&fixture.world);
    // 测试退出由拥有者显式收口，取消关闭本身没有停止该工作槽。
    fixture.release.send(()).unwrap();
    fixture.world.non_send_mut::<Runtime>().active.take().unwrap().thread.join().unwrap();
}
