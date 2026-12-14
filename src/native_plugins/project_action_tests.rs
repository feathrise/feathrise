//! 插件确认的原输入和回执路径。测试只观察顶栏请求槽，不构建或拉起游戏进程。

use super::*;
use crate::native_plugins::types::CONFIRM_PLAY;
use feathrise_editor_core::ProjectLaunchSettings;
use feathrise_editor_scene::standalone::StandaloneEditorMode;
use feathrise_plugin_api::{Action, ToolHandoff, Workbench};

fn setup() -> (
    App,
    async_channel::Sender<Event>,
    async_channel::Receiver<Job>,
) {
    let (mut app, events, jobs) = fixture();
    app.init_resource::<StandaloneEditorMode>()
        .init_resource::<ProjectLaunchSettings>();
    let mut state = app.world_mut().resource_mut::<NativeTools>();
    let tool = state.tools.get_mut(&0).unwrap();
    tool.snapshot.workbench = Some(Workbench {
        primary: vec![CONFIRM_PLAY.into()],
        ..default()
    });
    tool.snapshot.actions.push(Action {
        id: CONFIRM_PLAY.into(),
        label: "确认试玩".into(),
        enabled: true,
    });
    app.world_mut()
        .resource_mut::<VegetationPresetEditorState>()
        .active_tab = PresetWorkspaceTab::Domain("fixture.equipment", 1);
    app.update();
    (app, events, jobs)
}

fn request(action: &str) -> Request {
    Request::Action {
        document: 1,
        action: action.into(),
        value: String::new(),
    }
}

fn confirm(app: &mut App, revision: u64, visible: bool) {
    let mut layout = ComputedNode::default();
    layout.size = Vec2::new(82., 25.);
    let button = app
        .world_mut()
        .spawn((
            ToolButton {
                index: 0,
                action: UiAction::Request(request(CONFIRM_PLAY)),
            },
            WorkbenchActionRevision(revision),
            layout,
            EditorButtonClick::triggered(),
            if visible {
                InheritedVisibility::VISIBLE
            } else {
                InheritedVisibility::HIDDEN
            },
        ))
        .id();
    app.update();
    app.world_mut().despawn(button);
}

fn result(app: &App) -> Snapshot {
    let mut snapshot = app.world().resource::<NativeTools>().tools[&0]
        .snapshot
        .clone();
    snapshot.revision += 1;
    snapshot.tabs[0].dirty = false;
    snapshot.tabs[0].saved_sequence += 1;
    snapshot
}

fn deliver(app: &mut App, events: &async_channel::Sender<Event>, job: Job, snapshot: Snapshot) {
    events
        .try_send(Event::Updated {
            index: 0,
            sequence: job.sequence,
            request: job.request,
            activate: job.activate,
            snapshot: Ok(snapshot),
        })
        .unwrap();
    app.update();
}

fn pending(app: &App) -> Option<u64> {
    app.world()
        .resource::<StandaloneEditorMode>()
        .pending_launch_revision()
}

#[test]
fn only_a_visible_confirmation_with_a_real_save_receipt_enters_the_toolbar() {
    let (mut app, events, jobs) = setup();
    click(&mut app, 0, UiAction::Request(request("set_player_play")));
    let first = result(&app);
    deliver(&mut app, &events, jobs.try_recv().unwrap(), first);
    assert_eq!(pending(&app), None, "提示动作即使返回保存序号也不能启动");
    click(&mut app, 0, UiAction::Request(request(CONFIRM_PLAY)));
    confirm(&mut app, 1, true);
    confirm(&mut app, 2, false);
    assert!(
        jobs.try_recv().is_err(),
        "列表、旧版本和不可见按钮不能代替确认"
    );
    confirm(&mut app, 2, true);
    assert_eq!(pending(&app), None);
    let snapshot = result(&app);
    deliver(&mut app, &events, jobs.try_recv().unwrap(), snapshot);
    assert_eq!(pending(&app), Some(1));
    confirm(&mut app, 3, true);
    assert!(jobs.try_recv().is_err());
    assert_eq!(pending(&app), Some(1), "重复确认不能取消已经进入的启动");
}

#[test]
fn stale_or_unrelated_receipts_do_not_launch() {
    for case in [
        "旧保存",
        "未保存",
        "错误",
        "换文档",
        "交接",
        "切出又返回",
        "更新编辑",
        "旧回执",
        "切模式",
    ] {
        let (mut app, events, jobs) = setup();
        confirm(&mut app, 1, true);
        let mut job = jobs.try_recv().unwrap();
        let mut snapshot = result(&app);
        match case {
            "旧保存" => snapshot.tabs[0].saved_sequence = 0,
            "未保存" => snapshot.tabs[0].dirty = true,
            "错误" => snapshot.error = Some("保存失败".into()),
            "换文档" => snapshot.active = 0,
            "交接" => {
                snapshot.handoff = Some(ToolHandoff {
                    target: "another".into(),
                    edits: vec![],
                })
            }
            "切出又返回" => app
                .world_mut()
                .resource_mut::<VegetationPresetEditorState>()
                .touch_ui(),
            "更新编辑" => {
                app.world_mut()
                    .resource_mut::<NativeTools>()
                    .tools
                    .get_mut(&0)
                    .unwrap()
                    .send(
                        Request::Edit {
                            document: 1,
                            field: "name".into(),
                            value: "改名".into(),
                        },
                        false,
                    )
                    .unwrap();
            }
            "旧回执" => job.sequence -= 1,
            "切模式" => {
                app.world_mut()
                    .resource_mut::<ProjectLaunchSettings>()
                    .preview = true
            }
            _ => unreachable!(),
        }
        deliver(&mut app, &events, job, snapshot);
        assert_eq!(pending(&app), None, "{case}");
    }
}

#[test]
fn dependency_rejection_keeps_the_session_and_draft_editable() {
    let (mut app, events, jobs) = setup();
    confirm(&mut app, 1, true);
    let job = jobs.try_recv().unwrap();
    events
        .try_send(Event::PlayBlocked {
            index: 0,
            sequence: job.sequence,
            error: "工程缺少运行端依赖".into(),
        })
        .unwrap();
    app.update();
    let tool = &app.world().resource::<NativeTools>().tools[&0];
    assert!(tool.fault.is_none() && !tool.busy() && tool.snapshot.tabs[0].dirty);
    assert!(tool.snapshot.status.contains("运行端依赖"));
    assert_eq!(pending(&app), None);
    confirm(&mut app, 1, true);
    assert!(jobs.try_recv().is_ok());
}
