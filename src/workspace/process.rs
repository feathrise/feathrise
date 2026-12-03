//! 精确拥有当前作者与一个候选实例；仅低频控制跨进程，原作者数据完全留在各自World。
use super::types::{AuthorEvent, HostEvent};
use crate::{project::Project, workspace_transport::Transport};
use std::{
    path::Path,
    process::{Child, Command, ExitStatus, Stdio},
    time::{Instant, SystemTime, UNIX_EPOCH},
};

pub(super) struct AuthorProcess {
    pub child: Child,
    pub project: Project,
    pub transport: Transport<AuthorEvent, HostEvent>,
    pub hwnd: Option<usize>,
    #[cfg(windows)]
    pub startup_frame: Option<crate::workspace_window::StartupFrameSize>,
    pub started: Instant,
    pub exit_status: Option<ExitStatus>,
    pub model_revision: u64,
    #[cfg(windows)]
    pub frame_pacing: Option<crate::editor_frame_pacing::FramePacingRequest>,
    #[cfg(unix)]
    pub surface: crate::portable_author::HostSession,
    #[cfg(unix)]
    pub surface_ready: bool,
}

impl AuthorProcess {
    pub fn spawn(project: Project, target_override: Option<&Path>, parent: usize, preferences_file: &Path) -> Result<Self, String> {
        // 切工程时重新取当前工程的target，不把编辑器或上一个工程的默认缓存传下去。
        let target = crate::writable_paths::project_target(&project.root, target_override)?;
        let token = format!(
            "{}-{}",
            std::process::id(),
            SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .map_err(|e| e.to_string())?
                .as_nanos()
        );
        let mut command = Command::new(std::env::current_exe().map_err(|e| e.to_string())?);
        // 目录变更在整次重启时生效。切换工程时，新作者继续读宿主已采用的同一份设置。
        command.env("FEATHRISE_PREFERENCES_FILE", preferences_file);
        #[cfg(unix)]
        let surface = crate::portable_author::HostSession::new(&token)?;
        command
            .args(["--native-editor", "--project"])
            .arg(&project.root)
            .arg("--target-dir")
            .arg(&target)
            .env("NEW_EDITOR_MANAGED_INSTANCE", "1")
            .env(
                "FEATHRISE_WORKSPACE_PARENT_PID",
                std::process::id().to_string(),
            )
            .env("FEATHRISE_WORKSPACE_CANDIDATE", "1")
            .env("FEATHRISE_WORKSPACE_TOKEN", &token)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::inherit());
        #[cfg(windows)]
        command.env("FEATHRISE_WORKSPACE_PARENT_HWND", parent.to_string());
        #[cfg(unix)]
        surface.configure(&mut command, parent);
        if let Some(work) = std::env::var_os("FEATHRISE_WORKSPACE_SMOKE_DIR") {
            // 仅显式自有工程有限验收启用原作者/游戏夹具；每个实际实例使用不同报告目录。
            static INSTANCE: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
            let index = INSTANCE.fetch_add(1, std::sync::atomic::Ordering::Relaxed) + 1;
            let work = std::path::PathBuf::from(work);
            command
                .env(
                    "NEW_EDITOR_NATIVE_SMOKE_DIR",
                    work.join(format!("editor-{index}")),
                )
                .env_remove("NEW_EDITOR_NATIVE_SMOKE_SAVE")
                .env_remove("NEW_EDITOR_NATIVE_SMOKE_PLAY")
                .env_remove("NEW_EDITOR_GAME_SMOKE_DIR");
            if index == 1 {
                command
                    .env("NEW_EDITOR_NATIVE_SMOKE_SAVE", "1")
                    .env("NEW_EDITOR_NATIVE_SMOKE_PLAY", "1")
                    .env("NEW_EDITOR_GAME_SMOKE_DIR", work.join("game-f12"));
            }
        }
        #[cfg(all(feature = "validation", windows))]
        crate::window_chrome::preview_validation::capture_author_stderr(&mut command, &project.root)?;
        let mut child = command
            .spawn()
            .map_err(|e| format!("无法准备工程工作台：{e}"))?;
        let reader = child.stdout.take().ok_or("没有取得作者回执通道")?;
        let writer = child.stdin.take().ok_or("没有取得作者控制通道")?;
        match Transport::new(reader, writer, token) {
            Ok(transport) => Ok(Self {
                child,
                project,
                transport,
                hwnd: None,
                #[cfg(windows)]
                startup_frame: None,
                started: Instant::now(),
                exit_status: None,
                model_revision: 0,
                #[cfg(windows)]
                frame_pacing: None,
                #[cfg(unix)]
                surface,
                #[cfg(unix)]
                surface_ready: false,
            }),
            Err(error) => {
                // 通道未建立、作者仍隐藏且没有用户输入，仅终止刚创建的这一候选。
                let _ = child.kill();
                let _ = child.try_wait();
                Err(error)
            }
        }
    }

    pub fn send(&self, event: HostEvent) -> Result<(), String> {
        self.transport.try_send(event)
    }

    pub fn startup_stopped(&self) -> bool {
        self.exit_status.is_some() || self.transport.read_ended()
    }

    pub fn ready(&self, parent: usize) -> bool {
        if self.startup_stopped() { return false; }
        #[cfg(windows)]
        { self.hwnd.zip(self.startup_frame).is_some_and(|(child, frame)|
            crate::workspace_window::startup_frame_matches(parent, child, frame)) }
        #[cfg(unix)]
        { let _ = parent; self.surface_ready && self.surface.ready() }
    }

    pub fn activate(&mut self, world: &mut bevy::prelude::World, parent: usize) -> Result<(), String> {
        #[cfg(windows)]
        { let _ = world; crate::workspace_window::activate_child(parent, self.child.id(), self.hwnd.ok_or("候选窗口尚未就绪")?) }
        #[cfg(unix)]
        { let _ = parent; crate::portable_author::host::activate(&mut self.surface, world) }
    }
}

pub(super) fn open_job(
    command: crate::workspace_ui::WorkspaceCommand,
) -> super::resources::OpenJob {
    use crate::workspace_ui::WorkspaceCommand;
    let control = crate::build_process::BuildControl::default();
    let check = control.clone();
    let (sender, result) = std::sync::mpsc::sync_channel(1);
    let worker = std::thread::spawn(move || {
        let result = (|| {
            check.check()?;
            let root = match command {
                WorkspaceCommand::Open(root) => root,
                WorkspaceCommand::Create {
                    parent,
                    name,
                    game_view,
                } => {
                    let destination =
                        crate::project_creation::destination(&parent.to_string_lossy(), &name)?;
                    let root = crate::project_template::create_empty_with_control(
                        &destination,
                        &name,
                        &crate::project_template_root(),
                        &check,
                        game_view,
                    )?;
                    // 只有显式同窗口验收且本轮独占的刚创建工程才安装中性夹具；普通新建仍为空。
                    #[cfg(all(feature = "validation", windows))]
                    super::validation::prepare_created(&root, &name)?;
                    root
                }
                _ => return Err("不是工程打开请求".into()),
            };
            let project = crate::project::open_for_editor(&root)?;
            feathrise_project::ProjectScenes::load_with_check(
                &project.context.asset_roots[0],
                || check.check(),
            )?;
            check.check()?;
            Ok(project)
        })();
        let _ = sender.send(result);
    });
    super::resources::OpenJob {
        worker,
        result,
        control,
    }
}

pub(super) fn save_preferences(
    preferences: crate::user_preferences::Preferences,
) -> super::resources::PreferencesJob {
    update_preferences(preferences, crate::user_preferences::Preferences::save)
}

pub(super) fn update_preferences(
    mut preferences: crate::user_preferences::Preferences,
    update: impl FnOnce(&mut crate::user_preferences::Preferences) -> Result<(), String> + Send + 'static,
) -> super::resources::PreferencesJob {
    let (sender, result) = std::sync::mpsc::sync_channel(1);
    let worker = std::thread::spawn(move || {
        let result = update(&mut preferences).map(|()| preferences);
        let _ = sender.send(result);
    });
    super::resources::PreferencesJob { worker, result }
}

#[cfg(all(test, windows))]
mod tests {
    use super::*;
    use crate::workspace_ui::WorkspaceCommand;
    use std::{fs, path::PathBuf};

    fn project_creation_fixture() -> PathBuf {
        let root = std::env::temp_dir().join(format!(
            "feathrise-create-job-{}",
            bevy::asset::uuid::Uuid::new_v4(),
        ));
        fs::create_dir(&root).unwrap();
        root
    }

    fn create_job(parent: PathBuf) -> Result<Project, String> {
        let job = open_job(WorkspaceCommand::Create {
            parent,
            name: "中文 工程".into(),
            game_view: feathrise_runtime::GameView::FixedTopDown,
        });
        let result = job.result.recv_timeout(std::time::Duration::from_secs(30));
        if result.is_err() {
            job.control.cancel();
        }
        job.worker.join().unwrap();
        result.unwrap()
    }

    #[test]
    fn create_job_opens_a_project_in_a_quoted_missing_parent() {
        let root = project_creation_fixture();
        let parent = root.join("作者 目录").join("新建 父目录");
        let result = create_job(format!("\"{}\"", parent.display()).into());
        let created = parent.join("中文 工程");
        let reopened = crate::project::open(&created);
        let scenes = feathrise_project::ProjectScenes::load(&created.join("assets"));
        // 仅删除本轮创建且核对过真实父目录的UUID夹具。
        let actual = root.canonicalize().unwrap();
        assert_eq!(actual.parent(), Some(std::env::temp_dir().canonicalize().unwrap().as_path()));
        fs::remove_dir_all(actual).unwrap();
        let project = result.unwrap();
        assert!(project.same_session(&reopened.unwrap()));
        assert!(scenes.unwrap().entries.is_empty());
    }

    #[test]
    fn create_job_rejects_a_junction_before_creating_a_nested_parent() {
        use std::os::windows::process::CommandExt;
        let root = project_creation_fixture();
        let redirected = root.join("other-project");
        let junction = root.join("alias");
        fs::create_dir(&redirected).unwrap();
        fs::write(redirected.join("author.txt"), b"author bytes").unwrap();
        // 用真实Windows联接验证生产任务拒绝目录别名，两端都在本轮夹具内。
        let status = Command::new("cmd").args(["/D", "/C"])
            .raw_arg(format!("mklink /J \"{}\" \"{}\"", junction.display(), redirected.display()))
            .creation_flags(0x0800_0000).output().unwrap();
        assert!(status.status.success(), "无法创建联接夹具：{status:?}");
        let result = create_job(junction.join("not-yet-created"));
        let created_elsewhere = redirected.join("not-yet-created").exists();
        let author_bytes = fs::read(redirected.join("author.txt")).unwrap();
        fs::remove_dir(junction).unwrap();
        let actual = root.canonicalize().unwrap();
        assert_eq!(actual.parent(), Some(std::env::temp_dir().canonicalize().unwrap().as_path()));
        fs::remove_dir_all(actual).unwrap();
        assert!(result.unwrap_err().contains("junction"));
        assert!(!created_elsewhere, "校验失败前不应在联接目标创建目录");
        assert_eq!(author_bytes, b"author bytes");
    }
}
