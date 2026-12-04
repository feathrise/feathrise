//! 在本轮独占的无工程工作台验证打开页和公共文件浮窗的真实鼠标交互。

use super::{
    Page, WorkspaceCommand, WorkspaceField, WorkspaceLaunchDirectory, WorkspaceModel,
    WorkspaceProbe, components::Action,
};
use bevy::{
    ecs::message::MessageCursor,
    input::{
        ButtonState,
        keyboard::{Key, KeyboardInput},
    },
    prelude::*,
    render::view::screenshot::{Screenshot, ScreenshotCaptured},
    tasks::IoTaskPool,
    text::EditableText,
    ui::InteractionDisabled,
    window::{PrimaryWindow, WindowEvent},
};
use feathrise_editor_scene::workbench::WorkbenchFloatingPanel;
use feathrise_editor_ui::InteractionButton;
use serde_json::json;
use std::{
    fs,
    os::windows::fs::MetadataExt,
    path::{Component, Path, PathBuf},
    time::{Duration, Instant},
};

const SCREENSHOT: &str = "open-project-picker.png";
const REPORT: &str = "open-project-picker.json";
const JUNCTION_NAME: &str = "工程目录联接";
const FILE_ATTRIBUTE_REPARSE_POINT: u32 = 0x400;

#[derive(Clone, Copy, Debug)]
enum Selection {
    Directory,
    Manifest,
    Junction,
}

#[derive(Clone, Copy, Debug)]
enum Step {
    OpenPage,
    Browse(Selection),
    UpToJunction,
    Select(Selection),
    CaptureJunction,
    Confirm(Selection),
    Read(Selection),
    WaitRelativeManifest,
    BrowseCancel,
    Cancel,
    VerifyCancel,
    BrowseEscape,
    Escape,
    VerifyEscape,
}

#[derive(Resource)]
struct Run {
    directory: PathBuf,
    fixture: crate::project::Project,
    junction: PathBuf,
    step: Step,
    started: Instant,
    mouse: Option<(Entity, bool)>,
    commands: MessageCursor<WorkspaceCommand>,
    capture: Option<async_channel::Receiver<Result<(), String>>>,
}

pub(super) fn install(app: &mut App) {
    let Some(directory) =
        std::env::var_os("FEATHRISE_OPEN_BROWSE_VALIDATION_DIR").map(PathBuf::from)
    else {
        return;
    };
    let run = fixture(app.world(), &directory).expect("打开工程浏览专项的独占目录或隔离配置不符");
    // 模拟作者继承的宿主启动目录，进程 cwd 保持独立，用同一个浏览入口验证相对地址。
    app.insert_resource(WorkspaceLaunchDirectory(run.directory.clone()))
        .insert_resource(run)
        .add_systems(First, input.before(bevy::picking::PickingSystems::Input))
        .add_systems(Last, drive);
}

fn fixture(world: &World, directory: &Path) -> Result<Run, String> {
    if !directory.is_absolute()
        || !fs::symlink_metadata(directory).map_err(io)?.is_dir()
        || world.resource::<WorkspaceModel>().project.is_some()
        || std::env::args_os().any(|arg| arg == "--project" || arg == "--native-editor")
    {
        return Err("浏览专项必须从自有无工程工作台启动".into());
    }
    let directory = directory.canonicalize().map_err(io)?;
    if std::env::current_dir()
        .map_err(io)?
        .canonicalize()
        .map_err(io)?
        == directory
    {
        return Err("相对路径验收要求进程 cwd 和注入的启动目录各自独立".into());
    }
    let parent = directory.join("Projects");
    let preferences =
        PathBuf::from(std::env::var_os("FEATHRISE_PREFERENCES_FILE").ok_or("必须隔离个人设置")?);
    let plugins = PathBuf::from(
        std::env::var_os("FEATHRISE_VALIDATION_GLOBAL_PLUGINS").ok_or("必须隔离全局插件")?,
    );
    if preferences.canonicalize().map_err(io)? != directory.join("editor.json")
        || plugins.canonicalize().map_err(io)? != directory.join("isolated-global-plugins")
        || fs::read(plugins.join(".feathrise-plugin-fixture-owner")).map_err(io)?
            != b"feathrise-single-binary-validation-v1"
        || parent.canonicalize().map_err(io)? != parent
        || directory.join(SCREENSHOT).try_exists().map_err(io)?
        || directory.join(REPORT).try_exists().map_err(io)?
        || Path::new(&world.resource::<WorkspaceModel>().default_directory)
            .canonicalize()
            .map_err(io)?
            != parent
    {
        return Err("浏览专项须从本轮 Projects 和隔离的 editor.json / 插件目录启动".into());
    }
    let name = std::env::var("FEATHRISE_VALIDATION_PROJECT_NAME").map_err(io)?;
    if !matches!(
        Path::new(&name).components().collect::<Vec<_>>().as_slice(),
        [Component::Normal(_)]
    ) {
        return Err("验收工程名称须是当前工作树名与用途组成的单个目录名".into());
    }
    let project = parent.join(&name);
    let junction = parent.join(JUNCTION_NAME);
    // 启动脚本只预建空工程目录和它的同级联接，避免测试写到用户已有工程或链接目标。
    if project.canonicalize().map_err(io)? != project
        || fs::read_dir(&project).map_err(io)?.next().is_some()
        || junction.canonicalize().map_err(io)? != project
        || fs::symlink_metadata(&junction)
            .map_err(io)?
            .file_attributes()
            & FILE_ATTRIBUTE_REPARSE_POINT
            == 0
    {
        return Err("需要本轮空工程目录及指向它的同级 Windows 目录联接".into());
    }
    for entry in fs::read_dir(&parent).map_err(io)? {
        let entry = entry.map_err(io)?.path();
        if entry != project && entry != junction {
            return Err("Projects 只能包含本轮工程与目录联接".into());
        }
    }
    fs::create_dir(project.join("assets")).map_err(io)?;
    fs::create_dir(project.join("src")).map_err(io)?;
    fs::write(project.join("src/main.rs"), "fn main() {}\n").map_err(io)?;
    fs::write(
        project.join("Cargo.toml"),
        "[package]\nname = \"open_browse_fixture\"\nversion = \"0.1.0\"\nedition = \"2024\"\n",
    )
    .map_err(io)?;
    let descriptor = toml::to_string(&json!({"format": 2, "id": "f1edc5bb-9722-4eda-a56f-fef02ba21286",
        "name": name, "cargo_manifest": "Cargo.toml", "package": "open_browse_fixture", "asset_roots": ["assets"]})).map_err(io)?;
    fs::write(project.join(crate::project::TOML_DESCRIPTOR), descriptor).map_err(io)?;
    Ok(Run {
        directory,
        fixture: crate::project::open(&project)?,
        junction,
        step: Step::OpenPage,
        started: Instant::now(),
        mouse: None,
        commands: default(),
        capture: None,
    })
}

fn io(error: impl std::fmt::Display) -> String {
    error.to_string()
}

fn visible(world: &World, entity: Entity) -> bool {
    world
        .get::<InheritedVisibility>(entity)
        .is_some_and(|visibility| visibility.get())
        && world
            .get::<ComputedNode>(entity)
            .is_some_and(|node| !node.is_empty())
}

fn ancestors(world: &World, entity: Entity) -> impl Iterator<Item = Entity> + '_ {
    std::iter::successors(Some(entity), |entity| {
        world.get::<ChildOf>(*entity).map(ChildOf::parent)
    })
}

fn selector(world: &mut World) -> Option<Entity> {
    world
        .query::<(Entity, &Text)>()
        .iter(world)
        .find_map(|(entity, text)| {
            if !text.as_str().ends_with("选择工程") || !visible(world, entity) {
                return None;
            }
            ancestors(world, entity)
                .find(|entity| world.get::<WorkbenchFloatingPanel>(*entity).is_some())
        })
}

fn enabled_button(world: &World, entity: Entity) -> bool {
    visible(world, entity) && world.get::<InteractionDisabled>(entity).is_none()
}

fn find_action(world: &mut World, action: Action) -> Option<Entity> {
    world
        .query::<(Entity, &Action)>()
        .iter(world)
        .find_map(|(entity, candidate)| {
            (*candidate == action && enabled_button(world, entity)).then_some(entity)
        })
}

fn find_picker_button(world: &mut World, panel: Option<Entity>, label: &str) -> Option<Entity> {
    let panel = panel?;
    world
        .query::<(Entity, &Text)>()
        .iter(world)
        .find_map(|(entity, text)| {
            // 公共列表在文件名后附加真实字节数，目录和工具按钮只显示名称。
            let value = text.as_str();
            let matches = value == label
                || value
                    .strip_prefix(label)
                    .is_some_and(|rest| rest.starts_with("    "));
            if !matches || !visible(world, entity) {
                return None;
            }
            if !ancestors(world, entity).any(|entity| entity == panel) {
                return None;
            }
            ancestors(world, entity)
                .take_while(|entity| *entity != panel)
                .find(|entity| {
                    world.get::<InteractionButton>(*entity).is_some()
                        && enabled_button(world, *entity)
                })
        })
}

fn input(world: &mut World) {
    let Some(mut run) = world.remove_resource::<Run>() else {
        return;
    };
    issue_click(world, &mut run);
    world.insert_resource(run);
}

fn issue_click(world: &mut World, run: &mut Run) {
    let Ok(window) = world
        .query_filtered::<Entity, With<PrimaryWindow>>()
        .single(world)
    else {
        return;
    };
    let panel = selector(world);
    if matches!(run.step, Step::Escape) {
        if panel.is_some() {
            // 用真实键盘消息确认 Esc 只取消浮窗，原打开页及路径继续保留。
            for state in [ButtonState::Pressed, ButtonState::Released] {
                let key = KeyboardInput {
                    window,
                    key_code: KeyCode::Escape,
                    logical_key: Key::Escape,
                    state,
                    text: None,
                    repeat: false,
                };
                world.write_message::<WindowEvent>(key.clone().into());
                world.write_message(key);
            }
            run.step = Step::VerifyEscape;
        }
        return;
    }
    let browse = Action::Browse(WorkspaceField::OpenPath);
    let (target, next) = match run.step {
        Step::OpenPage => (
            find_action(world, Action::Show(Page::Open)),
            Step::Browse(Selection::Directory),
        ),
        Step::Browse(Selection::Junction) => (find_action(world, browse), Step::UpToJunction),
        Step::Browse(selection) => (find_action(world, browse), Step::Select(selection)),
        Step::UpToJunction
            if find_picker_button(world, panel, crate::project::TOML_DESCRIPTOR).is_some() =>
        {
            (
                find_picker_button(world, panel, "↑"),
                Step::Select(Selection::Junction),
            )
        }
        Step::Select(selection) => {
            let (label, next) = match selection {
                Selection::Directory => (run.fixture.name.as_str(), Step::Confirm(selection)),
                Selection::Manifest => (crate::project::TOML_DESCRIPTOR, Step::Confirm(selection)),
                Selection::Junction => (JUNCTION_NAME, Step::CaptureJunction),
            };
            (find_picker_button(world, panel, label), next)
        }
        Step::Confirm(selection) => (
            find_picker_button(world, panel, "选择"),
            Step::Read(selection),
        ),
        Step::BrowseCancel => (find_action(world, browse), Step::Cancel),
        Step::Cancel => (find_picker_button(world, panel, "取消"), Step::VerifyCancel),
        Step::BrowseEscape => (find_action(world, browse), Step::Escape),
        _ => return,
    };
    if crate::locale_validation::click_entity(
        world,
        &mut run.mouse,
        window,
        target,
        MouseButton::Left,
    ) {
        run.step = next;
    }
}

fn drive(world: &mut World) {
    let Some(mut run) = world.remove_resource::<Run>() else {
        return;
    };
    match advance(world, &mut run) {
        Ok(false) => world.insert_resource(run),
        Ok(true) => {
            world.write_message(AppExit::Success);
        }
        Err(error) => {
            eprintln!("打开工程浏览专项在 {:?} 失败：{error}", run.step);
            print_state(world, &run);
            world.write_message(AppExit::error());
        }
    }
}

fn print_state(world: &mut World, run: &Run) {
    let panel = selector(world);
    let inside = |entity, world: &World| {
        panel.is_some_and(|panel| {
            visible(world, entity) && ancestors(world, entity).any(|entity| entity == panel)
        })
    };
    let texts: Vec<_> = world
        .query::<(Entity, &Text)>()
        .iter(world)
        .filter(|(entity, _)| inside(*entity, world))
        .map(|(_, text)| text.0.clone())
        .collect();
    let inputs: Vec<_> = world
        .query::<(Entity, &EditableText)>()
        .iter(world)
        .filter(|(entity, _)| inside(*entity, world))
        .map(|(_, text)| text.value().to_string())
        .collect();
    let probe = world.resource::<WorkspaceProbe>();
    eprintln!(
        "打开页 {:?}，表单 {:?}，鼠标 {:?}，浮窗地址/筛选 {:?}，浮窗可见文字 {:?}",
        probe.page, probe.fields, run.mouse, inputs, texts
    );
}

fn advance(world: &mut World, run: &mut Run) -> Result<bool, String> {
    if run.started.elapsed() > Duration::from_secs(45) {
        return Err("等待原打开页、文件浮窗或回填超时".into());
    }
    if run
        .commands
        .read(world.resource::<Messages<WorkspaceCommand>>())
        .any(|command| {
            matches!(
                command,
                WorkspaceCommand::Open(_)
                    | WorkspaceCommand::Browse {
                        field: WorkspaceField::OpenPath,
                        ..
                    }
            )
        })
        || world.resource::<WorkspaceModel>().project.is_some()
    {
        return Err("本次选择必须经内置浮窗回填，不能提交打开工程或系统浏览".into());
    }
    let panel = selector(world);
    let field = |path: &Path, world: &World| {
        let probe = world.resource::<WorkspaceProbe>();
        probe.page == Page::Open
            && probe.fields.iter().any(|field| {
                field.field == "Open" && field.value == crate::project::display_path(path)
            })
    };
    let manifest = run.fixture.root.join(crate::project::TOML_DESCRIPTOR);
    let relative_manifest = manifest.strip_prefix(&run.directory).map_err(io)?;
    match run.step {
        Step::CaptureJunction if find_picker_button(world, panel, "选择").is_some() => {
            if capture(world, run)? {
                run.step = Step::Confirm(Selection::Junction);
            }
        }
        Step::Read(Selection::Directory) if panel.is_none() && field(&run.fixture.root, world) => {
            super::fill_path(
                world,
                WorkspaceField::OpenPath,
                relative_manifest.to_string_lossy().into_owned(),
            );
            run.step = Step::WaitRelativeManifest;
        }
        Step::WaitRelativeManifest if field(relative_manifest, world) => {
            run.step = Step::Browse(Selection::Manifest)
        }
        Step::Read(Selection::Manifest) if panel.is_none() && field(&manifest, world) => {
            run.step = Step::BrowseCancel
        }
        Step::VerifyCancel if panel.is_none() && field(&manifest, world) => {
            run.step = Step::BrowseEscape
        }
        Step::VerifyEscape if panel.is_none() && field(&manifest, world) => {
            run.step = Step::Browse(Selection::Junction)
        }
        Step::Read(Selection::Junction) if panel.is_none() && field(&run.junction, world) => {
            let window = world
                .query_filtered::<&Window, With<PrimaryWindow>>()
                .single(world)
                .map_err(io)?;
            let evidence = json!({"passed": true, "project": run.fixture.root, "name": run.fixture.name,
                "pid": std::process::id(), "window_title": window.title,
                "directory_populated": true, "manifest_populated": true, "relative_launch_directory_resolved": true,
                "cancel_preserved_manifest": true, "escape_preserved_manifest": true,
                "junction": run.junction, "junction_path_populated": true, "screenshot": SCREENSHOT});
            fs::write(
                run.directory.join(REPORT),
                serde_json::to_vec_pretty(&evidence).map_err(io)?,
            )
            .map_err(io)?;
            return Ok(true);
        }
        _ => {}
    }
    Ok(false)
}

fn capture(world: &mut World, run: &mut Run) -> Result<bool, String> {
    if let Some(receiver) = &run.capture {
        return match receiver.try_recv() {
            Ok(result) => result.map(|()| true),
            Err(async_channel::TryRecvError::Empty) => Ok(false),
            Err(async_channel::TryRecvError::Closed) => Err("GPU 截图回执丢失".into()),
        };
    }
    let (sender, receiver) = async_channel::bounded(1);
    let path = run.directory.join(SCREENSHOT);
    // 只读取原主窗口渲染结果，图片编码在 IO 线程完成。
    world
        .spawn(Screenshot::primary_window())
        .observe(move |event: On<ScreenshotCaptured>| {
            let image = event.image.clone();
            let sender = sender.clone();
            let path = path.clone();
            IoTaskPool::get()
                .spawn(async move {
                    let result = image
                        .try_into_dynamic()
                        .map_err(io)
                        .and_then(|image| image.to_rgb8().save(path).map_err(io));
                    let _ = sender.send(result).await;
                })
                .detach();
        });
    run.capture = Some(receiver);
    Ok(false)
}
