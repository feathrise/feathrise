//! 在本轮独占的工作台验证直接打开公共文件浮窗、筛选和工程交接。

use super::{Page, WorkspaceCommand, WorkspaceModel, WorkspaceProbe, components::{Action, MenuNode}};
use bevy::{
    ecs::message::MessageCursor,
    input::{
        ButtonState,
        keyboard::{Key, KeyboardInput, NativeKeyCode},
    },
    input_focus::InputFocus,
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
const DRIVES_SCREENSHOT: &str = "open-project-drives.png";
const FILTER_SCREENSHOT: &str = "open-project-filter.png";
const PROJECT_SCREENSHOT: &str = "open-project-filter-project.png";
const RUST_SCREENSHOT: &str = "open-project-filter-rust.png";
const ALL_SCREENSHOT: &str = "open-project-filter-all.png";
const CACHED_SCREENSHOT: &str = "open-project-appdata-cached.png";
const REFRESHED_SCREENSHOT: &str = "open-project-appdata-refreshed.png";
const REPORT: &str = "open-project-picker.json";
const OWNER: &str = ".feathrise-open-browse-owner";
const JUNCTION_NAME: &str = "工程目录联接";
const LEGACY_MANIFEST: &str = feathrise_project::LEGACY_DESCRIPTOR_FILE_NAME;
const RUST_DIRECTORY: &str = "纯 Rust 工程";
const PROJECT_BRANCH: [&str; 3] = ["wcz", "AppData", "Roaming"];
const RUST_BRANCH: [&str; 3] = ["Rust 工程归档", "Rust 工作树", "深层 Rust 工程"];
const OLD_PROJECT: &str = "改名前工程";
const RENAMED_PROJECT: &str = "改名后工程";
const CACHE_BRANCH: &str = "仅含忽略工程";
const ORDINARY_DIRECTORY: &str = "普通目录";
const NEW_PROJECT_BRANCH: [&str; 3] = [ORDINARY_DIRECTORY, "新增工作树", "新增深层工程"];
const ORDINARY_FILE: &str = "README.txt";
const BROKEN_DIRECTORY: &str = "无效工程";
const BROKEN_NOTICE: &str = "工程清单 TOML 无效";
const COMPUTER: &str = "此电脑";
const READING_FOLDER: [&str; 2] = ["正在读取目录…", "Reading folder…"];
const SCAN_PENDING: [&str; 6] = [READING_FOLDER[0], READING_FOLDER[1], "正在查找工程…", "Searching for projects…",
    "已有条目可选，正在后台查找更多…", "Listed items are ready. Searching for more…"];
const FILE_ATTRIBUTE_REPARSE_POINT: u32 = 0x400;
const IGNORED_DIRECTORIES: [&str; 6] = ["node_modules", "target", ".git", ".next", ".venv", "__pycache__"];

#[derive(Clone, Copy, Debug)]
enum Filter {
    Project,
    Rust,
    All,
}

#[derive(Clone, Copy, Debug)]
enum FilterRows {
    Parent,
    InsideProject,
    BeforeDrives,
}

#[derive(Clone, Copy, Debug)]
enum MenuPick {
    Escape,
    Broken,
    Junction,
}

#[derive(Clone, Copy, Debug)]
enum Step {
    Start,
    CheckFilter(Filter, FilterRows),
    OpenFilter(Filter, FilterRows),
    CaptureFilterMenu,
    ChooseFilter(Filter, FilterRows),
    EnterNested { level: usize, clicked: bool },
    CheckChildEntry(Instant),
    ChangeVisitedFolders,
    BackToParent,
    CheckParentReturn(Instant),
    CheckLeaf,
    BackFromNested(usize),
    RefreshNested,
    CheckNestedRefresh,
    EnterProject { clicked: bool },
    Cancel,
    VerifyCancel,
    ReopenStart,
    AddressDrive(u8),
    OpenNew,
    ToggleMenu(MenuPick),
    OpenMenu(MenuPick),
    Escape,
    VerifyEscape,
    SelectBroken,
    ConfirmBroken,
    WaitFailure,
    SelectJunction,
    CaptureJunction,
    ConfirmJunction,
    WaitOpened,
    WaitClosed,
    UpFromDrive,
    CaptureDrives,
    EnterDrive { clicked: bool },
    BackFromDrive,
    SelectDriveForConfirm,
    ConfirmDrive,
    BackFromConfirmedDrive,
    CancelDrives,
    VerifyDriveCancel,
}

#[derive(Resource)]
struct Run {
    directory: PathBuf,
    fixture: crate::project::Project,
    junction: PathBuf,
    failure: String,
    start_drive: String,
    system_drive: Option<String>,
    entered_drive: String,
    drives: Vec<String>,
    step: Step,
    started: Instant,
    first_child_entry: Option<Duration>,
    parent_return: Option<Duration>,
    child_reentry: Option<Duration>,
    mouse: Option<(Entity, bool)>,
    commands: MessageCursor<WorkspaceCommand>,
    command_seen: bool,
    capture: Option<async_channel::Receiver<Result<bool, String>>>,
}

pub(super) fn install(app: &mut App) {
    let Some(directory) =
        std::env::var_os("FEATHRISE_OPEN_BROWSE_VALIDATION_DIR").map(PathBuf::from)
    else {
        return;
    };
    if let Some(project) = &app.world().resource::<WorkspaceModel>().project {
        let root = directory.canonicalize().expect("浏览专项验收目录身份失效");
        let parent = std::env::var("FEATHRISE_WORKSPACE_PARENT_PID").expect("浏览专项作者缺少宿主身份");
        assert!(project.root.parent() == Some(root.join("Projects").as_path())
            && fs::read_to_string(project.root.join(OWNER)).is_ok_and(|owner| owner == parent),
            "仅本轮夹具的作者可以执行自动关闭收尾");
        crate::native_project_close::install_workspace_validation_close(app);
        return;
    }
    let run = fixture(app.world(), &directory).expect("打开工程浏览专项的独占目录或隔离配置不符");
    app.insert_resource(run)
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
    let start_drive = directory
        .ancestors()
        .last()
        .map(crate::project::display_path)
        .filter(|drive| is_drive_root(drive))
        .ok_or("验收夹具须位于带盘符的 Windows 目录")?;
    // 用系统盘构造独立的预期盘符，双盘机器应验证不同盘符的交互。
    let system_drive = std::env::var("SystemDrive")
        .ok()
        .map(|drive| format!("{drive}\\"))
        .filter(|drive| is_drive_root(drive) && Path::new(drive).is_dir());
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
        || Path::new(&world.resource::<WorkspaceModel>().default_directory)
            .canonicalize()
            .map_err(io)?
            != parent
    {
        return Err("浏览专项须从本轮 Projects 和隔离的 editor.json / 插件目录启动".into());
    }
    for artifact in [SCREENSHOT, DRIVES_SCREENSHOT, FILTER_SCREENSHOT, PROJECT_SCREENSHOT,
        RUST_SCREENSHOT, ALL_SCREENSHOT, CACHED_SCREENSHOT, REFRESHED_SCREENSHOT, REPORT] {
        if directory.join(artifact).try_exists().map_err(io)? {
            return Err("浏览专项需要没有旧截图或报告的独占目录".into());
        }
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
    feathrise_project::seed::create_empty(&project.join("assets"))?;
    fs::create_dir(project.join("src")).map_err(io)?;
    fs::write(project.join("src/main.rs"), "fn main() {}\n").map_err(io)?;
    fs::write(
        project.join("Cargo.toml"),
        "[package]\nname = \"open_browse_fixture\"\nversion = \"0.1.0\"\nedition = \"2024\"\n",
    )
    .map_err(io)?;
    let project_data = json!({"format": 2, "id": "f1edc5bb-9722-4eda-a56f-fef02ba21286",
        "name": name, "cargo_manifest": "Cargo.toml", "package": "open_browse_fixture", "asset_roots": ["assets"]});
    let descriptor = toml::to_string(&project_data).map_err(io)?;
    fs::write(project.join(crate::project::TOML_DESCRIPTOR), descriptor).map_err(io)?;
    fs::write(
        project.join(LEGACY_MANIFEST),
        serde_json::to_vec(&project_data).map_err(io)?,
    )
    .map_err(io)?;
    fs::write(project.join(ORDINARY_FILE), "project picker fixture\n").map_err(io)?;
    fs::write(project.join(OWNER), std::process::id().to_string()).map_err(io)?;
    fs::create_dir(parent.join(ORDINARY_DIRECTORY)).map_err(io)?;
    fs::write(parent.join(ORDINARY_FILE), "ordinary picker fixture\n").map_err(io)?;
    fs::create_dir(parent.join(RUST_DIRECTORY)).map_err(io)?;
    fs::copy(project.join("Cargo.toml"), parent.join(RUST_DIRECTORY).join("Cargo.toml")).map_err(io)?;
    fs::create_dir(parent.join(BROKEN_DIRECTORY)).map_err(io)?;
    fs::write(parent.join(BROKEN_DIRECTORY).join(crate::project::TOML_DESCRIPTOR), "format = [\n").map_err(io)?;
    // 两个归档的上级都没有清单，末级各放一种清单以区分两档的递归命中。
    for (branch, manifest) in [(PROJECT_BRANCH, crate::project::TOML_DESCRIPTOR), (RUST_BRANCH, "Cargo.toml")] {
        let leaf = parent.join(branch.into_iter().collect::<PathBuf>());
        fs::create_dir_all(&leaf).map_err(io)?;
        fs::copy(project.join(manifest), leaf.join(manifest)).map_err(io)?;
    }
    // 复现 wcz 与 AppData 往返。Local 和 LocalLow 的多层空分支用于检查严格筛选。
    let app_data = parent.join(PROJECT_BRANCH[0]).join(PROJECT_BRANCH[1]);
    for branch in ["Local", "LocalLow"] {
        for index in 0..12 {
            fs::create_dir_all(app_data.join(branch).join(format!("应用-{index}")).join("缓存/数据")).map_err(io)?;
        }
    }
    fs::create_dir_all(app_data.join(NEW_PROJECT_BRANCH.into_iter().collect::<PathBuf>())).map_err(io)?;
    fs::create_dir(app_data.join(OLD_PROJECT)).map_err(io)?;
    fs::copy(project.join(LEGACY_MANIFEST), app_data.join(OLD_PROJECT).join(LEGACY_MANIFEST)).map_err(io)?;
    // 三档应隐藏直接忽略项；深层清单也不能让仅含缓存工程的上级出现在工程或 Rust 档。
    for ignored in IGNORED_DIRECTORIES {
        for directory in [parent.join(ignored), parent.join(CACHE_BRANCH).join(ignored).join("工作树")] {
            fs::create_dir_all(&directory).map_err(io)?;
            for manifest in [crate::project::TOML_DESCRIPTOR, "Cargo.toml"] {
                fs::copy(project.join(manifest), directory.join(manifest)).map_err(io)?;
            }
        }
    }
    Ok(Run {
        directory,
        fixture: crate::project::open(&project)?,
        junction,
        failure: String::new(),
        entered_drive: start_drive.clone(),
        drives: Vec::new(),
        start_drive,
        system_drive,
        step: Step::Start,
        started: Instant::now(),
        first_child_entry: None,
        parent_return: None,
        child_reentry: None,
        mouse: None,
        commands: default(),
        command_seen: false,
        capture: None,
    })
}

fn io(error: impl std::fmt::Display) -> String {
    error.to_string()
}

fn is_drive_root(value: &str) -> bool {
    matches!(value.as_bytes(), [letter, b':', b'\\'] if letter.is_ascii_alphabetic())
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

fn find_action(world: &mut World, action: Action, in_menu: bool) -> Option<Entity> {
    world
        .query::<(Entity, &Action)>()
        .iter(world)
        .find_map(|(entity, candidate)| {
            (*candidate == action && enabled_button(world, entity)
                && ancestors(world, entity).any(|entity| world.get::<MenuNode>(entity).is_some()) == in_menu)
                .then_some(entity)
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

fn picker_address(world: &mut World, panel: Option<Entity>, address: &str) -> bool {
    let Some(panel) = panel else { return false };
    world
        .query::<(Entity, &EditableText)>()
        .iter(world)
        .any(|(entity, input)| {
            visible(world, entity)
                && ancestors(world, entity).any(|entity| entity == panel)
                && input.value().to_string().eq_ignore_ascii_case(address)
        })
}

fn picker_has_status(world: &mut World, panel: Option<Entity>, labels: &[&str]) -> bool {
    let Some(panel) = panel else { return false; };
    world.query::<(Entity, &Text)>().iter(world).any(|(entity, text)| {
        labels.contains(&text.as_str())
            && visible(world, entity)
            && ancestors(world, entity).any(|ancestor| ancestor == panel)
    })
}

fn picker_directory_ready(world: &mut World, panel: Option<Entity>, directory: &Path, row: &str) -> bool {
    picker_address(world, panel, &crate::project::display_path(directory))
        && find_picker_button(world, panel, row).is_some()
        // 计时到目标地址和行都可操作的那一帧，剩余分支可以继续在后台查找。
        && !picker_has_status(world, panel, &READING_FOLDER)
}

fn visible_drives(world: &mut World, panel: Entity) -> Vec<String> {
    let mut drives: Vec<_> = world
        .query::<(Entity, &Text)>()
        .iter(world)
        .filter_map(|(entity, text)| {
            let label = text.as_str();
            (is_drive_root(label)
                && visible(world, entity)
                && ancestors(world, entity).any(|entity| entity == panel))
            .then(|| label.to_owned())
        })
        .collect();
    drives.sort_unstable();
    drives.dedup();
    drives
}

fn filter_matches(world: &mut World, panel: Option<Entity>, run: &Run, filter: Filter, rows: FilterRows) -> bool {
    let has_project = !matches!(filter, Filter::Rust);
    let has_rust = !matches!(filter, Filter::Project);
    let has_ordinary = matches!(filter, Filter::All);
    let project_rows = [
        ("assets", has_ordinary),
        (crate::project::TOML_DESCRIPTOR, has_project),
        (LEGACY_MANIFEST, has_project),
        ("Cargo.toml", has_rust),
        (ORDINARY_FILE, has_ordinary),
    ];
    let parent_rows = [
        (run.fixture.name.as_str(), true),
        (JUNCTION_NAME, true),
        (RUST_DIRECTORY, has_rust),
        (PROJECT_BRANCH[0], has_project),
        (RUST_BRANCH[0], has_rust),
        (CACHE_BRANCH, has_ordinary),
        (ORDINARY_DIRECTORY, has_ordinary),
        (ORDINARY_FILE, has_ordinary),
    ];
    let expected = match rows {
        FilterRows::InsideProject => &project_rows[..],
        FilterRows::Parent | FilterRows::BeforeDrives => &parent_rows[..],
    };
    expected.iter().copied()
        .chain(IGNORED_DIRECTORIES.into_iter().map(|label| (label, false)))
        .all(|(label, expected)| find_picker_button(world, panel, label).is_some() == expected)
}

fn input(world: &mut World) {
    let Some(mut run) = world.remove_resource::<Run>() else {
        return;
    };
    issue_click(world, &mut run);
    world.insert_resource(run);
}

fn keyboard(world: &mut World, window: Entity, key_code: KeyCode, logical_key: Key,
    state: ButtonState, text: Option<&str>) {
    let key = KeyboardInput { window, key_code, logical_key, state, text: text.map(Into::into), repeat: false };
    world.write_message::<WindowEvent>(key.clone().into());
    world.write_message(key);
}

fn press_key(world: &mut World, window: Entity, key_code: KeyCode, logical_key: Key) {
    for state in [ButtonState::Pressed, ButtonState::Released] {
        keyboard(world, window, key_code, logical_key.clone(), state, None);
    }
}

fn type_drive_address(world: &mut World, run: &mut Run, window: Entity, panel: Option<Entity>, stage: u8) {
    let focused_address = world.resource::<InputFocus>().get().is_some_and(|entity| {
        world.get::<EditableText>(entity).is_some()
            && ancestors(world, entity).any(|ancestor| Some(ancestor) == panel)
    });
    // 原 Ctrl+L 进入地址栏，Ctrl+A 替换目录。输入和 Enter 分帧等到正式文本系统采用。
    match stage {
        0 if filter_matches(world, panel, run, Filter::All, FilterRows::BeforeDrives) =>
            keyboard(world, window, KeyCode::ControlLeft, Key::Control, ButtonState::Pressed, None),
        1 => press_key(world, window, KeyCode::KeyL, Key::Character("l".into())),
        2 if focused_address => press_key(world, window, KeyCode::KeyA, Key::Character("a".into())),
        3 => keyboard(world, window, KeyCode::ControlLeft, Key::Control, ButtonState::Released, None),
        4 => {
            let code = KeyCode::Unidentified(NativeKeyCode::Unidentified);
            let key = Key::Character(run.start_drive.as_str().into());
            keyboard(world, window, code, key.clone(), ButtonState::Pressed, Some(&run.start_drive));
            keyboard(world, window, code, key, ButtonState::Released, None);
        }
        5 if focused_address && picker_address(world, panel, &run.start_drive) => {
            press_key(world, window, KeyCode::Enter, Key::Enter);
            run.step = Step::UpFromDrive;
            return;
        }
        _ => return,
    }
    run.step = Step::AddressDrive(stage + 1);
}

fn issue_click(world: &mut World, run: &mut Run) {
    let Ok(window) = world
        .query_filtered::<Entity, With<PrimaryWindow>>()
        .single(world)
    else {
        return;
    };
    let panel = selector(world);
    match run.step {
        Step::Escape if panel.is_some() => {
            // 真实 Esc 只取消浮窗，后续仍应在从菜单打开时可见的原新建页。
            press_key(world, window, KeyCode::Escape, Key::Escape);
            run.step = Step::VerifyEscape;
            return;
        }
        Step::AddressDrive(stage) if panel.is_some() => {
            type_drive_address(world, run, window, panel, stage);
            return;
        }
        Step::RefreshNested if panel.is_some() => {
            press_key(world, window, KeyCode::F5, Key::F5);
            run.step = Step::CheckNestedRefresh;
            return;
        }
        _ => {}
    }
    let (target, next) = match run.step {
        Step::Start => (
            find_action(world, Action::Open, false),
            Step::CheckFilter(Filter::Project, FilterRows::Parent),
        ),
        Step::OpenFilter(filter, rows) => (
            find_picker_button(world, panel, "筛选 ▼"),
            if matches!((filter, rows), (Filter::Rust, FilterRows::Parent)) { Step::CaptureFilterMenu }
            else { Step::ChooseFilter(filter, rows) },
        ),
        Step::ChooseFilter(filter, rows) => {
            let label = match filter {
                Filter::Project => "工程",
                Filter::Rust => "Rust 项目",
                Filter::All => "全部",
            };
            (find_picker_button(world, panel, label), Step::CheckFilter(filter, rows))
        }
        Step::EnterNested { level, clicked } => (
            // 首次离开 wcz 前等该层完成，区分复访已有列表和接回尚未结束的查找。
            if level == 1 && run.parent_return.is_none() && picker_has_status(world, panel, &SCAN_PENDING) { None }
            else { find_picker_button(world, panel, PROJECT_BRANCH[level]) },
            if !clicked { Step::EnterNested { level, clicked: true } }
            else if level == 1 { Step::CheckChildEntry(Instant::now()) }
            else if level + 1 == PROJECT_BRANCH.len() { Step::CheckLeaf }
            else { Step::EnterNested { level: level + 1, clicked: false } },
        ),
        Step::BackToParent => (find_picker_button(world, panel, "↑"), Step::CheckParentReturn(Instant::now())),
        Step::BackFromNested(level) if level > 0 => {
            // ↑ 导航也进入历史。最后从 wcz 回外层时按 ↑，其余层继续验证历史返回。
            let folder = run.directory.join("Projects").join(PROJECT_BRANCH[..level].iter().collect::<PathBuf>());
            let expected = PROJECT_BRANCH.get(level).copied().unwrap_or(crate::project::TOML_DESCRIPTOR);
            let target = if picker_directory_ready(world, panel, &folder, expected) {
                find_picker_button(world, panel, if level == 1 { "↑" } else { "←" })
            } else {
                None
            };
            (target, Step::BackFromNested(level - 1))
        }
        Step::EnterProject { clicked } => (
            find_picker_button(world, panel, &run.fixture.name),
            if clicked { Step::CheckFilter(Filter::All, FilterRows::InsideProject) }
            else { Step::EnterProject { clicked: true } },
        ),
        Step::Cancel => (find_picker_button(world, panel, "取消"), Step::VerifyCancel),
        Step::ReopenStart => (
            find_action(world, Action::Open, false),
            Step::CheckFilter(Filter::Project, FilterRows::BeforeDrives),
        ),
        Step::OpenNew => (find_action(world, Action::Show(Page::New), false), Step::ToggleMenu(MenuPick::Escape)),
        Step::ToggleMenu(pick) => (find_action(world, Action::ToggleMenu, false), Step::OpenMenu(pick)),
        Step::OpenMenu(pick) => (find_action(world, Action::Open, true), match pick {
            MenuPick::Escape => Step::Escape,
            MenuPick::Broken => Step::SelectBroken,
            MenuPick::Junction => Step::SelectJunction,
        }),
        Step::SelectBroken => (find_picker_button(world, panel, BROKEN_DIRECTORY), Step::ConfirmBroken),
        Step::ConfirmBroken => (find_picker_button(world, panel, "选择"), Step::WaitFailure),
        Step::SelectJunction => (find_picker_button(world, panel, JUNCTION_NAME), Step::CaptureJunction),
        Step::ConfirmJunction => (find_picker_button(world, panel, "选择"), Step::WaitOpened),
        Step::UpFromDrive
            if picker_address(world, panel, &run.start_drive)
                && find_picker_button(world, panel, "选择").is_some() =>
        {
            (find_picker_button(world, panel, "↑"), Step::CaptureDrives)
        }
        Step::EnterDrive { clicked } => (
            find_picker_button(world, panel, &run.entered_drive),
            if clicked {
                Step::BackFromDrive
            } else {
                Step::EnterDrive { clicked: true }
            },
        ),
        Step::BackFromDrive
            if picker_address(world, panel, &run.entered_drive)
                && find_picker_button(world, panel, "选择").is_some() =>
        {
            (
                find_picker_button(world, panel, "←"),
                Step::SelectDriveForConfirm,
            )
        }
        Step::SelectDriveForConfirm if picker_address(world, panel, COMPUTER) => (
            find_picker_button(world, panel, &run.start_drive),
            Step::ConfirmDrive,
        ),
        Step::ConfirmDrive if picker_address(world, panel, COMPUTER) => (
            find_picker_button(world, panel, "选择"),
            Step::BackFromConfirmedDrive,
        ),
        Step::BackFromConfirmedDrive
            if picker_address(world, panel, &run.start_drive)
                && find_picker_button(world, panel, "选择").is_some() =>
        {
            (find_picker_button(world, panel, "←"), Step::CancelDrives)
        }
        Step::CancelDrives
            if picker_address(world, panel, COMPUTER)
                && find_picker_button(world, panel, &run.entered_drive).is_some() =>
        {
            (
                find_picker_button(world, panel, "取消"),
                Step::VerifyDriveCancel,
            )
        }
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
        "页面 {:?}，宿主状态 {:?}，鼠标 {:?}，浮窗地址/筛选 {:?}，浮窗可见文字 {:?}",
        probe.page, world.resource::<WorkspaceModel>().status, run.mouse, inputs, texts
    );
}

fn advance(world: &mut World, run: &mut Run) -> Result<bool, String> {
    if run.started.elapsed() > Duration::from_secs(75) {
        return Err("等待原页面、公共文件窗或宿主工程回执超时".into());
    }
    let parent = run.directory.join("Projects");
    let user = parent.join(PROJECT_BRANCH[0]);
    let app_data = user.join(PROJECT_BRANCH[1]);
    let broken = parent.join(BROKEN_DIRECTORY);
    let manifest = crate::project::TOML_DESCRIPTOR;
    let new_manifest = || app_data.join(NEW_PROJECT_BRANCH.into_iter().collect::<PathBuf>()).join(manifest);
    let expected = match run.step {
        Step::WaitFailure => Some(&broken),
        Step::WaitOpened => Some(&run.junction),
        _ => None,
    };
    for command in run.commands.read(world.resource::<Messages<WorkspaceCommand>>()) {
        match command {
            WorkspaceCommand::Open(path) if !run.command_seen && expected.is_some_and(|expected|
                crate::project::display_path(path).eq_ignore_ascii_case(&crate::project::display_path(expected))) => {
                run.command_seen = true;
            }
            WorkspaceCommand::Open(_) | WorkspaceCommand::Browse { .. } =>
                return Err(format!("浮窗发出了意外的工程命令：{command:?}")),
            _ => {}
        }
    }
    let panel = selector(world);
    let page = world.resource::<WorkspaceProbe>().page;
    if panel.is_some() {
        let from_menu = matches!(run.step, Step::Escape | Step::VerifyEscape | Step::SelectBroken
            | Step::ConfirmBroken | Step::WaitFailure | Step::SelectJunction | Step::CaptureJunction
            | Step::ConfirmJunction | Step::WaitOpened);
        let expected_page = if from_menu { Page::New } else { Page::Start };
        if page != expected_page {
            return Err(format!("打开公共文件窗时切走了原页面 {expected_page:?}：{page:?}"));
        }
    }
    // 从鼠标释放起逐帧检查：已完成的父子目录哪怕只显示一帧刷新也算失败。
    let revisiting = matches!(run.step, Step::CheckParentReturn(_))
        || matches!(run.step, Step::EnterNested { level: 1, .. } if run.parent_return.is_some())
        || matches!(run.step, Step::CheckChildEntry(_) if run.first_child_entry.is_some());
    if revisiting && picker_has_status(world, panel, &SCAN_PENDING) {
        return Err("复访已完成的 wcz 或 AppData 时，窗口又显示了读取或查找状态".into());
    }
    match run.step {
        // 严格筛选检查包含不可见断言，需要等当前分支查找完毕。
        Step::CheckFilter(filter, rows)
            if !picker_has_status(world, panel, &SCAN_PENDING)
                && filter_matches(world, panel, run, filter, rows) =>
        {
            let (next, image) = match (filter, rows) {
                (Filter::Project, FilterRows::Parent) => (Step::EnterNested { level: 0, clicked: false }, Some(PROJECT_SCREENSHOT)),
                (Filter::Rust, FilterRows::Parent) => (Step::OpenFilter(Filter::All, FilterRows::Parent), Some(RUST_SCREENSHOT)),
                (Filter::All, FilterRows::Parent) => (Step::EnterProject { clicked: false }, Some(ALL_SCREENSHOT)),
                (Filter::All, FilterRows::InsideProject) => (Step::OpenFilter(Filter::Project, FilterRows::InsideProject), None),
                (Filter::Project, FilterRows::InsideProject) => (Step::OpenFilter(Filter::Rust, FilterRows::InsideProject), None),
                (Filter::Rust, FilterRows::InsideProject) => (Step::Cancel, None),
                // 真实盘符操作只验证跨盘单层读目录，递归筛选使用本轮受控夹具。
                (Filter::All, FilterRows::BeforeDrives) => (Step::AddressDrive(0), None),
                (_, FilterRows::BeforeDrives) => (Step::OpenFilter(Filter::All, FilterRows::BeforeDrives), None),
            };
            if let Some(image) = image && !capture(world, run, image)? {
                return Ok(false);
            }
            run.step = next;
        }
        Step::CheckChildEntry(started)
            if picker_directory_ready(world, panel, &app_data, PROJECT_BRANCH[2]) =>
        {
            if run.first_child_entry.is_none() {
                run.first_child_entry = Some(started.elapsed());
                run.step = Step::ChangeVisitedFolders;
            } else {
                run.child_reentry.get_or_insert_with(|| started.elapsed());
                if find_picker_button(world, panel, OLD_PROJECT).is_none()
                    || [RENAMED_PROJECT, ORDINARY_DIRECTORY, manifest].into_iter()
                        .any(|label| find_picker_button(world, panel, label).is_some()) {
                    return Err("再次进入 AppData 时应仍显示改名前的目录和刷新前的工程列表".into());
                }
                if capture(world, run, CACHED_SCREENSHOT)? { run.step = Step::RefreshNested; }
            }
        }
        Step::ChangeVisitedFolders if !picker_has_status(world, panel, &SCAN_PENDING)
            && find_picker_button(world, panel, OLD_PROJECT).is_some() =>
        {
            if ["Local", "LocalLow", ORDINARY_DIRECTORY, manifest].into_iter()
                .any(|label| find_picker_button(world, panel, label).is_some()) {
                return Err("AppData 初始工程列表包含无工程分支或额外清单".into());
            }
            // 两层都已完整浏览后从磁盘改名并新增清单，可直接观察复访是否偷读当前层或重扫子树。
            fs::rename(app_data.join(OLD_PROJECT), app_data.join(RENAMED_PROJECT)).map_err(io)?;
            let source = run.fixture.root.join(manifest);
            for path in [user.join(manifest), app_data.join(manifest), new_manifest()] {
                fs::copy(&source, path).map_err(io)?;
            }
            run.step = Step::BackToParent;
        }
        Step::CheckParentReturn(started)
            if picker_directory_ready(world, panel, &user, PROJECT_BRANCH[1]) =>
        {
            if find_picker_button(world, panel, manifest).is_some() {
                return Err("按 ↑ 返回 wcz 时意外显示了外部新增的直属清单".into());
            }
            run.parent_return = Some(started.elapsed());
            run.step = Step::EnterNested { level: 1, clicked: false };
        }
        Step::CheckLeaf if picker_directory_ready(world, panel, &app_data.join(PROJECT_BRANCH[2]), manifest) => {
            run.step = Step::BackFromNested(PROJECT_BRANCH.len());
        }
        Step::BackFromNested(0)
            if !picker_has_status(world, panel, &SCAN_PENDING)
                && picker_directory_ready(world, panel, &parent, &run.fixture.name) =>
        {
            if !filter_matches(world, panel, run, Filter::Project, FilterRows::Parent) {
                return Err("逐层退回后，夹具根目录的工程筛选结果不符".into());
            }
            run.step = Step::OpenFilter(Filter::Rust, FilterRows::Parent);
        }
        Step::CheckNestedRefresh
            if !picker_has_status(world, panel, &SCAN_PENDING)
                && picker_directory_ready(world, panel, &app_data, manifest) =>
        {
            if find_picker_button(world, panel, ORDINARY_DIRECTORY).is_none()
                || find_picker_button(world, panel, RENAMED_PROJECT).is_none()
                || find_picker_button(world, panel, OLD_PROJECT).is_some() {
                return Err("按 F5 后，深层新增工程或目录改名没有准确反映到 AppData 列表".into());
            }
            if capture(world, run, REFRESHED_SCREENSHOT)? {
                for path in [user.join(manifest), app_data.join(manifest), new_manifest()] {
                    fs::remove_file(path).map_err(io)?;
                }
                run.step = Step::EnterNested { level: 2, clicked: false };
            }
        }
        Step::CaptureFilterMenu if ["工程", "Rust 项目", "全部"].into_iter().all(|label| {
            find_picker_button(world, panel, label).is_some()
        }) => {
            if capture(world, run, FILTER_SCREENSHOT)? {
                run.step = Step::ChooseFilter(Filter::Rust, FilterRows::Parent);
            }
        }
        Step::VerifyCancel if panel.is_none() && page == Page::Start => run.step = Step::ReopenStart,
        Step::VerifyDriveCancel if panel.is_none() && page == Page::Start => run.step = Step::OpenNew,
        Step::VerifyEscape if panel.is_none() && page == Page::New => run.step = Step::ToggleMenu(MenuPick::Broken),
        Step::WaitFailure if panel.is_none() && page == Page::New && run.command_seen => {
            let model = world.resource::<WorkspaceModel>();
            if model.project.is_some() {
                return Err("坏清单已被采用为当前工程".into());
            }
            if !model.busy && model.status.contains(BROKEN_NOTICE)
                && super::visible_status(world, BROKEN_NOTICE) {
                run.failure = world.resource::<WorkspaceModel>().status.clone();
                run.command_seen = false;
                run.step = Step::ToggleMenu(MenuPick::Junction);
            }
        }
        Step::CaptureJunction if find_picker_button(world, panel, "选择").is_some() => {
            if capture(world, run, SCREENSHOT)? {
                run.step = Step::ConfirmJunction;
            }
        }
        Step::WaitOpened if panel.is_none() && run.command_seen && page == Page::Editor => {
            let model = world.resource::<WorkspaceModel>();
            if let Some(project) = &model.project && !model.busy {
                if project.root != run.fixture.root || project.name != run.fixture.name {
                    return Err(format!("宿主采用了其他工程：{project:?}"));
                }
                // 核对真实采用回执和原主窗口标题后，通知宿主按生产关闭协议清理自有作者。
                let window = world.query_filtered::<&Window, With<PrimaryWindow>>().single(world).map_err(io)?;
                if window.title.starts_with(&run.fixture.name) {
                    run.step = Step::WaitClosed;
                    world.write_message(WorkspaceCommand::CloseProject);
                }
            }
        }
        Step::WaitClosed if page == Page::Start => {
            let model = world.resource::<WorkspaceModel>();
            if model.project.is_none() && !model.busy && model.status.contains("工程已关闭") {
                publish_report(world, run)?;
                return Ok(true);
            }
        }
        Step::CaptureDrives
            if picker_address(world, panel, COMPUTER)
                && find_picker_button(world, panel, &run.start_drive).is_some()
                && run.system_drive.as_ref().is_none_or(|drive| find_picker_button(world, panel, drive).is_some()) =>
        {
            if capture(world, run, DRIVES_SCREENSHOT)? {
                run.drives = visible_drives(world, panel.expect("已找到盘符页"));
                run.entered_drive = run.system_drive.as_ref()
                    .filter(|drive| !drive.eq_ignore_ascii_case(&run.start_drive))
                    .cloned().unwrap_or_else(|| run.start_drive.clone());
                run.step = Step::EnterDrive { clicked: false };
            }
        }
        _ => {}
    }
    Ok(false)
}

fn publish_report(world: &mut World, run: &Run) -> Result<(), String> {
    let window = world.query_filtered::<&Window, With<PrimaryWindow>>().single(world).map_err(io)?;
    let (Some(first_child_entry), Some(parent_return), Some(child_reentry)) =
        (run.first_child_entry, run.parent_return, run.child_reentry)
    else {
        return Err("父子目录导航计时未完成".into());
    };
    let parent = run.directory.join("Projects").join(PROJECT_BRANCH[0]);
    let evidence = json!({
        "passed": true, "project": run.fixture.root, "name": run.fixture.name,
        "pid": std::process::id(), "window_title_after_close": window.title,
        "start_and_menu_open_picker_directly": true, "cancel_and_escape_keep_current_page": true,
        "broken_open_status": run.failure, "junction": run.junction, "junction_opened": true,
        "author_closed": true, "screenshot": SCREENSHOT,
        "filters": {"default_restored_on_reopen": true, "strict_directory_and_manifest_rows": true,
            "ignored_directories": IGNORED_DIRECTORIES,
            "nested_feathrise": PROJECT_BRANCH, "nested_rust": RUST_BRANCH,
            "nested_feathrise_manifest_visited": true, "ignored_only_branch": CACHE_BRANCH,
            "f5_discovered_nested_feathrise": NEW_PROJECT_BRANCH,
            "menu": FILTER_SCREENSHOT, "project": PROJECT_SCREENSHOT, "rust": RUST_SCREENSHOT, "all": ALL_SCREENSHOT},
        "navigation": {
            "parent": crate::project::display_path(&parent),
            "child": crate::project::display_path(&parent.join(PROJECT_BRANCH[1])),
            "ready_rows": {"parent": PROJECT_BRANCH[1], "child": PROJECT_BRANCH[2]},
            "parent_return_without_loading": true, "child_reentry_without_loading": true,
            "parent_and_child_kept_previous_listing": true,
            "f5_renamed_directory": {"removed": OLD_PROJECT, "shown": RENAMED_PROJECT},
            "before_f5": CACHED_SCREENSHOT, "after_f5": REFRESHED_SCREENSHOT,
            "first_entry_ms": first_child_entry.as_secs_f64() * 1_000.,
            "parent_return_ms": parent_return.as_secs_f64() * 1_000.,
            "child_reentry_ms": child_reentry.as_secs_f64() * 1_000.,
        },
        "drives": {"visible": run.drives, "start": run.start_drive, "entered": run.entered_drive,
            "confirmed": run.start_drive, "back_to_computer": true, "cancel_kept_start_page": true, "filter": "all",
            "screenshot": DRIVES_SCREENSHOT}
    });
    fs::write(run.directory.join(REPORT), serde_json::to_vec_pretty(&evidence).map_err(io)?).map_err(io)
}

fn capture(world: &mut World, run: &mut Run, name: &str) -> Result<bool, String> {
    if let Some(receiver) = &run.capture {
        return match receiver.try_recv() {
            Ok(result) => {
                run.capture = None;
                result
            }
            Err(async_channel::TryRecvError::Empty) => Ok(false),
            Err(async_channel::TryRecvError::Closed) => Err("GPU 截图回执丢失".into()),
        };
    }
    let (sender, receiver) = async_channel::bounded(1);
    let path = run.directory.join(name);
    // 只读取原主窗口渲染结果，图片编码在 IO 线程完成。
    world
        .spawn(Screenshot::primary_window())
        .observe(move |event: On<ScreenshotCaptured>| {
            let image = event.image.clone();
            let sender = sender.clone();
            let path = path.clone();
            IoTaskPool::get()
                .spawn(async move {
                    let result = image.try_into_dynamic().map_err(io).and_then(|image| {
                        let image = image.to_rgb8();
                        let mut pixels = image.pixels();
                        // 首个 GPU 回读可能只有清屏色，留在当前步骤等待真正绘制的画面。
                        if pixels.next().is_none_or(|first| pixels.all(|pixel| pixel == first)) {
                            return Ok(false);
                        }
                        image.save(path).map_err(io)?;
                        Ok(true)
                    });
                    let _ = sender.send(result).await;
                })
                .detach();
        });
    run.capture = Some(receiver);
    Ok(false)
}
