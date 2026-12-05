//! 演出文档发出导出意图，宿主使用本工程自己的运行程序摄影。游戏保存和作者预览不共用此会话。
mod ui;
mod worker;
use crate::{
    build_process::BuildControl,
    folder_picker::FolderPicker,
    project::Project,
    project_log::{LogDecoder, LogSource, LogTaskKind, ProjectLogChannel, ProjectLogSink},
};
use bevy::prelude::*;
use bevy::tasks::{IoTaskPool, Task, futures::check_ready};
use feathrise_cinematic::movie::{MovieChoicePrompt, MovieSettings};
use feathrise_editor_documents_model::cinematic_export::OpenCinematicExport;
use std::{
    path::PathBuf,
    sync::{Arc, Mutex},
    time::{Duration, Instant},
};

pub(crate) use ui::MovieLogHost;

#[derive(Clone)]
struct Options {
    asset: PathBuf,
    root: PathBuf,
    output: PathBuf,
    scene: Option<String>,
    settings: MovieSettings,
    ffmpeg: Option<PathBuf>,
    sound: Option<PathBuf>,
    replace: bool,
}
struct Running {
    control: BuildControl,
    worker: std::thread::JoinHandle<Result<ExportResult, String>>,
    progress: Arc<Mutex<Phase>>,
    cancel_requested: bool,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
enum Phase {
    #[default]
    Check,
    Build,
    Load,
    Capture { frames: u64, total: u64 },
    Encode { frames: u64, total: u64 },
    Publish,
}

type Report = Arc<dyn Fn(Phase) + Send + Sync>;

#[derive(Debug)]
enum ExportResult {
    Written { path: PathBuf, frames: u64 },
    Choice(MovieChoicePrompt),
}

enum Finished {
    Export(ExportResult),
    Failed(String),
    Cancelled,
}

struct MovieTask {
    options: Options,
    started: Instant,
    phase: Phase,
    log: Option<ProjectLogSink>,
    finished: Option<(Duration, Finished)>,
    revealing: Option<Task<Result<(), String>>>,
    reveal_error: Option<String>,
}

impl MovieTask {
    fn outcome(&self) -> Option<&Finished> {
        self.finished.as_ref().map(|(_, outcome)| outcome)
    }

    fn choice(&self) -> Option<&MovieChoicePrompt> {
        match self.outcome() {
            Some(Finished::Export(ExportResult::Choice(prompt))) => Some(prompt),
            _ => None,
        }
    }
}

#[derive(Resource)]
pub(crate) struct MoviePanel {
    project: Project,
    target: PathBuf,
    document: Option<OpenCinematicExport>,
    form_error: String,
    advanced: bool,
    replace: bool,
    logs_open: bool,
    task: Option<MovieTask>,
    running: Option<Running>,
}

#[derive(Default)]
struct MovieOutputPicker(Option<FolderPicker>);

impl MoviePanel {
    pub(crate) fn captures_input(&self) -> bool {
        self.document.is_some()
    }

    pub(crate) fn shows_log(&self) -> bool {
        self.captures_input() && self.task.is_some() && self.logs_open
    }
}

pub(crate) struct CinematicMoviePlugin(pub Project, pub PathBuf);
impl Plugin for CinematicMoviePlugin {
    fn build(&self, app: &mut App) {
        app.add_message::<OpenCinematicExport>()
            .init_non_send::<MovieOutputPicker>()
            .insert_resource(MoviePanel {
                project: self.0.clone(),
                target: self.1.clone(),
                document: None,
                form_error: String::new(),
                advanced: false,
                replace: false,
                logs_open: false,
                task: None,
                running: None,
            })
            .add_systems(
                Update,
                (
                    ui::open,
                    ui::actions,
                    ui::poll_picker,
                    ui::scroll,
                    ui::select_choice,
                    poll,
                    ui::choice_buttons,
                    ui::refresh,
                    ui::refresh_task,
                )
                    .chain()
                    .after(bevy::text::apply_text_edits)
                    .after(crate::project_export::ExportInput)
                    .before(crate::window_chrome::ChromeInput)
                    .before(crate::workspace_ui::WorkspaceUiSet::Input)
                    .before(crate::viewport_mode::ViewportModeInput)
                    .before(feathrise_editor_ui::EditorUiSystemSet::NumericInput)
                    .before(feathrise_editor_core::SceneEditorSystemSet::Input),
            );
    }
}
fn launch(state: &mut MoviePanel, options: Options, channel: Option<&ProjectLogChannel>) {
    let project = state.project.clone();
    let target = state.target.clone();
    let log = channel.map(|channel| channel.begin_task(LogTaskKind::Movie));
    let control = log.clone().map_or_else(BuildControl::default, BuildControl::with_log);
    let worker_control = control.clone();
    let progress = Arc::new(Mutex::new(Phase::Check));
    let worker_progress = progress.clone();
    let report: Report = Arc::new(move |phase| {
        *worker_progress.lock().unwrap_or_else(std::sync::PoisonError::into_inner) = phase;
    });
    let worker_options = options.clone();
    state.form_error.clear();
    state.logs_open &= state.task.is_some();
    let mut task = MovieTask {
        options,
        started: Instant::now(),
        phase: Phase::Check,
        log,
        finished: None,
        revealing: None,
        reveal_error: None,
    };
    // 构建和编码要阻塞等子进程，单个导出工作线程不占用编辑器用于读取地图与资产的 Bevy IO 池。
    let spawned = std::thread::Builder::new()
        .name("cinematic-movie".into())
        .spawn(move || {
            let result = worker::export(project, target, worker_options, &worker_control, &report);
            if let Err(error) = &result
                && let Some(log) = worker_control.log_sink()
            {
                // 任务摘要只展示原因，完整多行诊断继续走公共日志的解码和有界缓存。
                let mut decoder = LogDecoder::new(Some(log), LogSource::Build);
                decoder.write(error.as_bytes());
                decoder.finish();
            }
            result
        });
    match spawned {
        Ok(worker) => state.running = Some(Running { control, worker, progress, cancel_requested: false }),
        Err(error) => {
            task.finished = Some((task.started.elapsed(), Finished::Failed(format!("无法启动影片导出：{error}"))));
        }
    }
    state.task = Some(task);
}

fn poll(mut state: ResMut<MoviePanel>) {
    // 定位属于当前成功回执。关闭回执后，迟到的系统结果不会写入下一次导出。
    if let Some(task) = state.bypass_change_detection().task.as_mut()
        && let Some(result) = task.revealing.as_mut().and_then(check_ready)
    {
        task.revealing = None;
        task.reveal_error = result.err();
        state.set_changed();
    }
    let Some(job) = &state.running else {
        return;
    };
    // 先观察完成，再读阶段，避免把刚发生的写入错误归到上一次编码进度。
    let finished = job.worker.is_finished();
    // 进度只占一个快照，过时的逐帧计数自然被覆盖。编辑器帧绝不等待后台持锁。
    let phase = job.progress.try_lock().ok().map(|phase| *phase);
    if let Some(phase) = phase
        && state.task.as_ref().is_some_and(|task| task.phase != phase)
    {
        state.task.as_mut().unwrap().phase = phase;
    }
    if finished {
        let job = state.running.take().unwrap();
        let result = job
            .worker
            .join()
            .unwrap_or_else(|_| Err("影片导出线程意外退出".into()));
        let outcome = match result {
            Ok(result) => Finished::Export(result),
            // 旧 SDK 等协议错误也会终止进程。只有作者明确发出的取消才显示取消回执。
            Err(_) if job.cancel_requested && !job.control.cleanup_failed() => Finished::Cancelled,
            Err(error) => Finished::Failed(error),
        };
        state.logs_open |= matches!(outcome, Finished::Failed(_));
        let task = state.task.as_mut().unwrap();
        task.finished = Some((task.started.elapsed(), outcome));
    }
}
pub(crate) fn ready_to_exit(world: &mut World) -> bool {
    if let Some(picker) = world.get_non_send::<MovieOutputPicker>().and_then(|state| state.0.as_ref()) {
        // 原关闭事务授权后，等待系统对话框归还窗口再退出。
        picker.cancel();
        return false;
    }
    if let Some(state) = world.get_resource::<MoviePanel>()
        && let Some(job) = &state.running
    {
        job.control.cancel();
        return false;
    }
    true
}
