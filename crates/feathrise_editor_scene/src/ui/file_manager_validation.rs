//! 桌面文件窗口真交互验收；只有显式validation和宿主核验过的自建工程才会安装驱动。

pub(crate) mod evidence;
mod assets;
mod asset_references;
mod blender;
mod project_rules;
mod wheel;
pub(crate) use project_rules::{replace_validation_field, reveal_rules_control};
use asset_references::ReferenceSample;

use super::asset_preview::{sidebar::validation_glb_more_toggle,
    types::{AssetPreviewAction, AssetPreviewContent, AssetPreviewPhase, AssetPreviewState}};
use super::file_manager::{
    FileAction, FileContextLabel, FileContextPanel, FileList, FileManagerButton, FileManagerCommand, FileManagerState, FileNameInput, FileResizeHandle, FileRow,
    FileTaskButton, FileTitleBar, FileWindowStrip, OpenFileWindow, OpenManagedFile,
};
use super::sidebars::{EditorNavigatorTab, EditorSidebarTab, SceneEditorSidebarTabButton};
use super::status_bar::{ITEMS_PER_PAGE, StatusAction, StatusButton, StatusPopup, StatusText, StatusTextRole};
use crate::resources::{SceneEditorNumericScrubMouseGuard, SceneEditorState};
use crate::standalone::validation_fixture::{key_state, window_event};
use bevy::{
    app::AppExit,
    input::{ButtonState, keyboard::Key, mouse::MouseButtonInput},
    input_focus::InputFocus,
    math::DVec2,
    prelude::*,
    text::{EditableText, TextLayoutInfo},
    window::{Ime, PrimaryWindow, WindowFocused},
};
use feathrise_editor_project_browser_model::file_operations::{FileOperationKind, FileOperationService, FileSources};
use feathrise_editor_ui::UiInteraction;
use serde_json::{Map, Value, json};
use std::{fs, path::{Path, PathBuf}, time::{Duration, Instant}};

const REFERENCE_PRESET: &str = "config/引用预设.building_presets.json";
const SOURCE_ASSET: &str = "整理来源/move-me.glb";
const MOVED_ASSET: &str = "整理目标/move-me.glb";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Stage {
    OpenSource, FixedSelection, FixedBlankContext, FixedBlankEscape, FixedBlankCopy, FixedBlankVerify,
    FixedEntry, FixedRootReady, EnterAssets, EnterSource, SourceReady, BlenderMenu, BlenderRoot, BlenderWait,
    ReferenceMenu(ReferenceSample), ReferenceResults(ReferenceSample), CloseReferences,
    OpenSecond, SecondReady, TargetUp, TargetEnter, TargetReady,
    CopySelect, CopyCommand, CopyTarget, CopyPaste, CopyWait,
    CheckReferencePreset { repaired: bool }, CutSelect, CutCommand, CutTarget, CutPaste, CutReview, CutWait,
    CheckMovedSelection, OpenMovedAsset, MovedReferenceMenu, CopyMovedReference, VerifyMovedReference,
    NestedSource, NestedDrag, NestedWait,
    NewFolderCommand, NameNewFolder, NewFolderWait,
    NewTextCommand, NameNewText, NewTextWait, NewMarkdownCommand, NameNewMarkdown, NewMarkdownWait,
    NewGlbCommand, NameNewGlb, NewGlbWait, VerifyNewFiles,
    RenameSelect, RenameCommand, NameRename, RenameWait,
    DeleteSelect, DeleteCommand, DeleteConfirm, DeleteWait,
    DragWindow, ResizeWindow, CaptureDesktop, Maximize, VerifyMaximize, RestoreSize,
    Minimize, VerifyMinimize, RestoreTask, VerifyRestore, CaptureRestored, CloseWindow, VerifyClose,
    SingleMinimize, SingleRestore, SingleRestored, OpenCrowded, SwitchCrowded, CaptureCrowded,
    ListWheel(usize), WheelDrag, WheelDragSave, SetWheelSpeed(bool), ReadWheelSpeed, SelectCancelSources, CloseCrowded,
    OpenFileDetails, StartCancelCopy, CancelCopy, ReadFileReceipt, ReadNextFileReceiptPage, CloseFileDetails, Assets,
    OpenReferenceScene(bool), VerifyReferenceScene(bool), SaveWheelForReopen, ReopenWheel, Complete,
}

#[derive(Resource)]
struct Run {
    work: PathBuf,
    project: PathBuf,
    source: PathBuf,
    destination: PathBuf,
    source_window: Option<u64>,
    target_window: Option<u64>,
    started: Instant,
    stage_started: Instant,
    stage: Stage,
    click: Option<(Entity, bool)>,
    first_directory_click: bool,
    second_directory_click_at: Option<Instant>,
    right: Option<(DVec2, u8)>,
    menu_step: u8,
    pointer: Option<DVec2>,
    drag: Option<(Entity, DVec2, DVec2, u8)>,
    typed: u8,
    receipt: u64,
    cancel_sources: FileSources,
    rect_before: Option<Rect>,
    restored: Option<Rect>,
    blocked_seen: bool,
    capture: Option<evidence::CaptureTask>,
    disk_read: Option<evidence::DiskTask>,
    blender: Option<blender::Task>,
    steps: Map<String, Value>,
    screenshots: Map<String, Value>,
}

/// 验收宿主启动前与实际窗口挂载时使用同一份阶段清单，避免重开窗口只通过其中一层。
pub const PROJECT_RULES_VALIDATION_PHASES: &[&str] = &["empty", "draw-reopen", "edit", "reopen", "paging"];

pub fn install(app: &mut App, work: PathBuf, project: PathBuf) -> Result<(), String> {
    let owner: Value = serde_json::from_slice(&fs::read(work.join(".file-manager-owner.json"))
        .map_err(|error| error.to_string())?).map_err(|error| error.to_string())?;
    if work.canonicalize().ok().as_ref() != Some(&work)
        || project != work.join("project") || project.canonicalize().ok().as_ref() != Some(&project)
        || owner["purpose"] != "owned-file-manager-validation"
        || owner["work"] != json!(work) || owner["project"] != json!(project)
    {
        return Err("文件桌面驱动拒绝未核验归属的工程".into());
    }
    if let Ok(phase) = std::env::var("FEATHRISE_PROJECT_RULES_VALIDATION") {
        if !PROJECT_RULES_VALIDATION_PHASES.contains(&phase.as_str()) || fs::read(work.join(".project-rules-fixture")).ok().as_deref() != Some(b"project-rules-v1") {
            return Err("工程规则驱动拒绝未核验的阶段或夹具".into());
        }
        return project_rules::install(app, work, phase);
    }
    if let Ok(phase) = std::env::var("FEATHRISE_UI_BSN_VALIDATION") {
        return super::asset_preview::documents::ui_layout::validation::install(app, work, phase);
    }
    if let Ok(phase)=std::env::var("FEATHRISE_CINEMATIC_AUTHOR_VALIDATION") {
        return super::asset_preview::documents::cinematic::validation::install(app,work,phase);
    }
    if let Ok(phase) = std::env::var("FEATHRISE_ANIMATION_CONTROLLER_AUTHOR_VALIDATION") {
        return super::asset_preview::documents::animation_controller::validation::install(app, work, phase);
    }
    // 归属仍使用 canonical 身份核验；浏览行遵循展示路径，统一移除 Windows 扩展前缀再比较。
    let project = crate::ui::external_files::platform_path(&project);
    let reopen = std::env::var("FEATHRISE_FILE_INPUT_REOPEN_VALIDATION").as_deref() == Ok("1");
    let work = if reopen { work.join("input-reopen") } else { work };
    let now = Instant::now();
    app.insert_resource(Run {
        source: project.join("assets/整理来源"), destination: project.join("assets/整理目标"), work, project,
        source_window: None, target_window: None, started: now, stage_started: now,
        stage: if reopen { Stage::ReopenWheel } else { Stage::OpenSource },
        click: None, first_directory_click: false, second_directory_click_at: None,
        right: None, menu_step: 0, pointer: None, drag: None, typed: 0, receipt: 0,
        cancel_sources: FileSources::default(), rect_before: None, restored: None,
        blocked_seen: false, capture: None, disk_read: None, blender: None, steps: Map::new(), screenshots: Map::new(),
    }).add_systems(PreUpdate, hold_pointer.before(bevy::ui::UiSystems::Focus))
        .add_systems(Update, fixture_focus.before(crate::SceneEditorSystemSet::Input))
        .add_systems(Last, drive);
    Ok(())
}

fn hold_pointer(world: &mut World) {
    let destination = world.get_resource::<Run>().and_then(|run| {
        if let Some((_, origin, destination, frame)) = run.drag {
            let frame = frame.saturating_sub(1);
            Some(if frame < 2 { origin } else { origin.lerp(destination, ((frame - 1) as f64 / 4.).min(1.)) })
        } else if let Some((position, _)) = run.right {
            Some(position)
        } else {
            run.click.and_then(|(entity, _)| world.get::<UiGlobalTransform>(entity).map(|transform| transform.translation.as_dvec2())).or(run.pointer)
        }
    });
    let Some(destination) = destination else { return; };
    let Some(window) = world.query_filtered::<Entity, With<PrimaryWindow>>().iter(world).next() else { return; };
    // 与原绑骨实窗专项一致，防止Winit重报实体光标覆盖逐帧内部指针；不改变生产捕获状态。
    move_cursor(world, window, destination);
}

pub(crate) fn fixture_focus(world: &mut World) {
    let mut windows = world.query_filtered::<(Entity, &mut Window), With<PrimaryWindow>>();
    let Ok((entity, mut window)) = windows.single_mut(world) else { return; };
    if !window.focused {
        // 内部键鼠走正式焦点门。恢复夹具窗口状态时与窗口后端一样同时投递两种焦点事件。
        window.focused = true;
        window_event(world, WindowFocused { window: entity, focused: true });
    }
}

fn drive(world: &mut World) {
    world.resource_scope(|world, mut run: Mut<Run>| {
        if run.stage == Stage::Complete { return; }
        run.blocked_seen |= world.get_resource::<SceneEditorNumericScrubMouseGuard>().is_some_and(|guard| guard.blocked());
        let outcome = if run.started.elapsed() > Duration::from_secs(240)
            || run.stage_started.elapsed() > Duration::from_secs(match run.stage {
                Stage::Assets => 120,
                Stage::BlenderWait => 40,
                _ => 25,
            }) {
            Err(format!("文件桌面等待 {:?} 超时", run.stage))
        } else { advance(world, &mut run) };
        let error = match outcome {
            Ok(Some(Stage::Complete)) => None,
            Ok(Some(next)) => { run.stage = next; run.stage_started = Instant::now(); run.typed = 0; return; }
            Ok(None) => return,
            Err(error) => Some(error),
        };
        let title = world.query_filtered::<&Window, With<PrimaryWindow>>().iter(world).next().map(|window| window.title.clone());
        let report = json!({"schema":1,"passed":error.is_none(),"error":error,"pid":std::process::id(),"title":title,
            "stage":format!("{:?}",run.stage),"elapsed_seconds":run.started.elapsed().as_secs_f32(),
            "source":"真实Feathrise编辑器+Bevy WindowEvent+原文件业务服务", "os_input_verified":false,
            "fixed_sidebar_entry_verified":run.steps.contains_key("fixed_sidebar_entry"),"steps":run.steps,"screenshots":run.screenshots,
            "context_menu_verified":run.steps.contains_key("fixed_sidebar_context_menu"),
            "menu_width_verified":(["files-context-menu.png", "files-new-submenu.png"].iter()
                .all(|name| run.screenshots.get(*name).is_some_and(|shot| shot["measured_width"].is_object()))),
            "new_file_types_verified":run.steps.contains_key("new_files_reread"),
            "mouse_guard_observed":run.blocked_seen,"windows":windows_proof(world)});
        let written = evidence::report(&run.work.join("window.json"), &report);
        if let Err(error) = &written { error!("写入文件桌面专项报告失败：{error}"); }
        run.stage = Stage::Complete;
        world.write_message(if error.is_none() && written.is_ok() { AppExit::Success } else { AppExit::error() });
    });
}

fn advance(world: &mut World, run: &mut Run) -> Result<Option<Stage>, String> {
    let Some(window) = world.query_filtered::<Entity, With<PrimaryWindow>>().iter(world).next() else { return Ok(None); };
    let source = run.source_window.unwrap_or(0);
    let target = run.target_window.unwrap_or(0);
    let next = match run.stage {
        Stage::OpenSource => {
            if !world.get_resource::<SceneEditorState>().is_some_and(|editor| editor.open && editor.pending_scene_transition.is_none())
                || !world.contains_resource::<FileManagerState>() { return Ok(None); }
            if std::env::var("FEATHRISE_FILE_MANAGER_BLENDER_PROBE").as_deref() == Ok("glb-root") {
                if world.get_resource::<crate::workbench::WorkbenchModel>().is_some_and(|model| !model.visible || model.modal || model.busy) {
                    return Ok(None);
                }
                // 直接走文件双击的打开命令，避免浮窗遮挡中央标签左侧的 GLB 树。
                world.write_message(OpenManagedFile { path: run.source.join("move-me.glb") });
                return Ok(Some(Stage::BlenderRoot));
            }
            let tab = visible(world, |tab: &SceneEditorSidebarTabButton| tab.0 == EditorSidebarTab::Navigator(EditorNavigatorTab::Assets));
            let Some(tab) = tab else { return Ok(None); };
            let label = descendant_text(world, tab);
            if label.trim() != "文件" { return Ok(None); }
            if !click(world, &mut run.click, window, Some(tab)) { return Ok(None); }
            run.steps.insert("files_sidebar_label".into(), json!(label));
            Stage::FixedSelection
        }
        Stage::FixedSelection => {
            let index = world.get_resource::<crate::asset_catalog::project_files::EditorProjectFileCatalog>()
                .filter(|catalog| !catalog.is_loading())
                .and_then(|catalog| catalog.entries.iter().position(|entry| entry.asset_path == "Cargo.toml"));
            let Some(index) = index else { return Ok(None); };
            let row = visible(world, |row: &super::project_browser::ProjectFileRow| row.entry_index == Some(index));
            if !click(world, &mut run.click, window, row) { return Ok(None); }
            Stage::FixedBlankContext
        }
        Stage::FixedBlankContext => {
            let Some(position) = fixed_blank_position(world) else { return Ok(None); };
            run.pointer = Some(position);
            if !right_click(world, &mut run.right, window, position) { return Ok(None); }
            if !world.resource::<FileManagerState>().context_menu_open() { return Err("固定栏目录空白右键没有打开文件菜单".into()); }
            Stage::FixedBlankEscape
        }
        Stage::FixedBlankEscape => {
            key(world, window, KeyCode::Escape, Key::Escape);
            Stage::FixedBlankCopy
        }
        Stage::FixedBlankCopy => {
            if world.resource::<FileManagerState>().context_menu_open() { return Ok(None); }
            if !world.resource::<super::file_manager::FixedFileSelection>().selected.is_empty() {
                return Err("右键空白取消菜单后恢复了之前的固定栏物理文件选择".into());
            }
            if run.typed == 0 { key_state(world, window, KeyCode::ControlLeft, Key::Control, ButtonState::Pressed); run.typed = 1; return Ok(None); }
            if run.typed == 1 { key(world, window, KeyCode::KeyC, Key::Character("c".into())); run.typed = 2; return Ok(None); }
            key_state(world, window, KeyCode::ControlLeft, Key::Control, ButtonState::Released);
            Stage::FixedBlankVerify
        }
        Stage::FixedBlankVerify => {
            let state = world.resource::<FileManagerState>();
            if !state.notice.contains("请先选择") { return Ok(None); }
            if !world.resource::<super::file_manager::FixedFileSelection>().selected.is_empty() { return Err("空白复制命令借用了旧文件选择".into()); }
            run.steps.insert("fixed_blank_cancel_keeps_empty_selection".into(), json!({"input":"选择Cargo.toml→空白右键→Esc→Ctrl+C", "notice":state.notice}));
            run.pointer = None;
            Stage::FixedEntry
        }
        Stage::FixedEntry => {
            if !world.resource::<FileManagerState>().context_menu_open() && run.menu_step == 0 {
                let tools = world.query::<(&FileManagerButton, &ComputedNode, &InheritedVisibility)>().iter(world)
                    .filter(|(button, node, visible)| button.window.is_none() && node.size().min_element() > 1. && visible.get()
                        && matches!(button.action, FileAction::NewWindow | FileAction::Copy | FileAction::Cut | FileAction::Paste
                            | FileAction::Delete | FileAction::NewFolder | FileAction::Rename)).count();
                if tools != 0 { return Err("固定文件栏仍存在常驻整理按钮".into()); }
                run.steps.insert("fixed_sidebar_toolbar_removed".into(), json!(true));
            }
            if !context_command(world, run, window, None, FileAction::NewWindow)? { return Ok(None); }
            run.steps.insert("fixed_sidebar_context_menu".into(), json!({"action":"NewWindow", "input":"真实右键按下/释放与菜单左键按下/释放"}));
            Stage::FixedRootReady
        }
        Stage::FixedRootReady => {
            let state = world.resource::<FileManagerState>();
            let Some(browser) = state.windows.iter().find(|browser| !browser.loading) else { return Ok(None); };
            let id = browser.id;
            let directory = browser.directory().ok_or("固定文件栏新窗没有打开目录")?.to_path_buf();
            let Some(refresh) = visible(world, |button: &FileManagerButton| {
                button.window == Some(id) && button.action == FileAction::Refresh
            }) else { return Ok(None); };
            let shared_icon = super::asset_icons::REFRESH;
            let image = world.get::<Children>(refresh).into_iter().flat_map(|children| children.iter())
                .find_map(|entity| world.get::<ImageNode>(entity));
            if !image.and_then(|image| image.image.path()).is_some_and(|path| path.path() == Path::new(shared_icon)) {
                return Err("浮窗刷新按钮没有使用共用的刷新图标".into());
            }
            run.source_window = Some(id);
            run.steps.insert("floating_refresh_icon".into(), json!(shared_icon));
            run.steps.insert("fixed_sidebar_entry".into(), json!({"source":"Files页目录空白右键的真实NewWindow菜单项", "window":id,"initial_path":directory}));
            if same_path(Some(&directory), &run.project.join("assets")) { Stage::EnterSource }
            else if same_path(Some(&directory), &run.project) { Stage::EnterAssets }
            else { return Err(format!("固定文件栏新窗没有打开当前工程目录：{}", directory.display())); }
        }
        Stage::EnterAssets => {
            let path = run.project.join("assets");
            if !open_directory(world, run, window, source, &path)? { return Ok(None); }
            Stage::EnterSource
        }
        Stage::EnterSource => {
            let path = run.source.clone();
            if !open_directory(world, run, window, source, &path)? { return Ok(None); }
            Stage::SourceReady
        }
        Stage::SourceReady => {
            let state = world.resource::<FileManagerState>();
            let Some(browser) = state.windows.iter().find(|browser| same_path(browser.directory(), &run.source) && !browser.loading) else { return Ok(None); };
            if browser.entries.len() != 4 { return Ok(None); }
            run.source_window = Some(browser.id);
            if visible(world, |_: &FileWindowStrip| true).is_some() { return Err("单个可见文件窗仍显示窗口按钮".into()); }
            let Some(proof) = evidence::capture(world, &mut run.capture, &run.work.join("files-status-single.png"))? else { return Ok(None); };
            run.screenshots.insert("files-status-single.png".into(), proof);
            if blender::enabled() { Stage::BlenderMenu } else { Stage::ReferenceMenu(ReferenceSample::Fixed) }
        }
        Stage::BlenderMenu => {
            if !blender::open(world, run, window, source)? { return Ok(None); }
            Stage::BlenderWait
        }
        Stage::BlenderRoot => {
            if !blender::open_root(world, run, window)? { return Ok(None); }
            Stage::BlenderWait
        }
        Stage::BlenderWait => {
            let Some(proof) = blender::poll(world, run)? else { return Ok(None); };
            run.steps.insert("blender_file_import".into(), proof);
            Stage::Complete
        }
        Stage::ReferenceMenu(sample) => {
            if sample != ReferenceSample::Fixed && !activate(world, run, window, source) { return Ok(None); }
            if !asset_references::open(world, run, window, source, sample)? { return Ok(None); }
            Stage::ReferenceResults(sample)
        }
        Stage::ReferenceResults(sample) => {
            if !asset_references::verify(world, run, sample)? { return Ok(None); }
            match sample {
                ReferenceSample::Fixed => Stage::ReferenceMenu(ReferenceSample::Floating),
                ReferenceSample::Floating => Stage::ReferenceMenu(ReferenceSample::Unused),
                ReferenceSample::Unused => Stage::CloseReferences,
            }
        }
        Stage::CloseReferences => {
            if !asset_references::close(world, run, window) { return Ok(None); }
            if std::env::var("FEATHRISE_FILE_MANAGER_REFERENCES_PROBE").as_deref() == Ok("1") {
                Stage::Complete
            } else {
                Stage::OpenSecond
            }
        }
        Stage::OpenSecond => {
            if !activate(world, run, window, source) { return Ok(None); }
            if !context_command(world, run, window, Some(source), FileAction::NewWindow)? { return Ok(None); }
            Stage::SecondReady
        }
        Stage::SecondReady => {
            let state = world.resource::<FileManagerState>();
            let Some(browser) = state.windows.iter().find(|browser| browser.id != source && same_path(browser.directory(), &run.source) && !browser.loading) else { return Ok(None); };
            run.target_window = Some(browser.id);
            Stage::TargetUp
        }
        Stage::TargetUp => {
            if !button(world, run, window, Some(target), FileAction::Up) { return Ok(None); }
            Stage::TargetEnter
        }
        Stage::TargetEnter => {
            let path = run.destination.clone();
            if !open_directory(world, run, window, target, &path)? { return Ok(None); }
            Stage::TargetReady
        }
        Stage::TargetReady => {
            if !path_ready(world, source, &run.source) { return Err("第二个窗口导航改写了首窗目录".into()); }
            run.steps.insert("independent_navigation".into(), windows_proof(world));
            Stage::CopySelect
        }
        Stage::CopySelect => {
            let path = run.source.join("copy-me.txt");
            if !activate(world, run, window, source) || !select(world, run, window, source, &path) { return Ok(None); }
            Stage::CopyCommand
        }
        Stage::CopyCommand => {
            if !context_command(world, run, window, Some(source), FileAction::Copy)? { return Ok(None); }
            Stage::CopyTarget
        }
        Stage::CopyTarget => { if !activate(world, run, window, target) { return Ok(None); } Stage::CopyPaste }
        Stage::CopyPaste => { if !context_command(world, run, window, Some(target), FileAction::Paste)? { return Ok(None); } Stage::CopyWait }
        Stage::CopyWait => {
            if !receipt(world, run, FileOperationKind::Copy, "copy")? { return Ok(None); }
            // 用浮窗双击发布的原业务命令打开夹具，剪切及确认仍走后续实际菜单输入。
            world.write_message(OpenManagedFile { path: run.project.join("assets").join(REFERENCE_PRESET) });
            Stage::CheckReferencePreset { repaired: false }
        }
        Stage::CheckReferencePreset { repaired } => {
            let Some(text) = super::asset_preview::documents::validation::loaded_text(world, REFERENCE_PRESET)
                .filter(|text| text.settled) else { return Ok(None); };
            let Some(tab_id) = text.tab_id else { return Ok(None); };
            let expected = if repaired { MOVED_ASSET } else { SOURCE_ASSET };
            if repaired {
                let before = &run.steps["open_reference_preset_tab"];
                if before["tab_id"] != tab_id { return Err("引用发布更换了原正文标签".into()); }
                if before["generation"] == text.generation { return Ok(None); } // 回执先于异步正文采用。
            }
            let catalog: feathrise_scene_content::BuildingPresetCatalogAsset = serde_json::from_str(text.source)
                .map_err(|error| format!("已打开的引用预设正文无法解析：{error}"))?;
            if text.dirty || catalog.presets.len() != 1 || catalog.presets[0].asset_path != expected {
                return Err(format!("已打开的引用预设应采用已保存的模型路径 {expected}"));
            }
            let step = if repaired { "repaired_reference_preset_tab" } else { "open_reference_preset_tab" };
            let input = if repaired { "同一标签采用文件发布后的异步核对" } else { "浮窗双击发布的 OpenManagedFile 业务命令" };
            run.steps.insert(step.into(), json!({"path":REFERENCE_PRESET,"tab_id":tab_id,"generation":text.generation,
                "asset_path":catalog.presets[0].asset_path,"dirty":text.dirty,"input":input}));
            if repaired { Stage::CheckMovedSelection } else { Stage::CutSelect }
        }
        Stage::CutSelect => {
            let path = run.source.join("move-me.glb");
            if !activate(world, run, window, source) || !select(world, run, window, source, &path) { return Ok(None); }
            if world.resource::<SceneEditorState>().selected_asset.as_deref() != Some(SOURCE_ASSET) {
                return Ok(None);
            }
            Stage::CutCommand
        }
        Stage::CutCommand => { if !context_command(world, run, window, Some(source), FileAction::Cut)? { return Ok(None); } Stage::CutTarget }
        Stage::CutTarget => { if !activate(world, run, window, target) { return Ok(None); } Stage::CutPaste }
        Stage::CutPaste => { if !context_command(world, run, window, Some(target), FileAction::Paste)? { return Ok(None); } Stage::CutReview }
        Stage::CutReview => {
            let confirm = visible(world, |button: &FileManagerButton| button.action == FileAction::Confirm);
            if confirm.is_none() { return Ok(None); }
            let name = "files-reference-preview.png";
            if !run.screenshots.contains_key(name) {
                let mut texts = world.query::<(&Text, &InheritedVisibility)>();
                if !texts.iter(world).any(|(text, visible)| visible.get()
                    && ["引用场景甲", "引用场景乙", "引用预设"].iter().all(|item| text.0.contains(item))) { return Ok(None); }
                let Some(proof) = evidence::capture(world, &mut run.capture, &run.work.join(name))? else { return Ok(None); };
                run.screenshots.insert(name.into(), proof);
            }
            if !click(world, &mut run.click, window, confirm) { return Ok(None); }
            Stage::CutWait
        }
        Stage::CutWait => { if !receipt(world, run, FileOperationKind::Move, "cut_paste_move")? { return Ok(None); } Stage::CheckReferencePreset { repaired: true } }
        Stage::CheckMovedSelection => {
            if world.resource::<SceneEditorState>().selected_asset.as_deref() != Some(MOVED_ASSET) {
                return Err("移动回执已采用，资产属性仍未跟随实际目标".into());
            }
            let preview = world.resource::<AssetPreviewState>();
            if preview.selected_path.as_deref() != Some(MOVED_ASSET)
                || !matches!(preview.content, AssetPreviewContent::Model { phase: AssetPreviewPhase::Ready, .. })
            {
                return Ok(None);
            }
            // 先留证移动后自动跟随，再双击打开同一文件。单击精简属性显示小预览。
            run.steps.insert("moved_asset_preview_follows_receipt".into(), json!({"selected_asset":MOVED_ASSET,"preview_ready":true}));
            run.pointer = None;
            Stage::OpenMovedAsset
        }
        Stage::OpenMovedAsset => {
            if !assets::central(world, MOVED_ASSET) {
                let path = run.destination.join("move-me.glb");
                assets::click_file(world, run, window, target, &path);
                return Ok(None);
            }
            Stage::MovedReferenceMenu
        }
        Stage::MovedReferenceMenu => {
            let toggle = validation_glb_more_toggle(world);
            run.pointer = toggle.and_then(|entity| world.get::<UiGlobalTransform>(entity).map(|transform| transform.translation.as_dvec2()));
            if !click(world, &mut run.click, window, toggle) { return Ok(None); }
            Stage::CopyMovedReference
        }
        Stage::CopyMovedReference => {
            let button = visible(world, |action: &AssetPreviewAction| *action == AssetPreviewAction::CopyPrimaryReference);
            // 释放帧仍停留在真实菜单项，防止 Winit 重报实体光标。
            run.pointer = button.and_then(|entity| world.get::<UiGlobalTransform>(entity).map(|transform| transform.translation.as_dvec2()));
            if !click(world, &mut run.click, window, button) { return Ok(None); }
            Stage::VerifyMovedReference
        }
        Stage::VerifyMovedReference => {
            let expected = format!("{MOVED_ASSET}#Scene0");
            if !run.steps.contains_key("moved_asset_reference_copy") {
                let status = &world.resource::<SceneEditorState>().status;
                if status.starts_with("复制Scene0引用失败") { return Err(status.clone()); }
                if status != &format!("已复制Scene0引用：{expected}") { return Ok(None); }
                let mut clipboard = world.resource_mut::<bevy::clipboard::Clipboard>().fetch_text();
                match clipboard.poll_result() {
                    Some(Ok(text)) if text == expected => {}
                    Some(Ok(_)) => return Err("系统剪贴板内容与移动后的 Scene0 引用不同".into()),
                    Some(Err(error)) => return Err(format!("无法回读 Scene0 引用：{error}")),
                    None => return Ok(None),
                }
                run.steps.insert("moved_asset_reference_copy".into(), json!({"receipt_id":run.receipt,
                    "selected_asset":MOVED_ASSET,"reference":expected,"clipboard_reread":true,
                    "input":"核对移动后自动跟随，双击打开同一 GLB 后从属性更多菜单复制场景引用"}));
            }
            // 复制回执已经冻结，正常预览进度覆盖临时状态时仍继续轮询同一张 GPU 截图。
            let name = "files-moved-asset-reference.png";
            let Some(proof) = evidence::capture(world, &mut run.capture, &run.work.join(name))? else { return Ok(None); };
            run.screenshots.insert(name.into(), proof);
            run.pointer = None;
            Stage::NestedSource
        }
        Stage::NestedSource => { if !activate(world, run, window, source) { return Ok(None); } Stage::NestedDrag }
        Stage::NestedDrag => {
            let path = run.source.join("嵌套");
            let row = visible(world, |row: &FileRow| row.window == source && row.path.as_deref() == Some(path.as_path()));
            let destination = {
                let state = world.resource::<FileManagerState>();
                let Some(browser) = state.windows.iter().find(|browser| browser.id == target) else { return Ok(None); };
                // 窗口采用级联初始位置；取目标底边露出区，窄桌面两窗等宽时也避开上层源窗。
                (browser.rect.max - Vec2::splat(10.)).as_dvec2()
                    * world.get::<Window>(window).unwrap().scale_factor() as f64
            };
            if run.drag.is_none() { key_state(world, window, KeyCode::ControlLeft, Key::Control, ButtonState::Pressed); }
            if !drag(world, &mut run.drag, window, row, destination) { return Ok(None); }
            key_state(world, window, KeyCode::ControlLeft, Key::Control, ButtonState::Released);
            Stage::NestedWait
        }
        Stage::NestedWait => { if !receipt(world, run, FileOperationKind::Copy, "cross_window_ctrl_drag_directory")? { return Ok(None); } Stage::NewFolderCommand }
        Stage::NewFolderCommand => {
            if !activate(world, run, window, target) || !context_command(world, run, window, Some(target), FileAction::NewFolder)? { return Ok(None); }
            Stage::NameNewFolder
        }
        Stage::NameNewFolder => { if !name_prompt(world, run, window, "新建整理目录")? { return Ok(None); } Stage::NewFolderWait }
        Stage::NewFolderWait => { if !receipt(world, run, FileOperationKind::CreateFolder, "create_folder")? { return Ok(None); } Stage::NewTextCommand }
        Stage::NewTextCommand => { if !context_command(world, run, window, Some(target), FileAction::NewText)? { return Ok(None); } Stage::NameNewText }
        Stage::NameNewText => { if !name_prompt(world, run, window, "中文笔记.txt")? { return Ok(None); } Stage::NewTextWait }
        Stage::NewTextWait => { if !receipt(world, run, FileOperationKind::CreateFile, "create_text_file")? { return Ok(None); } Stage::NewMarkdownCommand }
        Stage::NewMarkdownCommand => { if !context_command(world, run, window, Some(target), FileAction::NewMarkdown)? { return Ok(None); } Stage::NameNewMarkdown }
        Stage::NameNewMarkdown => { if !name_prompt(world, run, window, "中文说明.md")? { return Ok(None); } Stage::NewMarkdownWait }
        Stage::NewMarkdownWait => { if !receipt(world, run, FileOperationKind::CreateFile, "create_markdown_file")? { return Ok(None); } Stage::NewGlbCommand }
        Stage::NewGlbCommand => { if !context_command(world, run, window, Some(target), FileAction::NewGlb)? { return Ok(None); } Stage::NameNewGlb }
        Stage::NameNewGlb => { if !name_prompt(world, run, window, "中文空场景.glb")? { return Ok(None); } Stage::NewGlbWait }
        Stage::NewGlbWait => { if !receipt(world, run, FileOperationKind::CreateFile, "create_glb_file")? { return Ok(None); } Stage::VerifyNewFiles }
        Stage::VerifyNewFiles => {
            let Some(proof) = evidence::new_files(&mut run.disk_read, &run.destination)? else { return Ok(None); };
            run.steps.insert("new_files_reread".into(), proof);
            Stage::RenameSelect
        }
        Stage::RenameSelect => {
            let path = run.destination.join("copy-me.txt");
            if !select(world, run, window, target, &path) { return Ok(None); }
            Stage::RenameCommand
        }
        Stage::RenameCommand => { if !context_command(world, run, window, Some(target), FileAction::Rename)? { return Ok(None); } Stage::NameRename }
        Stage::NameRename => { if !name_prompt(world, run, window, "renamed.txt")? { return Ok(None); } Stage::RenameWait }
        Stage::RenameWait => { if !receipt(world, run, FileOperationKind::Rename, "rename")? { return Ok(None); } Stage::DeleteSelect }
        Stage::DeleteSelect => {
            let path = run.source.join("remove-me.txt");
            if !activate(world, run, window, source) || !select(world, run, window, source, &path) { return Ok(None); }
            Stage::DeleteCommand
        }
        Stage::DeleteCommand => { if !context_command(world, run, window, Some(source), FileAction::Delete)? { return Ok(None); } Stage::DeleteConfirm }
        Stage::DeleteConfirm => {
            if receipt(world, run, FileOperationKind::Delete, "recycle_delete")? { return Ok(Some(Stage::DragWindow)); }
            let confirm = visible(world, |button: &FileManagerButton| button.action == FileAction::Confirm);
            if !click(world, &mut run.click, window, confirm) { return Ok(None); }
            Stage::DeleteWait
        }
        Stage::DeleteWait => { if !receipt(world, run, FileOperationKind::Delete, "recycle_delete")? { return Ok(None); } Stage::DragWindow }
        Stage::DragWindow => {
            if !activate(world, run, window, target) { return Ok(None); }
            let before = *run.rect_before.get_or_insert_with(|| browser_rect(world, target).unwrap());
            let title = visible(world, |title: &FileTitleBar| title.window == target);
            let position = title.and_then(|entity| world.get::<UiGlobalTransform>(entity)).map(|value| value.translation.as_dvec2());
            let Some(position) = position else { return Ok(None); };
            let factor = world.get::<Window>(window).unwrap().scale_factor() as f64;
            let destination = run.drag.as_ref().map_or(position + DVec2::new(78., 32.) * factor, |(_, _, destination, _)| *destination);
            if !drag(world, &mut run.drag, window, title, destination) { return Ok(None); }
            let after = browser_rect(world, target).ok_or("拖动后的文件窗口消失")?;
            if before.min.distance(after.min) < 8. { return Err("真实标题栏拖动没有改变窗口位置".into()); }
            run.steps.insert("drag_window".into(), json!({"before":rect_proof(before),"after":rect_proof(after)}));
            run.rect_before = None;
            Stage::ResizeWindow
        }
        Stage::ResizeWindow => {
            let before = *run.rect_before.get_or_insert_with(|| browser_rect(world, target).unwrap());
            let handle = visible(world, |handle: &FileResizeHandle| handle.window == target && handle.edges == 10);
            let position = handle.and_then(|entity| world.get::<UiGlobalTransform>(entity)).map(|value| value.translation.as_dvec2());
            let Some(position) = position else { return Ok(None); };
            let factor = world.get::<Window>(window).unwrap().scale_factor() as f64;
            let destination = run.drag.as_ref().map_or(position + DVec2::new(95., 36.) * factor, |(_, _, destination, _)| *destination);
            if !drag(world, &mut run.drag, window, handle, destination) { return Ok(None); }
            let after = browser_rect(world, target).ok_or("缩放后的文件窗口消失")?;
            if before.size().distance(after.size()) < 8. { return Err("真实边角拖动没有改变窗口尺寸".into()); }
            run.steps.insert("resize_window".into(), json!({"before":rect_proof(before),"after":rect_proof(after)}));
            run.restored = Some(after);
            Stage::CaptureDesktop
        }
        Stage::CaptureDesktop => {
            let Some(glyph) = window_caption_icon(world, target, 4)? else { return Ok(None); };
            let Some(proof) = evidence::capture(world, &mut run.capture, &run.work.join("files-desktop.png"))? else { return Ok(None); };
            run.steps.insert("normal_window_maximize_icon".into(), glyph);
            run.screenshots.insert("files-desktop.png".into(), proof);
            Stage::Maximize
        }
        Stage::Maximize => { if !button(world, run, window, Some(target), FileAction::Maximize) { return Ok(None); } Stage::VerifyMaximize }
        Stage::VerifyMaximize => {
            let state = world.resource::<FileManagerState>();
            let Some(browser) = state.windows.iter().find(|browser| browser.id == target) else { return Ok(None); };
            if !browser.maximized || browser.rect.size().distance(state.bounds.size()) > 2. { return Ok(None); }
            let (rect, bounds) = (browser.rect, state.bounds);
            let Some(glyph) = window_caption_icon(world, target, 8)? else { return Ok(None); };
            let Some(proof) = evidence::capture(world, &mut run.capture, &run.work.join("files-maximized.png"))? else { return Ok(None); };
            run.screenshots.insert("files-maximized.png".into(), proof);
            run.steps.insert("maximize".into(), json!({"rect":rect_proof(rect),"bounds":rect_proof(bounds),"restore_icon":glyph}));
            Stage::RestoreSize
        }
        Stage::RestoreSize => {
            if !button(world, run, window, Some(target), FileAction::Maximize) { return Ok(None); }
            Stage::Minimize
        }
        Stage::Minimize => {
            let state = world.resource::<FileManagerState>();
            let browser = state.windows.iter().find(|browser| browser.id == target).ok_or("还原窗口缺失")?;
            if browser.maximized || Some(browser.rect) != run.restored { return Err("最大化还原没有恢复普通窗口矩形".into()); }
            let Some(glyph) = window_caption_icon(world, target, 4)? else { return Ok(None); };
            if !button(world, run, window, Some(target), FileAction::Minimize) { return Ok(None); }
            run.steps.insert("restored_window_maximize_icon".into(), glyph);
            Stage::VerifyMinimize
        }
        Stage::VerifyMinimize => {
            let state = world.resource::<FileManagerState>();
            let browser = state.windows.iter().find(|browser| browser.id == target).ok_or("最小化错误地关闭了浏览会话")?;
            if !browser.minimized { return Ok(None); }
            if !same_path(browser.directory(), &run.destination) { return Err("最小化丢失文件目录状态".into()); }
            run.steps.insert("minimize_keeps_session".into(), json!({"window":target,"path":browser.directory()}));
            Stage::RestoreTask
        }
        Stage::RestoreTask => {
            let task = visible(world, |task: &FileTaskButton| task.window == target);
            if !click(world, &mut run.click, window, task) { return Ok(None); }
            Stage::VerifyRestore
        }
        Stage::VerifyRestore => {
            let state = world.resource::<FileManagerState>();
            let browser = state.windows.iter().find(|browser| browser.id == target).ok_or("任务栏恢复窗口缺失")?;
            if browser.minimized || state.focused != Some(target) { return Ok(None); }
            if !same_path(browser.directory(), &run.destination) || Some(browser.rect) != run.restored { return Err("任务栏恢复没有保留目录和窗口矩形".into()); }
            run.steps.insert("taskbar_restore".into(), windows_proof(world));
            Stage::CaptureRestored
        }
        Stage::CaptureRestored => {
            let Some(proof) = evidence::capture(world, &mut run.capture, &run.work.join("files-restored.png"))? else { return Ok(None); };
            run.screenshots.insert("files-restored.png".into(), proof);
            Stage::CloseWindow
        }
        Stage::CloseWindow => { if !button(world, run, window, Some(target), FileAction::Close) { return Ok(None); } Stage::VerifyClose }
        Stage::VerifyClose => {
            let state = world.resource::<FileManagerState>();
            if state.windows.iter().any(|browser| browser.id == target) { return Ok(None); }
            if !state.windows.iter().any(|browser| browser.id == source && same_path(browser.directory(), &run.source)) { return Err("关闭目标窗口连带关闭或改写了另一浏览会话".into()); }
            if !run.blocked_seen { return Err("文件窗口交互期间没有观察到原场景鼠标保护门".into()); }
            run.steps.insert("close_independent_window".into(), json!(true));
            Stage::SingleMinimize
        }
        Stage::SingleMinimize => {
            if visible(world, |_: &FileWindowStrip| true).is_some() { return Ok(None); }
            run.rect_before = browser_rect(world, source);
            if !button(world, run, window, Some(source), FileAction::Minimize) { return Ok(None); }
            Stage::SingleRestore
        }
        Stage::SingleRestore => {
            let Some(restore) = visible(world, |task: &FileTaskButton| task.window == source) else { return Ok(None); };
            let label = descendant_text(world, restore);
            if !label.starts_with("恢复 ") && !label.starts_with("Restore ") { return Err(format!("单窗恢复文案不符：{label}")); }
            if !click(world, &mut run.click, window, Some(restore)) { return Ok(None); }
            Stage::SingleRestored
        }
        Stage::SingleRestored => {
            let state = world.resource::<FileManagerState>();
            if state.focused != Some(source) || state.windows[0].minimized { return Ok(None); }
            if browser_rect(world, source) != run.rect_before || !same_path(state.windows[0].directory(), &run.source) {
                return Err("单窗口恢复丢失原目录或浮窗位置".into());
            }
            if visible(world, |_: &FileWindowStrip| true).is_some() { return Ok(None); }
            run.steps.insert("single_window_status_restore".into(), json!(true));
            Stage::OpenCrowded
        }
        Stage::OpenCrowded => {
            // 使用同一建窗消息打开本轮归属目录，后续逐个点击真实状态栏按钮核对置顶。
            for path in [run.destination.clone(), run.source.join("嵌套"), run.project.clone(), run.project.join("assets"),
                run.project.join("assets/浏览一致性"), run.project.join("assets/config"), run.project.join("file-cancel-fixture")] {
                world.write_message(OpenFileWindow { path });
            }
            Stage::SwitchCrowded
        }
        Stage::SwitchCrowded => {
            let Some(tabs) = packed_file_buttons(world)? else { return Ok(None); };
            if let Some((id, _)) = tabs.get(usize::from(run.typed)) {
                if activate(world, run, window, *id) { run.typed += 1; }
                return Ok(None);
            }
            run.steps.insert("compressed_file_buttons".into(), json!(tabs.iter().map(|(id, rect)|
                json!({"window":id,"rect":rect_proof(*rect)})).collect::<Vec<_>>()));
            Stage::CaptureCrowded
        }
        Stage::CaptureCrowded => {
            let Some(proof) = evidence::capture(world, &mut run.capture, &run.work.join("files-status-crowded.png"))? else { return Ok(None); };
            run.screenshots.insert("files-status-crowded.png".into(), proof);
            Stage::ListWheel(3)
        }
        Stage::ListWheel(rows) => {
            // 复用全选夹具的长列表，在实窗分别测量倍率 1 和 2 的一档位移。
            let Some(id) = active_cancel_window(world, run, window)? else { return Ok(None); };
            let Some(proof) = wheel::measure_list(world, run, window, id, rows)? else { return Ok(None); };
            let (step, next) = if rows == 3 {
                ("floating_list_wheel_100", Stage::WheelDrag)
            } else {
                ("floating_list_wheel_200", Stage::ReadWheelSpeed)
            };
            run.steps.insert(step.into(), proof);
            next
        }
        Stage::WheelDrag => {
            let Some(proof) = wheel::drag_speed(world, run, window)? else { return Ok(None); };
            run.steps.insert("wheel_scroll_drag".into(), proof);
            Stage::WheelDragSave
        }
        Stage::WheelDragSave => {
            let expected = run.steps["wheel_scroll_drag"]["after"].as_f64().ok_or("缺少拖动后的倍率")?;
            let file = run.work.join("isolated-preferences.author.json");
            let Some(_) = evidence::saved_wheel_speed(&mut run.disk_read, &file, expected)? else { return Ok(None); };
            let name = "wheel-scroll-dragged.png";
            let Some(proof) = evidence::capture(world, &mut run.capture, &run.work.join(name))? else { return Ok(None); };
            run.screenshots.insert(name.into(), proof);
            Stage::SetWheelSpeed(true)
        }
        Stage::SetWheelSpeed(double) => {
            let (text, expected) = if double { ("2", 2.0) } else { ("1", 1.0) };
            if !wheel::set_speed(world, run, window, text, expected) { return Ok(None); }
            if double { Stage::ListWheel(6) } else { Stage::SelectCancelSources }
        }
        Stage::ReadWheelSpeed => {
            let file = run.work.join("isolated-preferences.author.json");
            let Some(proof) = evidence::saved_wheel_speed(&mut run.disk_read, &file, 2.0)? else { return Ok(None); };
            run.steps.insert("wheel_scroll_preference".into(), proof);
            // 后续缩略图用例保持一档一卡片行，通过同一输入框恢复默认倍率。
            Stage::SetWheelSpeed(false)
        }
        Stage::SelectCancelSources => {
            if !select_cancel_sources(world, run, window)? { return Ok(None); }
            Stage::CloseCrowded
        }
        Stage::CloseCrowded => {
            let extra = world.resource::<FileManagerState>().windows.iter().rev().find(|window| window.id != source).map(|window| window.id);
            if let Some(id) = extra {
                if activate(world, run, window, id) { button(world, run, window, Some(id), FileAction::Close); }
                return Ok(None);
            }
            Stage::OpenFileDetails
        }
        Stage::OpenFileDetails | Stage::CloseFileDetails => {
            let toggle = visible(world, |button: &StatusButton| button.0 == StatusAction::Toggle);
            if !click(world, &mut run.click, window, toggle) { return Ok(None); }
            if run.stage == Stage::OpenFileDetails { Stage::StartCancelCopy } else { Stage::Assets }
        }
        Stage::StartCancelCopy => {
            if visible(world, |_: &StatusPopup| true).is_none() { return Ok(None); }
            if visible(world, |button: &StatusButton| button.0 == StatusAction::CancelFileTask).is_some() {
                return Err("文件任务结束后详情仍显示取消入口".into());
            }
            world.write_message(FileManagerCommand { action: FileAction::CopyHere,
                path: Some(run.project.join("file-cancel-target")), sources: run.cancel_sources.clone() });
            Stage::CancelCopy
        }
        Stage::CancelCopy => {
            if !cancel_file_copy(world, run, window)? { return Ok(None); }
            Stage::ReadFileReceipt
        }
        Stage::ReadFileReceipt => {
            if file_receipt_page(world, run, 1)?.is_none() { return Ok(None); }
            let next = visible(world, |button: &StatusButton| button.0 == StatusAction::NextReceiptPage);
            if !click(world, &mut run.click, window, next) { return Ok(None); }
            Stage::ReadNextFileReceiptPage
        }
        Stage::ReadNextFileReceiptPage => {
            let Some(page) = file_receipt_page(world, run, 2)? else { return Ok(None); };
            let name = "files-status-file-receipt.png";
            let Some(proof) = evidence::capture(world, &mut run.capture, &run.work.join(name))? else { return Ok(None); };
            run.screenshots.insert(name.into(), proof);
            run.steps.insert("file_receipt_page".into(), page);
            Stage::CloseFileDetails
        }
        Stage::Assets => { if !assets::advance(world, run, window)? { return Ok(None); } Stage::OpenReferenceScene(false) }
        Stage::OpenReferenceScene(second) => {
            let id = if second { "SCENE-reference-b" } else { "SCENE-reference-a" };
            world.resource_mut::<SceneEditorState>().queue_scene_transition(feathrise_scene_content::SceneId::parse(id)?, "打开引用修复验收场景");
            Stage::VerifyReferenceScene(second)
        }
        Stage::VerifyReferenceScene(second) => {
            let id = if second { "SCENE-reference-b" } else { "SCENE-reference-a" };
            let moved = MOVED_ASSET;
            let session = world.resource::<crate::authoring::EditorAuthoringSession>();
            if !session.draft.as_ref().is_some_and(|draft| draft.scene_id.as_str() == id
                && ["fixture-model", "fixture-missing"].iter().all(|wanted| draft.placements.placements.iter().any(|p| p.id == *wanted && p.asset_path == moved))) { return Ok(None); }
            let mut instances = world.query::<&feathrise_scene::ScenePlacementInstance>();
            if !["fixture-model", "fixture-missing"].iter().all(|wanted| instances.iter(world)
                .any(|instance| instance.scene_id().as_str() == id && instance.id() == *wanted && instance.asset_path() == moved)) { return Ok(None); }
            run.steps.entry("reopened_reference_scenes").or_insert_with(|| json!({}))[id] = json!(moved);
            if second { Stage::SaveWheelForReopen } else { Stage::OpenReferenceScene(true) }
        }
        Stage::SaveWheelForReopen => {
            if !wheel::set_speed(world, run, window, "2.75", 2.75) { return Ok(None); }
            Stage::Complete
        }
        Stage::ReopenWheel => {
            if !wheel::open_settings(world, run, window) { return Ok(None); }
            let Some(field) = wheel::field(world, run, window) else { return Ok(None); };
            let Some(value) = wheel::displayed_speed(world, field) else { return Ok(None); };
            if value != 2.75 { return Err(format!("新进程的滚轮步幅回显为 {value}，应为 2.75")); }
            let name = "wheel-scroll-reopened.png";
            let Some(proof) = evidence::capture(world, &mut run.capture, &run.work.join(name))? else { return Ok(None); };
            run.screenshots.insert(name.into(), proof);
            run.steps.insert("wheel_scroll_reopened".into(), json!(value));
            Stage::Complete
        }
        Stage::Complete => return Ok(None),
    };
    Ok(Some(next))
}

fn browser_rect(world: &World, id: u64) -> Option<Rect> {
    world.get_resource::<FileManagerState>()?.windows.iter().find(|browser| browser.id == id).map(|browser| browser.rect)
}

fn packed_file_buttons(world: &mut World) -> Result<Option<Vec<(u64, Rect)>>, String> {
    let Some(strip) = visible(world, |_: &FileWindowStrip| true) else { return Ok(None); };
    let Some(task) = visible(world, |text: &StatusText| text.0 == StatusTextRole::Task) else { return Ok(None); };
    let Some(details) = visible(world, |button: &StatusButton| button.0 == StatusAction::Toggle) else { return Ok(None); };
    let rect = |entity| world.get::<ComputedNode>(entity).zip(world.get::<UiGlobalTransform>(entity))
        .map(|(node, transform)| Rect::from_center_size(transform.translation, node.size()));
    let (Some(strip_rect), Some(task_rect), Some(details_rect)) = (rect(strip), rect(task), rect(details)) else { return Ok(None); };
    let mut tabs: Vec<_> = world.query::<(&FileTaskButton, &ComputedNode, &UiGlobalTransform, &InheritedVisibility)>()
        .iter(world).filter(|(_, node, _, visible)| !node.is_empty() && visible.get())
        .map(|(task, node, transform, _)| (task.window, Rect::from_center_size(transform.translation, node.size()))).collect();
    if tabs.len() != 8 { return Ok(None); }
    tabs.sort_by(|(_, a), (_, b)| a.min.x.total_cmp(&b.min.x));
    let scale = world.get::<ComputedNode>(strip).unwrap().inverse_scale_factor();
    if tabs.windows(2).any(|pair| pair[0].0 >= pair[1].0 || pair[0].1.max.x > pair[1].1.min.x + 1.)
        || tabs.iter().any(|(_, rect)| rect.width() < 2. || rect.width() * scale >= 131.
            || (rect.width() - tabs[0].1.width()).abs() > 2.
            || rect.min.x < strip_rect.min.x - 1. || rect.max.x > strip_rect.max.x + 1.
            || (rect.center().y - details_rect.center().y).abs() > 1.)
        || strip_rect.max.x > task_rect.min.x + 1. || task_rect.max.x > details_rect.min.x + 1.
    { return Err(format!("状态栏八个按钮应等宽缩短、顺序固定且处于任务文字左侧：{tabs:?}")); }
    Ok(Some(tabs))
}

fn cancel_file_copy(world: &mut World, run: &mut Run, window: Entity) -> Result<bool, String> {
    let Some(snapshot) = world.get_resource::<FileOperationService>().and_then(FileOperationService::snapshot) else { return Ok(false); };
    if let Some(receipt) = snapshot.completed.iter().find(|receipt| receipt.id > run.receipt && receipt.kind == FileOperationKind::Copy) {
        if !receipt.cancelled || !receipt.completed.is_empty() || receipt.error.is_some()
            || receipt.unprocessed.len() != run.cancel_sources.len()
            || run.steps["file_status_progress"]["id"] != receipt.id || run.steps["file_details_cancel"] != true {
            // 失败报告只记录单项路径和计数，避免整批路径超出宿主回读预算。
            return Err(format!(
                "详情取消未得到同一文件任务的回执（回执任务 {}，进度任务 {}，已点击取消 {}，已取消 {}，完成 {} 项，跳过 {} 项，未处理 {}/{} 项，失败路径 {:?}，原因 {:?}）",
                receipt.id, run.steps["file_status_progress"]["id"], run.steps["file_details_cancel"],
                receipt.cancelled, receipt.completed.len(), receipt.skipped.len(),
                receipt.unprocessed.len(), run.cancel_sources.len(), receipt.failed, receipt.error,
            ));
        }
        run.receipt = receipt.id;
        run.steps.insert("file_cancel_receipt".into(), json!({"id":receipt.id,"cancelled":receipt.cancelled,
            "unprocessed":receipt.unprocessed.len()}));
        return Ok(true);
    }
    let Some(progress) = snapshot.active.as_ref().filter(|task| task.id > run.receipt && task.bytes > 0) else { return Ok(false); };
    if !run.steps.contains_key("file_status_progress") {
        let text = visible(world, |text: &StatusText| text.0 == StatusTextRole::Task)
            .and_then(|entity| world.get::<Text>(entity)).map(|text| text.as_str());
        let locale = world.get_resource::<feathrise_editor_ui::localization::EditorLocale>().copied().unwrap_or_default();
        let Some(text) = text.filter(|text| text.starts_with(locale.editor_label(&progress.label))) else { return Ok(false); };
        run.steps.insert("file_status_progress".into(), json!({"id":progress.id,"bytes":progress.bytes,"text":text}));
    }
    let cancel = visible(world, |button: &StatusButton| button.0 == StatusAction::CancelFileTask);
    if click(world, &mut run.click, window, cancel) { run.steps.insert("file_details_cancel".into(), json!(true)); }
    Ok(false)
}

fn active_cancel_window(world: &mut World, run: &mut Run, window: Entity) -> Result<Option<u64>, String> {
    let path = run.project.join("file-cancel-fixture");
    let id = world.resource::<FileManagerState>().windows.iter().find(|browser| same_path(browser.directory(), &path))
        .map(|browser| browser.id).ok_or("未找到用于大批全选的原浮窗")?;
    Ok((path_ready(world, id, &path) && activate(world, run, window, id)).then_some(id))
}

fn select_cancel_sources(world: &mut World, run: &mut Run, window: Entity) -> Result<bool, String> {
    let Some(id) = active_cancel_window(world, run, window)? else { return Ok(false); };
    match run.typed {
        0 => key_state(world, window, KeyCode::ControlLeft, Key::Control, ButtonState::Pressed),
        1 => key(world, window, KeyCode::KeyA, Key::Character("a".into())),
        2 => key_state(world, window, KeyCode::ControlLeft, Key::Control, ButtonState::Released),
        _ => {
            let state = world.resource::<FileManagerState>();
            let browser = state.windows.iter().find(|browser| browser.id == id).ok_or("大批全选窗口已关闭")?;
            let count = browser.selection.len();
            if count <= 4096 || count != browser.entries.len() {
                return Err(format!("原 Ctrl+A 选中 {count} 项，实际目录有 {} 项", browser.entries.len()));
            }
            run.cancel_sources = browser.selection.clone();
            run.steps.insert("bulk_all_selected".into(), json!({"window":id,"count":count}));
            return Ok(true);
        }
    }
    run.typed += 1;
    Ok(false)
}

fn file_receipt_page(world: &mut World, run: &Run, page: usize) -> Result<Option<Value>, String> {
    let Some(snapshot) = world.get_resource::<FileOperationService>().and_then(FileOperationService::snapshot) else { return Ok(None); };
    let Some(receipt) = snapshot.completed.iter().find(|receipt| receipt.id == run.receipt) else { return Ok(None); };
    let Some(text) = visible(world, |text: &StatusText| text.0 == StatusTextRole::Detail)
        .and_then(|entity| world.get::<Text>(entity)) else { return Ok(None); };
    let locale = world.get_resource::<feathrise_editor_ui::localization::EditorLocale>().copied().unwrap_or_default();
    let pages = receipt.unprocessed.len().div_ceil(ITEMS_PER_PAGE);
    let title = locale.format("status.file_receipt.title", &[
        ("id", receipt.id.to_string()), ("action", locale.editor_label("复制文件").into()),
        ("page", page.to_string()), ("pages", pages.to_string()),
    ]);
    if !text.contains(&title) { return Ok(None); }
    let first = crate::ui::external_files::platform_path(
        receipt.unprocessed.get((page - 1) * ITEMS_PER_PAGE).ok_or("回执缺少本页首项")?,
    );
    let line = format!("{} · {}", locale.text("status.file_receipt.unprocessed"), first.display());
    if !text.contains(&line) {
        return Err(format!("详情第 {page} 页没有当前任务的真实未处理项 {line}"));
    }
    Ok(Some(json!({"id":receipt.id, "page":page, "pages":pages, "first_item":first, "text":text.as_str()})))
}

fn path_ready(world: &World, id: u64, path: &Path) -> bool {
    world.get_resource::<FileManagerState>().is_some_and(|state| state.windows.iter().any(|browser| browser.id == id && same_path(browser.directory(), path) && !browser.loading))
}

fn open_directory(world: &mut World, run: &mut Run, window: Entity, id: u64, path: &Path) -> Result<bool, String> {
    let parent = path.parent().ok_or("验收目录缺少上级")?;
    let state = world.resource::<FileManagerState>();
    let Some(browser) = state.windows.iter().find(|browser| browser.id == id) else { return Ok(false); };
    if let Some(released) = run.second_directory_click_at {
        if !browser.loading && same_path(browser.directory(), path) {
            run.second_directory_click_at = None;
            return Ok(true);
        }
        if browser.loading || released.elapsed() < Duration::from_millis(650) { return Ok(false); }
        // 慢帧可能超过系统的双击窗口，重新执行两次实际点击后再观察。
        run.second_directory_click_at = None;
    }
    let still_in_parent = !browser.loading && same_path(browser.directory(), parent)
        && same_path(browser.requested_directory(), parent);
    if run.first_directory_click {
        if !still_in_parent || !browser.selection.contains(path) {
            return Err(format!("浮窗单击后应保留原目录并选中 {}", path.display()));
        }
        run.steps.entry("floating_single_click_selects_directory")
            .or_insert_with(|| json!({"directory":parent,"selected":path}));
    } else if !still_in_parent { return Ok(false); }
    let row = visible(world, |row: &FileRow| row.window == id && row.path.as_deref() == Some(path));
    if click(world, &mut run.click, window, row) {
        if run.first_directory_click { run.second_directory_click_at = Some(Instant::now()); }
        run.first_directory_click = !run.first_directory_click;
    }
    Ok(false)
}

fn same_path(left: Option<&Path>, right: &Path) -> bool {
    left.is_some_and(|left| crate::ui::external_files::platform_path(left) == crate::ui::external_files::platform_path(right))
}

fn windows_proof(world: &World) -> Value {
    world.get_resource::<FileManagerState>().map_or(Value::Null, |state| json!({"focused":state.focused,"notice":state.notice,
        "windows":state.windows.iter().map(|browser| json!({"id":browser.id,"path":browser.directory(),"rect":rect_proof(browser.rect),
            "minimized":browser.minimized,"maximized":browser.maximized,"loading":browser.loading,"error":browser.error,
            "selected":browser.selection.iter().collect::<Vec<_>>(),"entries":browser.entries.iter().map(|entry| &entry.name).collect::<Vec<_>>() })).collect::<Vec<_>>() }))
}

fn rect_proof(rect: Rect) -> Value { json!({"min":[rect.min.x,rect.min.y],"max":[rect.max.x,rect.max.y]}) }

fn descendant_text(world: &World, parent: Entity) -> String {
    let mut pending = vec![parent];
    let mut value = String::new();
    for _ in 0..64 {
        let Some(entity) = pending.pop() else { break; };
        if let Some(text) = world.get::<Text>(entity) { value.push_str(&text.0); }
        if let Some(children) = world.get::<Children>(entity) { pending.extend(children.iter()); }
    }
    value
}

fn receipt(world: &World, run: &mut Run, kind: FileOperationKind, step: &str) -> Result<bool, String> {
    let Some(snapshot) = world.get_resource::<FileOperationService>().and_then(|service| service.snapshot()) else { return Ok(false); };
    let Some(receipt) = snapshot.completed.iter().find(|receipt| receipt.id > run.receipt && receipt.kind == kind && receipt.reference_preview.is_none()) else { return Ok(false); };
    if receipt.cancelled || receipt.error.is_some() || (receipt.completed.is_empty() && receipt.repaired_documents == 0) {
        return Err(format!("文件操作 {:?} 未完成：{:?}", kind, receipt.error));
    }
    run.receipt = receipt.id;
    run.steps.insert(step.into(), json!({"id":receipt.id,"kind":format!("{:?}",receipt.kind),"repaired_documents":receipt.repaired_documents,"completed":receipt.completed.iter()
        .map(|change| json!({"source":change.source,"destination":change.destination})).collect::<Vec<_>>() }));
    Ok(true)
}

fn activate(world: &mut World, run: &mut Run, window: Entity, id: u64) -> bool {
    let active = world.resource::<FileManagerState>().focused == Some(id)
        && world.resource::<FileManagerState>().windows.iter().any(|browser| browser.id == id && !browser.minimized);
    if active && !run.click.is_some_and(|(entity, _)| world.get::<FileTaskButton>(entity).is_some() || world.get::<FileTitleBar>(entity).is_some()) { return true; }
    let task = visible(world, |task: &FileTaskButton| task.window == id)
        .or_else(|| visible(world, |title: &FileTitleBar| title.window == id));
    click(world, &mut run.click, window, task);
    false
}

fn select(world: &mut World, run: &mut Run, window: Entity, id: u64, path: &Path) -> bool {
    // 有的控件在按下帧已经发布选择，仍必须完成原按键的释放，不能带着按住状态进入下一命令。
    if run.click.is_none() && world.resource::<FileManagerState>().windows.iter().any(|browser| browser.id == id && browser.selection.contains(path)) { return true; }
    let row = visible(world, |row: &FileRow| row.window == id && row.path.as_deref() == Some(path));
    click(world, &mut run.click, window, row);
    false
}

pub(crate) fn fixed_blank_position(world: &mut World) -> Option<DVec2> {
    let view = world.get_resource::<super::project_browser::ProjectBrowserState>()?.view;
    let entity = visible(world, |page: &super::project_browser::ProjectBrowserContent| page.0 == view)?;
    let node = world.get::<ComputedNode>(entity)?;
    let center = world.get::<UiGlobalTransform>(entity)?.translation;
    // 路径栏在滚动区外，正文顶部摘要没有行交互，可用于验证空白右键。
    Some((center - node.size() * 0.5 + Vec2::new(18., 8.)).as_dvec2())
}

fn context_position(world: &mut World, id: Option<u64>, action: FileAction) -> Option<DVec2> {
    let Some(id) = id else { return fixed_blank_position(world); };
    if matches!(action, FileAction::Copy | FileAction::Cut | FileAction::Rename | FileAction::Delete) {
        let path = world.get_resource::<FileManagerState>()?.windows.iter().find(|browser| browser.id == id)?.selection.first()?.to_path_buf();
        let entity = visible(world, |row: &FileRow| row.window == id && row.path.as_deref() == Some(path.as_path()))?;
        return world.get::<UiGlobalTransform>(entity).map(|transform| transform.translation.as_dvec2());
    }
    let entity = visible(world, |list: &FileList| list.window == id)?;
    let node = world.get::<ComputedNode>(entity)?;
    let center = world.get::<UiGlobalTransform>(entity)?.translation;
    Some((center + Vec2::new(0., (node.size().y * 0.5 - 14.).max(0.))).as_dvec2())
}

fn menu_width(world: &mut World, submenu: bool) -> Result<Option<Value>, String> {
    let Some(panel) = visible(world, |panel: &FileContextPanel| panel.submenu == submenu) else { return Ok(None); };
    let node = world.get::<ComputedNode>(panel).expect("可见菜单已布局");
    let inverse = node.inverse_scale_factor;
    let actual = node.size().x * inverse;
    let viewport = world.query_filtered::<&ComputedNode, With<crate::components::SceneEditorRoot>>().single(world)
        .map_err(|error| error.to_string())?;
    let viewport_width = viewport.size().x * viewport.inverse_scale_factor;
    let mut longest = (0., 0., "");
    let mut measured_rows = 0;
    // 标签可能因菜单高度而需要滚动，但隐藏的未安装 IDE 不能参与量宽。
    for (parent, text, layout) in world.query_filtered::<(&ChildOf, &Text, &TextLayoutInfo), With<FileContextLabel>>().iter(world) {
        let row = parent.parent();
        if !world.get::<ChildOf>(row).is_some_and(|parent| parent.parent() == panel)
            || world.get::<Node>(row).is_none_or(|node| node.display == Display::None)
        {
            continue;
        }
        if layout.glyphs.is_empty() || layout.size.x <= 0. { return Ok(None); }
        let text_width = layout.size.x * inverse;
        let indicator = world.get::<Children>(row).into_iter().flat_map(|children| children.iter())
            .find_map(|child| world.get::<ImageNode>(child).and_then(|_| world.get::<ComputedNode>(child)));
        // 独立测量布局后的箭头及文字，附上两者之间的行内间距。
        let width = text_width + indicator.map_or(0., |arrow| arrow.size().x * inverse + 4.);
        if width > longest.0 { longest = (width, text_width, text.as_str()); }
        measured_rows += 1;
    }
    if measured_rows < if submenu { 4 } else { 11 } { return Ok(None); }
    let (content_width, text_width, longest_label) = longest;
    // 主菜单和子菜单每侧均有 8px 行内边距、4px 面板内边距和两道 1px 边框。
    let expected = (content_width + 28.).ceil().min((viewport_width - 8.).max(1.));
    if (actual - expected).abs() > (1. + inverse) {
        return Err(format!("{}宽度未按实际条目排布：最长项「{longest_label}」{content_width:.2}px，期望 {expected:.2}px，实际 {actual:.2}px",
            if submenu { "新建子菜单" } else { "文件右键菜单" }));
    }
    Ok(Some(json!({"panel_logical_px":actual,"text_logical_px":text_width,"content_logical_px":content_width,"expected_logical_px":expected,
        "longest_label":longest_label,"measured_rows":measured_rows,"ui_scale":inverse.recip()})))
}

fn context_command(world: &mut World, run: &mut Run, window: Entity, id: Option<u64>, action: FileAction) -> Result<bool, String> {
    if run.menu_step == 0 {
        let Some(position) = context_position(world, id, action) else { return Ok(false); };
        run.pointer = Some(position);
        if !right_click(world, &mut run.right, window, position) { return Ok(false); }
        if !world.resource::<FileManagerState>().context_menu_open() { return Err(format!("{:?} 没有经真实右键打开菜单", action)); }
        run.menu_step = 1;
        return Ok(false);
    }
    let creation = matches!(action, FileAction::NewFolder | FileAction::NewText | FileAction::NewMarkdown | FileAction::NewGlb);
    if creation && run.menu_step == 1 {
        let entity = visible(world, |button: &FileManagerButton| button.window.is_none() && button.action == FileAction::NewMenu);
        if let Some(position) = entity.and_then(|entity| world.get::<UiGlobalTransform>(entity)).map(|transform| transform.translation.as_dvec2()) { run.pointer = Some(position); }
        if !click(world, &mut run.click, window, entity) { return Ok(false); }
        run.menu_step = 2;
        return Ok(false);
    }
    let entity = visible(world, |button: &FileManagerButton| button.window.is_none() && button.action == action);
    let Some(entity) = entity else { return Ok(false); };
    if !creation {
        run.pointer = world.get::<UiGlobalTransform>(entity).map(|transform| transform.translation.as_dvec2());
    }
    let capture_name = if id.is_none() && action == FileAction::NewWindow { Some("files-context-menu.png") }
        else if creation && action == FileAction::NewFolder { Some("files-new-submenu.png") } else { None };
    if let Some(name) = capture_name.filter(|name| !run.screenshots.contains_key(*name)) {
        let actions = if creation { vec![FileAction::NewFolder, FileAction::NewText, FileAction::NewMarkdown, FileAction::NewGlb] }
            else { vec![FileAction::NewWindow, FileAction::Copy, FileAction::Cut, FileAction::Paste, FileAction::Rename, FileAction::Delete, FileAction::NewMenu] };
        let mut labels = Vec::new();
        for action in actions {
            let Some(item) = visible(world, |button: &FileManagerButton| button.window.is_none() && button.action == action) else { return Ok(false); };
            labels.push(descendant_text(world, item));
        }
        let Some(width) = menu_width(world, creation)? else { return Ok(false); };
        let Some(mut proof) = evidence::capture(world, &mut run.capture, &run.work.join(name))? else { return Ok(false); };
        proof["menu_labels"] = json!(labels);
        proof["measured_width"] = width;
        proof["input"] = json!("真实右键和菜单左键 WindowEvent");
        run.screenshots.insert(name.into(), proof);
    }
    // 截图期间保持“新建”父项悬停；等 GPU 回执完成后才移入目标子项执行。
    run.pointer = world.get::<UiGlobalTransform>(entity).map(|transform| transform.translation.as_dvec2());
    if !click(world, &mut run.click, window, Some(entity)) { return Ok(false); }
    run.pointer = None;
    run.menu_step = 0;
    Ok(true)
}

fn click_file_menu_item(
    world: &mut World, run: &mut Run, window: Entity, row: Option<Entity>, label: &str, capture: Option<&str>,
) -> Result<bool, String> {
    if run.menu_step == 0 {
        let Some(position) = row.and_then(|row| world.get::<UiGlobalTransform>(row)).map(|transform| transform.translation.as_dvec2()) else { return Ok(false); };
        run.pointer = Some(position);
        if !right_click(world, &mut run.right, window, position) { return Ok(false); }
        if !world.resource::<FileManagerState>().context_menu_open() { return Err(format!("右键夹具文件未打开「{label}」所在菜单")); }
        run.menu_step = 1;
        return Ok(false);
    }
    // 通过实际菜单文字找到原控件，再投递按下和释放。
    let item = visible(world, |text: &Text| text.as_str() == label);
    let Some(button) = item.and_then(|item| world.get::<ChildOf>(item)).map(ChildOf::parent) else { return Ok(false); };
    click_menu_button(world, run, window, button, capture)
}

fn click_menu_button(world: &mut World, run: &mut Run, window: Entity, button: Entity,
    capture: Option<&str>) -> Result<bool, String> {
    run.pointer = world.get::<UiGlobalTransform>(button).map(|transform| transform.translation.as_dvec2());
    if let Some(name) = capture.filter(|name| !run.screenshots.contains_key(*name)) {
        let Some(proof) = evidence::capture(world, &mut run.capture, &run.work.join(name))? else { return Ok(false); };
        run.screenshots.insert(name.into(), proof);
    }
    if !click(world, &mut run.click, window, Some(button)) { return Ok(false); }
    run.pointer = None;
    run.menu_step = 0;
    Ok(true)
}

pub(crate) fn right_click(world: &mut World, pending: &mut Option<(DVec2, u8)>, window: Entity, position: DVec2) -> bool {
    pointer_click(world, pending, window, position, MouseButton::Right)
}

pub(crate) fn pointer_click(
    world: &mut World, pending: &mut Option<(DVec2, u8)>, window: Entity, position: DVec2, button: MouseButton,
) -> bool {
    let (position, frame) = *pending.get_or_insert((position, 0));
    move_cursor(world, window, position);
    match frame {
        0 => {}
        1 => window_event(world, MouseButtonInput { window, button, state: ButtonState::Pressed }),
        2 => window_event(world, MouseButtonInput { window, button, state: ButtonState::Released }),
        _ => { *pending = None; return true; }
    }
    *pending = Some((position, frame + 1));
    false
}

fn button(world: &mut World, run: &mut Run, window: Entity, id: Option<u64>, action: FileAction) -> bool {
    let target = visible(world, |button: &FileManagerButton| button.window == id && button.action == action);
    click(world, &mut run.click, window, target)
}

fn window_caption_icon(world: &mut World, id: u64, expected_strokes: usize) -> Result<Option<Value>, String> {
    let Some(button) = visible(world, |button: &FileManagerButton| {
        button.window == Some(id) && button.action == FileAction::Maximize
    }) else { return Ok(None); };
    let mut icons = world.get::<Children>(button).into_iter().flat_map(|children| children.iter())
        .filter(|&entity| world.get::<Node>(entity).is_some_and(|node| node.display != Display::None));
    let Some(icon) = icons.next() else { return Ok(None); };
    if icons.next().is_some() { return Err("浮窗标题栏同时显示了两种最大化字形".into()); }
    let layout = world.get::<ComputedNode>(icon).ok_or("标题栏字形缺少布局")?;
    let center = world.get::<UiGlobalTransform>(icon).ok_or("标题栏字形缺少实际位置")?.translation;
    let strokes = world.get::<Children>(icon).into_iter().flat_map(|children| children.iter()).filter_map(|entity| {
        let node = world.get::<ComputedNode>(entity)?;
        let position = world.get::<UiGlobalTransform>(entity)?.translation;
        world.get::<BackgroundColor>(entity)?;
        (node.size().min_element() > 0.).then_some(json!({"center":(position - center).to_array(),"size":node.size().to_array()}))
    }).collect::<Vec<_>>();
    if strokes.len() != expected_strokes {
        return Err(format!("浮窗标题栏需要 {expected_strokes} 条可见图标线段，实际为 {}", strokes.len()));
    }
    Ok(Some(json!({"size":layout.size().to_array(),"strokes":strokes})))
}

fn name_prompt(world: &mut World, run: &mut Run, window: Entity, value: &str) -> Result<bool, String> {
    let confirming = (run.typed == 3).then_some(run.click).flatten().map(|(entity, _)| entity)
        .filter(|entity| world.get::<FileManagerButton>(*entity).is_some_and(|button| button.action == FileAction::Confirm));
    if let Some(entity) = confirming {
        // 确认按钮按下后文本焦点可以正常移走；此时必须把原按钮的释放送完，不能回抢输入框。
        return Ok(click(world, &mut run.click, window, Some(entity)));
    }
    let Some(input) = visible(world, |_: &FileNameInput| true) else { return Ok(false); };
    if world.resource::<InputFocus>().get() != Some(input) || run.click.is_some_and(|(entity, _)| entity == input) {
        raw_click(world, &mut run.click, window, input);
        return Ok(false);
    }
    if run.typed == 0 {
        key(world, window, KeyCode::End, Key::End);
        run.typed = 1;
        return Ok(false);
    }
    if run.typed == 1 {
        let current = world.get::<EditableText>(input).map(|text| text.value().to_string()).unwrap_or_default();
        for _ in current.chars() { key(world, window, KeyCode::Backspace, Key::Backspace); }
        run.typed = 2;
        return Ok(false);
    }
    if run.typed == 2 {
        if world.get::<EditableText>(input).is_none_or(|text| !text.value().to_string().is_empty()) { return Ok(false); }
        // 清空旧值与提交中文分开等到实际编辑器采用，不能依赖不同事件系统的同帧先后顺序。
        window_event(world, Ime::Commit { window, value: value.into() });
        run.typed = 3;
        return Ok(false);
    }
    if world.get::<EditableText>(input).is_none_or(|text| text.value().to_string() != value) { return Ok(false); }
    let confirm = visible(world, |button: &FileManagerButton| button.action == FileAction::Confirm);
    Ok(click(world, &mut run.click, window, confirm))
}

pub(crate) fn visible<C: Component>(world: &mut World, predicate: impl Fn(&C) -> bool) -> Option<Entity> {
    world.query::<(Entity, &C, &ComputedNode, &InheritedVisibility)>().iter(world)
        .find(|(_, component, node, visibility)| predicate(component) && node.size().min_element() > 1. && visibility.get())
        .map(|(entity, ..)| entity)
}

pub(crate) fn click(world: &mut World, pending: &mut Option<(Entity, bool)>, window: Entity, target: Option<Entity>) -> bool {
    let Some(entity) = target else { release_pending_click(world, pending, window); return false; };
    if pending.is_some_and(|(previous, _)| previous != entity) {
        release_pending_click(world, pending, window);
        return false;
    }
    let Some(position) = world.get::<UiGlobalTransform>(entity).map(|transform| transform.translation.as_dvec2()) else {
        release_pending_click(world, pending, window);
        return false;
    };
    move_cursor(world, window, position);
    match *pending {
        None => *pending = Some((entity, false)),
        Some((_, false)) if world.get::<UiInteraction>(entity) == Some(&UiInteraction::Hovered) => {
            mouse(world, window, ButtonState::Pressed); *pending = Some((entity, true));
        }
        Some((_, true)) if world.get::<UiInteraction>(entity) == Some(&UiInteraction::Pressed) => {
            mouse(world, window, ButtonState::Released); *pending = None; return true;
        }
        _ => {}
    }
    false
}

fn raw_click(world: &mut World, pending: &mut Option<(Entity, bool)>, window: Entity, entity: Entity) -> bool {
    if pending.is_some_and(|(previous, _)| previous != entity) {
        release_pending_click(world, pending, window);
        return false;
    }
    let Some(position) = world.get::<UiGlobalTransform>(entity).map(|transform| transform.translation.as_dvec2()) else {
        release_pending_click(world, pending, window);
        return false;
    };
    move_cursor(world, window, position);
    match *pending {
        None => *pending = Some((entity, false)),
        Some((_, false)) => { mouse(world, window, ButtonState::Pressed); *pending = Some((entity, true)); }
        Some((_, true)) => { mouse(world, window, ButtonState::Released); *pending = None; return true; }
    }
    false
}

fn release_pending_click(world: &mut World, pending: &mut Option<(Entity, bool)>, window: Entity) {
    // 布局重挂或目标换绑不能遗留内部按住状态；先收口旧Press，再允许后续帧重新定位。
    if pending.take().is_some_and(|(_, pressed)| pressed) { mouse(world, window, ButtonState::Released); }
}

pub(crate) fn drag(world: &mut World, pending: &mut Option<(Entity, DVec2, DVec2, u8)>, window: Entity, target: Option<Entity>, destination: DVec2) -> bool {
    if pending.is_none() {
        let Some(entity) = target else { return false; };
        let Some(transform) = world.get::<UiGlobalTransform>(entity) else { return false; };
        *pending = Some((entity, transform.translation.as_dvec2(), destination, 0));
    }
    let Some((_, origin, destination, frame)) = pending.as_mut() else { return false; };
    if pointer_drag(world, window, *origin, *destination, frame) {
        *pending = None;
        return true;
    }
    false
}

pub(crate) const DRAG_RELEASE_FRAME: u8 = 6;

/// 控件中心和视口中的变换手柄共用窗口按、移、松序列；调用方只提供物理像素起止点。
pub(crate) fn pointer_drag(world: &mut World, window: Entity, origin: DVec2, destination: DVec2, frame: &mut u8) -> bool {
    let position = if *frame < 2 { origin } else { origin.lerp(destination, (f64::from(*frame - 1) / 4.).min(1.)) };
    move_cursor(world, window, position);
    if *frame == 1 { mouse(world, window, ButtonState::Pressed); }
    if *frame == DRAG_RELEASE_FRAME { mouse(world, window, ButtonState::Released); }
    *frame += 1;
    *frame > 7
}

fn key(world: &mut World, window: Entity, code: KeyCode, logical: Key) {
    key_state(world, window, code, logical.clone(), ButtonState::Pressed);
    key_state(world, window, code, logical, ButtonState::Released);
}

pub(crate) fn mouse(world: &mut World, window: Entity, state: ButtonState) {
    window_event(world, MouseButtonInput { window, button: MouseButton::Left, state });
}

pub(crate) fn move_cursor(world: &mut World, window: Entity, physical: DVec2) {
    // 窗口后端只能把光标放到物理像素。先取整再同时发布窗口值和事件，
    // 避免半像素合成 Press 随后的系统回报被误认为用户移动（高 DPI 分隔条复验）。
    let physical = physical.round();
    let mut target = world.get_mut::<Window>(window).unwrap();
    target.set_physical_cursor_position(Some(physical));
    let position = physical.as_vec2() / target.scale_factor();
    window_event(world, CursorMoved { window, position, delta: None });
}
