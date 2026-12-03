//! 无工程窗口的设置目录验收。原设置按钮完成提交，第二次启动核对位置及两类设置的读回。

use super::{
    WorkspaceCommand, WorkspaceModel, WorkspaceUiSet,
    components::{Action, Input},
};
use crate::{
    user_preferences::{Location, read_optional},
    workspace_window::has_workbench_pixels,
};
use bevy::{
    ecs::system::RunSystemOnce,
    prelude::*,
    render::view::screenshot::{Screenshot, ScreenshotCaptured, save_to_disk},
    text::EditableText,
};
use feathrise_editor_core::{EditorSettings, SceneEditorSystemSet};
use feathrise_editor_scene::workbench::WorkbenchHostPageState;
use feathrise_editor_ui::EditorButtonClick;
use std::{
    path::{Path, PathBuf},
    time::{Duration, Instant},
};

const TARGET: &str = "自定义设置";

#[derive(Resource)]
pub(crate) struct SettingsDirectoryValidation {
    root: PathBuf,
    reopen: bool,
    submitted: bool,
    screenshot_requested: bool,
    next_capture: Instant,
    captured: bool,
    quitting: bool,
    started: Instant,
}

impl SettingsDirectoryValidation {
    pub(crate) fn prepare(has_project: bool) -> Result<Option<Self>, String> {
        let Some(root) =
            std::env::var_os("FEATHRISE_SETTINGS_DIRECTORY_VALIDATION_DIR").map(PathBuf::from)
        else {
            return Ok(None);
        };
        let executable = std::env::current_exe().map_err(|error| error.to_string())?;
        let program_dir = canonical(&executable.with_file_name(""))?;
        let root = canonical(&root)?;
        if has_project
            || root.parent() != Some(program_dir.as_path())
            || read_optional(&root.join(".settings-directory-owner"))?.as_deref()
                != Some(b"feathrise-settings-directory-v1")
        {
            return Err("设置目录验收要求无工程窗口及程序旁本轮独占夹具".into());
        }
        let prefs = std::env::var_os("FEATHRISE_PREFERENCES_FILE")
            .map(PathBuf::from)
            .ok_or("必须隔离个人设置")?;
        let plugins = std::env::var_os("FEATHRISE_VALIDATION_GLOBAL_PLUGINS")
            .map(PathBuf::from)
            .ok_or("必须隔离全局插件")?;
        if canonical(&prefs)? != root.join("editor.json")
            || canonical(&plugins)? != root.join("plugins")
            || read_optional(&plugins.join(".feathrise-plugin-fixture-owner"))?.as_deref()
                != Some(b"feathrise-single-binary-validation-v1")
        {
            return Err("设置目录验收的个人设置或插件不属于本轮夹具".into());
        }
        let reopen = std::env::var_os("FEATHRISE_SETTINGS_DIRECTORY_REOPEN").is_some();
        if root
            .join("before-restart.png")
            .try_exists()
            .map_err(|error| error.to_string())?
            != reopen
            || root.join("after-restart.png").exists()
        {
            return Err("先完成本轮首次运行，重开不得覆盖已有截图".into());
        }
        Ok(Some(Self {
            root,
            reopen,
            submitted: false,
            screenshot_requested: false,
            next_capture: Instant::now(),
            captured: false,
            quitting: false,
            started: Instant::now(),
        }))
    }

    pub(crate) fn preferences_file(&self) -> PathBuf {
        self.root.join("editor.json")
    }

    pub(crate) fn verify_selection(&self, location: &Location) -> Result<(), String> {
        let pending = location
            .pending_directory()
            .map(|path| canonical(&path))
            .transpose()?;
        if location.current_file()? != self.preferences_file()
            || pending != self.reopen.then(|| self.root.join(TARGET))
        {
            return Err("验收只允许从独占默认目录切换到本轮目标".into());
        }
        Ok(())
    }

    pub(crate) fn install(self, app: &mut App) {
        app.insert_resource(self)
            .add_systems(
                Update,
                input
                    .after(feathrise_editor_ui::update_editor_button_clicks)
                    .before(WorkspaceUiSet::Input)
                    .before(SceneEditorSystemSet::Input),
            )
            .add_systems(Last, verify);
    }
}

fn canonical(path: &Path) -> Result<PathBuf, String> {
    path.canonicalize()
        .map_err(|error| format!("无法核对验收路径 {}：{error}", path.display()))
}

fn input(world: &mut World) {
    if !world.resource::<WorkbenchHostPageState>().settings_open {
        if !world.resource::<SettingsDirectoryValidation>().quitting
            && let Some(button) = super::scale_validation::open_settings_button(world)
        {
            world
                .entity_mut(button)
                .insert(EditorButtonClick::triggered());
        }
        return;
    }
    let plan = world.resource::<SettingsDirectoryValidation>();
    if plan.reopen || plan.submitted || world.resource::<WorkspaceModel>().busy {
        return;
    }
    let relative = Path::new(plan.root.file_name().unwrap()).join(TARGET);
    let button = world
        .query::<(Entity, &Action, &InheritedVisibility)>()
        .iter(world)
        .find_map(|(entity, action, visible)| {
            (matches!(action, Action::SaveSettingsDirectory) && visible.get()).then_some(entity)
        });
    let Some(button) = button else { return };
    for (field, mut text) in world.query::<(&Input, &mut EditableText)>().iter_mut(world) {
        if *field == Input::SettingsDirectory {
            text.clear();
            text.editor.set_text(relative.to_str().unwrap());
        }
    }
    world
        .entity_mut(button)
        .insert(EditorButtonClick::triggered());
    world
        .resource_mut::<SettingsDirectoryValidation>()
        .submitted = true;
}

fn verify(world: &mut World) {
    let plan = world.resource::<SettingsDirectoryValidation>();
    if plan.started.elapsed() > Duration::from_secs(75) {
        error!("设置目录验收超时：{:?}", world.resource::<WorkspaceModel>());
        world.write_message(AppExit::error());
        return;
    }
    if plan.captured && !plan.quitting {
        world.write_message(WorkspaceCommand::QuitApp);
        world.resource_mut::<SettingsDirectoryValidation>().quitting = true;
        return;
    }
    if plan.quitting
        && world
            .resource::<crate::native_project_close::NativeProjectCloseState>()
            .active()
    {
        world
            .run_system_once(crate::native_project_close::confirm_workspace_validation_close)
            .unwrap();
        return;
    }
    let model = world.resource::<WorkspaceModel>();
    if plan.screenshot_requested
        || Instant::now() < plan.next_capture
        || model.busy
        || !world.resource::<WorkbenchHostPageState>().settings_open
    {
        return;
    }
    let Some(directory) = &model.settings_directory else {
        return;
    };
    let same = |actual: &Path, expected: &Path| {
        PathBuf::from(crate::project::display_path(actual))
            == PathBuf::from(crate::project::display_path(expected))
    };
    let target = plan.root.join(TARGET);
    let ready = if plan.reopen {
        same(&directory.current, &target) && directory.pending.is_none()
    } else {
        plan.submitted
            && same(&directory.current, &plan.root)
            && directory
                .pending
                .as_ref()
                .is_some_and(|path| same(path, &target))
    };
    if !ready
        || model.project.is_some()
        || !same(
            Path::new(&model.default_directory),
            &plan.root.join("Projects"),
        )
        || (world.resource::<EditorSettings>().editor_ui_scale - 1.15).abs() > 0.001
    {
        return;
    }
    let file = plan.root.join(if plan.reopen {
        "after-restart.png"
    } else {
        "before-restart.png"
    });
    info!(
        "设置目录验收 PID={} 当前={:?} 待切换={:?}",
        std::process::id(),
        directory.current,
        directory.pending
    );
    let mut save = save_to_disk(file.clone());
    world.spawn(Screenshot::primary_window()).observe(
        move |capture: On<ScreenshotCaptured>,
              mut plan: ResMut<SettingsDirectoryValidation>,
              mut exit: MessageWriter<AppExit>| {
            if has_workbench_pixels(&capture.image) {
                save(capture);
                plan.captured = file.is_file();
                if !plan.captured {
                    error!("设置目录验收截图未落盘：{}", file.display());
                    exit.write(AppExit::error());
                }
            } else {
                // 冷启动首帧可能早于工作台真正绘制。释放截图槽，再从原窗口读取下一帧。
                plan.screenshot_requested = false;
                plan.next_capture = Instant::now() + Duration::from_millis(250);
            }
        },
    );
    world
        .resource_mut::<SettingsDirectoryValidation>()
        .screenshot_requested = true;
}
