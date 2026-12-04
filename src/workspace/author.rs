//! 原作者实例接入同窗口工程页；进程内仍只绑定一个工程，所有专业作者系统保持原装配。
use super::types::{AuthorEvent, HostEvent};
use crate::{user_preferences::Preferences, workspace_transport::Transport, workspace_ui::*};
use crate::native_project_close::{CloseTarget, NativeProjectCloseState};
use crate::project_settings::{OpenProjectSettings, ProjectSettingsSaved};
use bevy::{
    ecs::message::MessageCursor,
    prelude::*,
    window::{PrimaryWindow, WindowCloseRequested},
};

struct Bridge {
    transport: Transport<HostEvent, AuthorEvent>,
    #[cfg(unix)]
    frames: u32,
    #[cfg(unix)]
    ready: bool,
    #[cfg(windows)]
    frame_sent: Option<crate::workspace_window::StartupFrameSize>,
    closing: bool,
    saw_confirmation: bool,
    candidate: bool,
    #[cfg(windows)]
    frame_pacing_sent: Option<crate::editor_frame_pacing::FramePacingRequest>,
}

pub(crate) fn send_startup_failure(error: &str) {
    if !std::env::var_os("FEATHRISE_WORKSPACE_CANDIDATE").is_some_and(|value| value == "1") {
        return;
    }
    if let Ok(token) = std::env::var("FEATHRISE_WORKSPACE_TOKEN") {
        // 工程写租约等早期检查发生在作者ECS安装前，失败回执须在退出前写完。
        let _ = crate::workspace_transport::write_immediate(
            std::io::stdout().lock(), &token, AuthorEvent::Failed(error.into()),
        );
    }
}

pub(crate) fn install(
    app: &mut App,
    project: &crate::project::Project,
    preferences: &Preferences,
    preferences_error: Option<String>,
) -> Result<(), String> {
    if crate::workspace_window::EmbedTarget::from_env()?.is_none() {
        return Ok(());
    }
    // 内嵌作者默认只关闭当前工程；只有主窗口明确的退出请求才升级成退出编辑器。
    app.world_mut().resource_mut::<NativeProjectCloseState>().set_target(CloseTarget::Project);
    let token = std::env::var("FEATHRISE_WORKSPACE_TOKEN").map_err(|_| "内嵌作者缺少会话身份")?;
    let transport = Transport::new(std::io::stdin(), std::io::stdout(), token)?;
    // 工作台也采用作者启动时读取的快照，此时 cwd 已切到所打开的工程。
    let mut model = super::model(preferences, Some(project));
    if let Some(error) = preferences_error {
        model.status = error;
    }
    app.insert_resource(model)
        .add_plugins(WorkspaceUiPlugin)
        .add_plugins(crate::workspace_window::EmbeddedAuthorPlugin)
        .insert_non_send(Bridge {
            transport,
            #[cfg(unix)]
            frames: 0,
            #[cfg(unix)]
            ready: false,
            #[cfg(windows)]
            frame_sent: None,
            closing: false,
            saw_confirmation: false,
            candidate: true,
            #[cfg(windows)]
            frame_pacing_sent: None,
        })
        .add_systems(Update, receive.before(crate::native_play::request_exit))
        .add_systems(Last, send);
    #[cfg(feature = "validation")]
    if let Some(directory) = std::env::var_os("FEATHRISE_WORKSPACE_SMOKE_DIR") {
        let owned = std::path::PathBuf::from(directory)
            .canonicalize()
            .map_err(|error| format!("无法验证同窗口验收目录身份：{error}"))?;
        if !project.root.starts_with(owned.join("Projects")) {
            return Err("同窗口验收不得替用户已有工程确认关闭".into());
        }
        #[cfg(windows)]
        super::validation::install_occupied_capture(app, &owned, &project.root);
        crate::native_project_close::install_workspace_validation_close(app);
    }
    Ok(())
}

fn receive(world: &mut World) {
    for _ in 0..4 {
        let event = world.non_send::<Bridge>().transport.try_recv();
        let event = match event {
            Ok(Some(event)) => event,
            Ok(None) => break,
            Err(error) => {
                world.resource_mut::<WorkspaceModel>().status =
                    format!("主窗口通信已断开：{error}");
                break;
            }
        };
        match event {
            HostEvent::Model(mut model) => {
                let current = world.resource::<WorkspaceModel>();
                if model.project.as_ref().map(|project| &project.root)
                    != current.project.as_ref().map(|project| &project.root)
                {
                    continue;
                }
                // 本实例持有同一工程的最新保存名，父窗口尚未收到回执时不能覆盖它。
                model.project.clone_from(&current.project);
                sync_recent_name(&mut model);
                model.revision = current.revision.wrapping_add(1);
                if !model.busy && !model.status.is_empty() && (current.busy || current.status != model.status) {
                    // 从工程菜单提交后仍留在作者页，最终回执由现有工作台信息栏显示。
                    feathrise_editor_scene::workbench::show_workspace_status(world, &model.status);
                }
                world.insert_resource(model);
            }
            HostEvent::FillPath { field, value } => fill_path(world, field, value),
            event @ (HostEvent::RequestClose | HostEvent::RequestExitEditor) => {
                request_close(world, event.close_target().expect("关闭事件必须携带明确目标"));
            }
            HostEvent::CancelClose => crate::native_project_close::cancel_workspace_close(world),
            HostEvent::AbortCandidate => {
                if world.non_send::<Bridge>().candidate {
                    // 候选从未呈现/接收作者输入，无用户草稿；失败退役不触发旧工程保存。
                    world.write_message(AppExit::Success);
                }
            }
            HostEvent::Activate => {
                world.non_send_mut::<Bridge>().candidate = false;
                show_page(world, Page::Editor);
            }
        }
    }
}

fn request_close(world: &mut World, target: CloseTarget) {
    // 先撤回另一目标的旧choice/intent，再走原WindowCloseRequested和保存检查；不能借旧工程授权退出应用。
    world.resource_mut::<NativeProjectCloseState>().set_target(target);
    let mut bridge = world.non_send_mut::<Bridge>();
    bridge.closing = true;
    bridge.saw_confirmation = false;
    let mut windows = world.query_filtered::<Entity, With<PrimaryWindow>>();
    if let Ok(window) = windows.single(world) {
        world.write_message(WindowCloseRequested { window });
    }
}

fn sync_recent_name(model: &mut WorkspaceModel) {
    if let Some(project) = &model.project
        && let Some(recent) = model.recent.iter_mut().find(|recent| recent.path == project.root)
    {
        recent.name.clone_from(&project.name);
    }
}

fn send(
    world: &mut World,
    mut cursor: Local<MessageCursor<WorkspaceCommand>>,
    mut saved: Local<MessageCursor<ProjectSettingsSaved>>,
    mut pending_name: Local<Option<AuthorEvent>>,
) {
    let model = world.resource::<WorkspaceModel>();
    if let Some(project) = saved.read(world.resource::<Messages<ProjectSettingsSaved>>())
        .map(|saved| &saved.project)
        .filter(|saved| model.project.as_ref().is_some_and(|project| project.root == saved.root))
        .last()
        && model.project.as_ref().is_some_and(|active| active.name != project.name)
    {
        let (id, root, name) = (project.id.clone(), project.root.clone(), project.name.clone());
        let mut model = world.resource_mut::<WorkspaceModel>();
        if let Some(active) = &mut model.project {
            active.name.clone_from(&name);
        }
        sync_recent_name(&mut model);
        model.revision = model.revision.wrapping_add(1);
        *pending_name = Some(AuthorEvent::ProjectSettingsSaved { id, root, name });
    }
    let bridge = world.non_send::<Bridge>();
    if !bridge.candidate && let Some(event) = pending_name.as_ref()
        && bridge.transport.try_send(event.clone()).is_ok()
    {
        *pending_name = None; // 队列短时间满载时保留最新回执，下一帧重新发送。
    }
    let commands: Vec<_> = cursor
        .read(world.resource::<Messages<WorkspaceCommand>>())
        .take(4)
        .cloned()
        .collect();
    for command in commands {
        if matches!(command, WorkspaceCommand::SetStartupScene) {
            crate::native_project_menu::save_startup_from_workspace(world);
            continue;
        }
        if matches!(command, WorkspaceCommand::OpenProjectSettings) {
            if !world.non_send::<Bridge>().candidate {
                world.write_message(OpenProjectSettings);
            }
            continue;
        }
        if matches!(command, WorkspaceCommand::ExportProject) {
            world.write_message(crate::project_export::messages::OpenExportDialog);
            continue;
        }
        if matches!(command, WorkspaceCommand::OpenPlugins) {
            // 插件作者会话属于当前工程实例；菜单意图在作者侧消费，不让父宿主另开一套管理器。
            crate::native_plugins::management::open_from_workspace(world);
            continue;
        }
        if let Err(error) = world
            .non_send::<Bridge>()
            .transport
            .try_send(AuthorEvent::Command(command))
        {
            world.resource_mut::<WorkspaceModel>().status = error;
        }
    }
    let status = world.get_resource::<crate::workspace_window::EmbeddedAuthorStatus>();
    #[cfg(unix)]
    let ready = status.is_some_and(|status| status.ready);
    #[cfg(windows)]
    let startup = status.filter(|status| status.ready).and_then(|status| status.hwnd.zip(status.startup_frame));
    let error = status.and_then(|status| status.error.clone());
    let close = world.resource::<NativeProjectCloseState>();
    let confirmation = close.active();
    let close_target = close.target();
    #[cfg(windows)]
    let frame_pacing = world.get_resource::<feathrise_editor_core::EditorSettings>()
        .map(|settings| crate::editor_frame_pacing::FramePacingRequest::new(
            settings, crate::build_process::project_build_active()));
    let mut bridge = world.non_send_mut::<Bridge>();
    #[cfg(unix)]
    { bridge.frames = bridge.frames.saturating_add(1); }
    if let Some(error) = error {
        let _ = bridge.transport.try_send(AuthorEvent::Failed(error));
    } else {
        #[cfg(windows)]
        if bridge.candidate && let Some((hwnd, frame)) = startup
            && bridge.frame_sent != Some(frame)
            && bridge.transport.try_send(AuthorEvent::Ready { hwnd, frame }).is_ok()
        {
            bridge.frame_sent = Some(frame);
        }
        #[cfg(unix)]
        if ready && bridge.frames > 3 && !bridge.ready {
            let event = AuthorEvent::ReadySurface { session: std::env::var("FEATHRISE_WORKSPACE_TOKEN").unwrap_or_default() };
            if bridge.transport.try_send(event).is_ok() { bridge.ready = true; }
        }
    }
    if bridge.closing {
        bridge.saw_confirmation |= confirmation;
        if bridge.saw_confirmation && !confirmation {
            if bridge
                .transport
                .try_send(AuthorEvent::CloseCancelledFor { target: close_target })
                .is_ok()
            {
                bridge.closing = false;
                bridge.saw_confirmation = false;
            }
        }
    }
    // 开关或日常上限修改也通知父窗口。队列满时只在后续帧重试当前值，不回放旧设置。
    #[cfg(windows)]
    if let Some(current) = frame_pacing
        && bridge.frame_pacing_sent != frame_pacing
        && bridge.transport.try_send(AuthorEvent::FramePacing(current)).is_ok()
    {
        bridge.frame_pacing_sent = frame_pacing;
    }
}

#[cfg(test)]
mod close_target_tests {
    use super::*;
    use bevy::ecs::system::RunSystemOnce;

    #[test]
    fn host_target_is_adopted_before_original_window_close_and_upgrade_restarts_confirmation() {
        let mut world = World::new();
        world.init_resource::<NativeProjectCloseState>();
        world.init_resource::<WorkspaceModel>();
        world.init_resource::<Messages<WindowCloseRequested>>();
        world.init_resource::<Messages<WorkspaceCommand>>();
        world.init_resource::<Messages<ProjectSettingsSaved>>();
        world.init_resource::<Messages<feathrise_editor_scene::standalone::SavedPlayFeedback>>();
        let window = world.spawn((Window::default(), PrimaryWindow)).id();
        world.insert_non_send(Bridge {
            transport: Transport::new(std::io::empty(), std::io::sink(), "close-target-fixture".into()).unwrap(),
            #[cfg(unix)]
            frames: 0,
            #[cfg(unix)]
            ready: false,
            #[cfg(windows)]
            frame_sent: None,
            closing: false, saw_confirmation: false, candidate: false,
            #[cfg(windows)]
            frame_pacing_sent: None,
        });

        request_close(&mut world, CloseTarget::Project);
        assert_eq!(world.resource::<NativeProjectCloseState>().target(), CloseTarget::Project);
        assert!(!crate::native_project_close::authorize_exit(&mut world, true));
        world.run_system_once(send).unwrap();
        assert!(world.non_send::<Bridge>().saw_confirmation,
            "确认观察来自原关闭状态，不直接写已确认标志");

        request_close(&mut world, CloseTarget::Editor);
        assert_eq!(world.resource::<NativeProjectCloseState>().target(), CloseTarget::Editor);
        assert!(world.non_send::<Bridge>().closing);
        assert!(!world.non_send::<Bridge>().saw_confirmation,
            "升级目标必须等待新确认，不沿用旧Project的观察回执");
        assert!(!crate::native_project_close::authorize_exit(&mut world, false));
        let mut cursor = MessageCursor::<WindowCloseRequested>::default();
        let requests = cursor.read(world.resource::<Messages<WindowCloseRequested>>()).map(|request| request.window).collect::<Vec<_>>();
        assert_eq!(requests, [window, window], "两种目标都必须经过原窗口关闭事务");
    }
}
