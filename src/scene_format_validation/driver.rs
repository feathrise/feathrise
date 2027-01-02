//! 在真实作者 App 中逐项驱动生产操作。帧内只观察小夹具，截图编码和报告写入由后台任务处理。

use super::{CHILD, COPY, DeleteCase, NATIVE_TIMEOUT, PARENT, WINDOW_REPORT, copy_only, cube, fixture::ScenePair, write_json_new};
use crate::{
    embedded_viewport::{ConnectionState, EmbeddedStatus, connection_state},
    native_project_close::embedded_validation as close,
    native_project_menu::{NativeProjectMenuState, save_startup_from_workspace},
    project_export::{messages::RequestExport, resources::ExportState},
    viewport_mode::{RequestViewportMode, ViewportGeometry, ViewportMode, ViewportModeState},
};
use bevy::{
    prelude::*,
    render::view::screenshot::{Screenshot, ScreenshotCaptured},
    tasks::{IoTaskPool, Task, futures::check_ready},
    ui::InteractionDisabled,
    window::PrimaryWindow,
};
use feathrise_editor_project_save::ProjectSaveProgress;
use feathrise_editor_embedded_preview::embedded_snapshot::EmbeddedSnapshotState;
use feathrise_editor_scene::standalone::{
    self,
    embedded_validation::release_pulse, scene_format_validation as author,
};
use feathrise_editor_ui::{EditorButtonClick, InteractionButton, UiInteraction};
use feathrise_scene_content::SceneId;
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::{
    path::PathBuf,
    time::{Duration, Instant},
};
use windows_sys::Win32::{
    Foundation::HWND,
    UI::WindowsAndMessaging::{
        GA_ROOT, GetAncestor, GetForegroundWindow, GetWindowThreadProcessId,
    },
};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Step {
    CreateChild,
    CreateChildMenu,
    ChildForm,
    ChildReady,
    ChildObject,
    ChildSaved,
    CopySource,
    CopyMenu,
    CopyForm,
    CopyReady,
    CopyOpen,
    DeleteCopy,
    DeleteRestore,
    DeleteSelect,
    DeleteContext,
    DeleteMenu,
    DeleteConfirm,
    DeleteCancelled,
    DeleteAdopt,
    DeleteResult,
    EditSource,
    SelectPlacement,
    FocusX,
    EnterX(Entity),
    UndoMove,
    RedoMove,
    SaveMove,
    CheckMove { revision: u64, ticket: u64, runtime: u64 },
    CheckReopened,
    CopyObject,
    CopySaved,
    CopyClosed,
    Cube,
    CreateParent,
    CreateParentMenu,
    ParentForm,
    ParentReady,
    SelectSource,
    AddReference,
    SaveParent,
    ParentSaved,
    StartupSaved,
    ContinueParent,
    Reopen,
    ShowTree,
    Capture,
    Export,
    PreviewReady,
    PreviewPlaying,
    Write,
    Close,
    Done,
}

#[derive(Resource)]
struct Plan {
    step: Step,
    since: Instant,
    directory: PathBuf,
    reopen: bool,
    scenes: Option<ScenePair>,
    cube_probe: Option<cube::Probe>,
    child: Option<SceneId>,
    copy: Option<SceneId>,
    delete_before: Option<Task<Result<Value, String>>>,
    delete_log: Option<Instant>,
    delete_start: Option<Instant>,
    pressed: Option<Entity>,
    creation_pointer: Option<(Entity, bool)>,
    save_before: u64,
    preview_session: Option<(u32, u64, u64)>,
    preview_focus_started: Option<Instant>,
    native_failure_since: Option<Instant>,
    proof: Value,
    capture: Option<async_channel::Receiver<Result<Value, String>>>,
    source_capture: cube::ViewCapture,
    writer: Option<Task<Result<(), String>>>,
    failed: bool,
}

pub(super) fn install(app: &mut App, directory: PathBuf, scenes: Option<ScenePair>, cube_probe: Option<cube::Probe>, reopened_source: Option<SceneId>) {
    let child = reopened_source.or_else(|| cube_probe.as_ref().and_then(|probe| probe.reopen.as_ref()).map(|saved| saved.scene.clone()));
    let reopen = scenes.is_some() || child.is_some();
    app.insert_resource(Plan {
        step: if reopen {
            Step::Reopen
        } else {
            Step::CreateChild
        },
        since: Instant::now(),
        directory,
        reopen,
        scenes,
        cube_probe,
        child,
        copy: None,
        delete_before: None,
        delete_log: None,
        delete_start: None,
        pressed: None,
        creation_pointer: None,
        save_before: 0,
        preview_session: None,
        preview_focus_started: None,
        native_failure_since: None,
        proof: json!({"os_input_verified":false,"pid":std::process::id()}),
        capture: None,
        source_capture: cube::ViewCapture::default(),
        writer: None,
        failed: false,
    })
    .add_systems(Last, drive);
}

impl Plan {
    fn start_deletion(&mut self, first: Step) {
        self.delete_start = Some(Instant::now());
        self.proof["events"] = json!([]);
        self.proof["wait_observed"] = json!(false);
        self.go(first);
    }

    fn go(&mut self, next: Step) {
        if super::delete_only() || super::reference_probe() {
            eprintln!("FEATHRISE_SCENE_DELETE_VALIDATION {:?} elapsed_ms={} -> {next:?}",
                self.step, self.since.elapsed().as_millis());
            self.delete_log = None;
        }
        self.step = next;
        self.since = Instant::now();
    }

    fn scenes(&self) -> &ScenePair {
        self.scenes.as_ref().expect("此阶段已冻结场景身份")
    }

    fn copy_pair(&self) -> Result<(&SceneId, &SceneId), String> {
        self.child.as_ref().zip(self.copy.as_ref()).ok_or_else(|| "缺少本轮原图或副本身份".into())
    }

    fn finish(&mut self, error: Option<String>) {
        self.failed = error.is_some();
        self.proof["passed"] = json!(!self.failed);
        self.proof["error"] = json!(error);
        let report = self.directory.join(WINDOW_REPORT);
        let proof = self.proof.clone();
        self.writer = Some(IoTaskPool::get().spawn(async move { write_json_new(&report, &proof) }));
        self.go(Step::Write);
    }
}

fn drive(world: &mut World) {
    world.resource_scope(|world, mut plan: Mut<Plan>| {
        if let Some(pressed) = plan.pressed.take() {
            release_pulse(world, pressed);
        }
        let budget = if matches!(plan.step, Step::Export | Step::PreviewReady) {
            1500
        } else {
            90
        };
        let result =
            if plan.step != Step::Done && plan.since.elapsed() > Duration::from_secs(budget) {
                Err(format!(
                    "场景格式窗口验收在 {:?} 超时：{}",
                    plan.step,
                    standalone::author_status(world).unwrap_or("作者状态尚未初始化")
                ))
            } else {
                advance(world, &mut plan)
            };
        if let Err(error) = result {
            eprintln!("{error}");
            if matches!(plan.step, Step::Close | Step::Write | Step::Done) {
                world.write_message(AppExit::error());
                plan.go(Step::Done);
            } else {
                plan.proof["failed_step"] = json!(format!("{:?}", plan.step));
                plan.proof["last_ui"] = ui_diagnostics(world, plan.creation_pointer);
                plan.finish(Some(error));
            }
        }
    });
}

fn advance(world: &mut World, plan: &mut Plan) -> Result<(), String> {
    let observed = author::observe(world)?;
    let current_is = |id: &SceneId| observed.current.as_ref() == Some(id);
    let lookup = |name: &str| {
        observed
            .catalog
            .as_ref()?
            .iter()
            .find_map(|(id, label)| (label == name).then(|| id.clone()))
    };
    match plan.step {
        Step::CreateChild | Step::CreateParent if observed.open && observed.catalog.is_some() => {
            if !observed.directory_visible {
                plan.pressed = click_text(world, "场景");
            } else if observed.directory_ready {
                let root = author::creation_root(world)?;
                // 新场景只从根目录的右键浮层进入。真实拾取冻结当前目录投影并打开原菜单。
                if click_creation(world, plan, root, MouseButton::Right) {
                    plan.go(if plan.step == Step::CreateChild {
                        Step::CreateChildMenu
                    } else {
                        Step::CreateParentMenu
                    });
                }
            }
        }
        Step::CreateChildMenu | Step::CreateParentMenu if observed.directory_menu_active => {
            let button = author::creation_menu_button(world)?;
            if click_creation(world, plan, button, MouseButton::Left) {
                // 释放后由生产菜单走静默帧并转发原按钮，继续等待生产表单出现。
                plan.go(if plan.step == Step::CreateChildMenu {
                    Step::ChildForm
                } else {
                    Step::ParentForm
                });
            }
        }
        Step::ChildForm | Step::ParentForm if observed.dialog => {
            let child = plan.step == Step::ChildForm;
            if let Some(button) =
                author::submit_creation(world, if child { CHILD } else { PARENT })?
            {
                plan.pressed = Some(button);
                plan.go(if child {
                    Step::ChildReady
                } else {
                    Step::ParentReady
                });
            }
        }
        Step::ChildReady => {
            if let Some(child) =
                lookup(CHILD).filter(|id| standalone::preview_ready_for(world, id.as_str()))
            {
                if plan.cube_probe.is_some() {
                    author::request_cuboid_at(world, &child, Vec3::ZERO)?;
                } else {
                    author::request_cuboid(world, &child)?;
                }
                plan.child = Some(child);
                plan.go(Step::ChildObject);
            }
        }
        Step::ChildObject if observed.placement_count == 1 && observed.dirty => {
            if plan.cube_probe.is_some() {
                plan.go(Step::Cube);
            } else if copy_only() {
                // 让复制入口负责保存源草稿，验收必须等到该次正式保存与目录登记都完成。
                plan.save_before = observed.save_sequence;
                plan.go(Step::CopySource);
            } else if standalone::project_close_snapshot(world).pending.is_none() {
                plan.save_before = observed.save_sequence;
                feathrise_editor_project_save::request_save_all(world)?;
                plan.go(Step::ChildSaved);
            }
        }
        Step::Cube => {
            let scene = plan.child.as_ref().ok_or("没有本轮立方体的场景身份")?;
            let probe = plan.cube_probe.as_mut().ok_or("立方体线框探针未安装")?;
            if probe.advance(world, scene, &observed, &mut plan.pressed, &plan.directory, &mut plan.proof["cuboid"])? {
                plan.finish(None);
            }
        }
        Step::ChildSaved if saved(world, &observed, plan.save_before)? => {
            plan.proof["child_save_sequence"] = json!(observed.save_sequence);
            plan.go(Step::CreateParent);
        }
        Step::CopySource if observed.directory_ready && observed.directory_visible => {
            let source = plan.child.as_ref().ok_or("复制验收尚未取得源场景身份")?;
            let row = author::source_row(world, source)?;
            if click_creation(world, plan, row, MouseButton::Right) {
                plan.go(Step::CopyMenu);
            }
        }
        Step::CopyMenu if observed.directory_menu_active => {
            let button = text_button(world, "复制为新场景…");
            if click_creation(world, plan, button, MouseButton::Left) {
                plan.go(Step::CopyForm);
            }
        }
        Step::CopyForm => {
            if let Some(button) = click_text(world, "保存并复制") {
                plan.pressed = Some(button);
                plan.go(Step::CopyReady);
            }
        }
        Step::CopyReady => {
            let source = plan.child.as_ref().ok_or("复制验收尚未取得源场景身份")?;
            if let Some(copy) = lookup(COPY).filter(|id| observed.selected_source.as_ref() == Some(id)) {
                if copy == *source || !current_is(source) || observed.dirty
                    || observed.save_sequence <= plan.save_before
                {
                    return Err("复制没有等待同一源场景的保存回执，或改动了当前场景".into());
                }
                plan.proof["child_save_sequence"] = json!(observed.save_sequence);
                plan.proof["copy"] = json!({"source": source, "destination": copy});
                if super::delete_only() {
                    plan.proof["source_before"] = edit_state(&observed, &author::cube_save::draft_record(world, source)
                        .ok_or("保存并复制后原图立方体缺失")?);
                }
                standalone::request_open_scene(world, copy.as_str())?;
                plan.copy = Some(copy);
                plan.go(Step::CopyOpen);
            }
        }
        Step::CopyOpen => {
            let copy = plan.copy.as_ref().ok_or("尚未取得副本场景身份")?;
            if current_is(copy) && standalone::preview_ready_for(world, copy.as_str()) {
                if observed.placement_count != 1 {
                    return Err("副本未载入实际保存的源立方体".into());
                }
                if super::delete_only() {
                    plan.go(Step::DeleteCopy);
                    return Ok(());
                }
                author::request_cuboid_at(world, copy, Vec3::new(3., 1., 0.))?;
                plan.go(Step::CopyObject);
            }
        }
        Step::DeleteCopy | Step::DeleteRestore | Step::DeleteSelect | Step::DeleteContext
        | Step::DeleteMenu | Step::DeleteConfirm | Step::DeleteCancelled | Step::DeleteAdopt | Step::DeleteResult => {
            advance_deletion(world, plan, &observed)?;
        }
        Step::EditSource | Step::SelectPlacement | Step::FocusX | Step::EnterX(_) | Step::UndoMove
        | Step::RedoMove | Step::SaveMove | Step::CheckMove { .. } | Step::CheckReopened => {
            edit_source(world, plan, &observed)?;
        }
        Step::CopyObject if observed.placement_count == 2 && observed.dirty => {
            if standalone::project_close_snapshot(world).pending.is_none() {
                plan.save_before = observed.save_sequence;
                feathrise_editor_project_save::request_save_all(world)?;
                plan.go(Step::CopySaved);
            }
        }
        Step::CopySaved if saved(world, &observed, plan.save_before)? => {
            plan.proof["copy_save_sequence"] = json!(observed.save_sequence);
            if super::reference_probe() {
                // 先关副本再建父图。标签占用与父图引用是两个不同的删除保护条件。
                let (source, copy) = plan.copy_pair()?;
                let close = author::close_copy_button(world, source, copy)?;
                if click_creation(world, plan, close, MouseButton::Left) {
                    plan.go(Step::CopyClosed);
                }
            } else {
                plan.go(Step::CreateParent);
            }
        }
        Step::CopyClosed => {
            let (source, copy) = plan.copy_pair()?;
            if current_is(source) && author::source_restored(world, source, copy) {
                plan.go(Step::CreateParent);
            }
        }
        Step::ParentReady => {
            if let Some(parent) =
                lookup(PARENT).filter(|id| standalone::preview_ready_for(world, id.as_str()))
            {
                let child = plan.copy.as_ref().or(plan.child.as_ref()).cloned().ok_or("缺少新建子场景身份")?;
                if parent == child {
                    return Err("两个场景错误共用身份".into());
                }
                plan.scenes = Some(ScenePair { parent, child });
                plan.go(Step::SelectSource);
            }
        }
        Step::SelectSource if current_is(&plan.scenes().parent) => {
            if let Some(button) = author::select_source(world, &plan.scenes().child)? {
                plan.pressed = Some(button);
                plan.go(Step::AddReference);
            }
        }
        Step::AddReference if observed.selected_source.as_ref() == Some(&plan.scenes().child) => {
            // 目录选择揭示同一场景的右侧属性，子场景入口随这份正式目标显示。
            if let Some(button) = click_text(world, "添加为子场景") {
                plan.pressed = Some(button);
                plan.go(Step::SaveParent);
            }
        }
        Step::SaveParent if has_reference(&observed, plan.scenes()) && observed.dirty => {
            if standalone::project_close_snapshot(world).pending.is_none() {
                plan.save_before = observed.save_sequence;
                feathrise_editor_project_save::request_save_all(world)?;
                plan.go(Step::ParentSaved);
            }
        }
        Step::ParentSaved if saved(world, &observed, plan.save_before)? => {
            plan.proof["parent_save_sequence"] = json!(observed.save_sequence);
            save_startup_from_workspace(world);
            if !world.resource::<NativeProjectMenuState>().saving() {
                return Err("正式启动场景保存没有受理当前场景".into());
            }
            plan.go(Step::StartupSaved);
        }
        Step::StartupSaved => {
            let state = world.resource::<NativeProjectMenuState>();
            if let Some(error) = state.save_failed() {
                return Err(error.into());
            }
            if !state.saving() {
                plan.proof["startup_save_completed"] = json!(true);
                if super::reference_probe() {
                    let ScenePair { parent, child } = plan.scenes();
                    if !has_reference(&observed, plan.scenes()) || observed.dirty || observed.placement_count != 0 {
                        return Err("请求删除前父图未保留唯一的已保存副本引用".into());
                    }
                    let (parent, child) = (parent.clone(), child.clone());
                    if snapshot(plan, "before", &parent, Some(&child))? {
                        plan.start_deletion(Step::DeleteSelect);
                    }
                } else {
                    plan.go(Step::ShowTree);
                }
            }
        }
        Step::ContinueParent if observed.placement_count > 0 && observed.dirty => {
            let parent = plan.scenes().parent.clone();
            let record = author::cube_save::draft_record(world, &parent).ok_or("拒绝删除后父图摆放不唯一")?;
            if !has_reference(&observed, plan.scenes()) || record.translation != [-3., 1., 0.]
                || plan.proof["parent_save_sequence"] != observed.save_sequence {
                return Err("引用保护后编辑了错误的场景，或原引用已丢失".into());
            }
            plan.save_before = observed.save_sequence;
            save_edited_cube(world, plan, &observed, &parent, &record, "created")?;
        }
        Step::Reopen if plan.cube_probe.is_some() || super::delete_only() => {
            let scene = plan.child.as_ref().ok_or("没有本轮重开的立方体场景")?;
            if observed.open && lookup(CHILD).as_ref() == Some(scene) {
                standalone::request_open_scene(world, scene.as_str())?;
                plan.go(if plan.cube_probe.is_some() { Step::Cube } else { Step::CheckReopened });
            }
        }
        Step::Reopen if observed.open && lookup(PARENT).as_ref() == Some(&plan.scenes().parent) => {
            standalone::request_open_scene(world, plan.scenes().parent.as_str())?;
            plan.go(if super::reference_probe() { Step::CheckReopened } else { Step::ShowTree });
        }
        Step::ShowTree
            if has_reference(&observed, plan.scenes())
                && !observed.dirty
                && standalone::preview_ready_for(world, plan.scenes().parent.as_str()) =>
        {
            if let Some(button) = click_text(world, "场景树") {
                plan.pressed = Some(button);
                plan.proof["parent_scene_id"] = json!(plan.scenes().parent);
                plan.proof["child_scene_id"] = json!(plan.scenes().child);
                plan.go(Step::Capture);
            }
        }
        Step::Capture if observed.tree_visible => {
            if let Some(proof) = capture(world, plan)? {
                plan.proof["screenshot"] = proof;
                if plan.reopen && !super::reference_probe() {
                    let destination = plan
                        .directory
                        .parent()
                        .ok_or("验收目录缺少工作根")?
                        .join("delivery");
                    world.write_message(RequestExport { destination });
                    plan.go(Step::Export);
                } else {
                    plan.finish(None);
                }
            }
        }
        Step::Export => {
            let export = world.resource::<ExportState>();
            if let Some(error) = &export.failed {
                return Err(error.clone());
            }
            if let Some(receipt) = export.receipt.as_ref() {
                plan.proof["export"] = json!(receipt);
                world.write_message(RequestViewportMode(ViewportMode::EmbeddedWorld));
                plan.go(Step::PreviewReady);
            }
        }
        Step::PreviewReady => {
            // 驱动在 Last 读取，原视口切换已在下一帧 Update 受理或写回业务拒绝原因。
            let mode = world.resource::<ViewportModeState>();
            if mode.selected != ViewportMode::EmbeddedWorld {
                plan.proof["preview_failure"] =
                    json!({"selected_mode":mode.selected,"mode_status":mode.status});
                return Err(format!("未切换到工程 3D：{}", mode.status));
            }
            let status = world.resource::<EmbeddedStatus>();
            if let Some(error) = &status.error {
                return Err(error.clone());
            }
            let snapshot = world.resource::<EmbeddedSnapshotState>();
            if let Some(error) = &snapshot.error {
                plan.proof["preview_failure"] = json!({"scene_id":snapshot.scene_id,"author_revision":snapshot.revision,"snapshot_error":error});
                return Err(format!("工程 3D 场景快照失败：{error}"));
            }
            // Connected 校验完整快照身份与采用回执。只握手成功不能代表新场景已进入工程 World。
            if connection_state(world) == ConnectionState::Connected && status.applied_revision > 0
            {
                if snapshot.scene_id.as_deref() != Some(plan.scenes().parent.as_str())
                    || status.pid == 0
                    || status.pid == std::process::id()
                    || status.world_id == 0
                {
                    return Err("工程进程采用的快照或独立进程身份错误".into());
                }
                let session = (status.pid, status.world_id, status.applied_revision);
                if copy_only() {
                    // 复制专项由导出程序另行验证游戏运行。这里保留真实快照采用证据，前台接管由通用场景专项覆盖。
                    plan.proof["preview"] = json!({"scene_id":plan.scenes().parent,"pid":session.0,
                        "world_id":session.1,"applied_revision":session.2,"snapshot_adopted":true,
                        "playing":status.playing});
                    plan.finish(None);
                    return Ok(());
                }
                let focus = preview_focus(world);
                // 首次就绪在夹具目录留一个标记，真实桌面可据此给本轮作者窗口前台。
                if plan.preview_focus_started.is_none() {
                    plan.preview_focus_started = Some(Instant::now());
                    let path = plan.directory.join("preview-ready.json");
                    let proof = focus.proof(&plan.scenes().parent, session);
                    IoTaskPool::get()
                        .spawn(async move {
                            if let Err(error) = write_json_new(&path, &proof) {
                                eprintln!("保存原生预览就绪诊断失败：{error}");
                            }
                        })
                        .detach();
                }
                // 只读原生前台。Bevy focus 作为交叉证据，不修改 Window 或绕开 SDK 激活门。
                if !focus.author_foreground {
                    if plan
                        .preview_focus_started
                        .is_some_and(|started| started.elapsed() >= Duration::from_secs(75))
                    {
                        plan.proof["preview_before_play"] =
                            focus.proof(&plan.scenes().parent, session);
                        return Err("工程 3D 已采用场景，作者窗口未在75秒内成为真实前台".into());
                    }
                    return Ok(());
                }
                plan.proof["preview_before_play"] = focus.proof(&plan.scenes().parent, session);
                plan.preview_session = Some(session);
                let request = standalone::current_saved_play_request(
                    world,
                    feathrise_editor_core::ProjectBuildProfile::Debug,
                );
                world.write_message(request);
                plan.go(Step::PreviewPlaying);
            }
        }
        Step::PreviewPlaying => {
            let status = world.resource::<EmbeddedStatus>();
            if let Some(error) = &status.error {
                if error.contains("原生窗口交接未在10秒内完成") {
                    plan.proof["native_handoff_timeout_path"] =
                        json!(plan.directory.join(NATIVE_TIMEOUT));
                    // SDK 超时回读经异步 stderr 到达，给后台旁录短暂收口预算。
                    if plan
                        .native_failure_since
                        .get_or_insert_with(Instant::now)
                        .elapsed()
                        < Duration::from_millis(750)
                    {
                        return Ok(());
                    }
                }
                return Err(error.clone());
            }
            if status.playing
                && status.frames > 0
                && connection_state(world) == ConnectionState::Connected
            {
                let (pid, world_id, revision) =
                    plan.preview_session.ok_or("没有采用完整场景快照的回执")?;
                if status.pid != pid
                    || status.world_id != world_id
                    || status.applied_revision < revision
                {
                    return Err("同一工程场景的预览丢失了原已采用的快照".into());
                }
                plan.proof["preview"] = json!({"protocol_version":feathrise_editor_protocol::PROTOCOL_VERSION,
                    "scene_id":plan.scenes().parent,"pid":status.pid,"world_id":status.world_id,
                    "applied_revision":status.applied_revision,"frames":status.frames,"playing":status.playing});
                plan.finish(None);
            }
        }
        Step::Write => {
            if let Some(result) = plan.writer.as_mut().and_then(check_ready) {
                plan.writer = None;
                result?;
                if plan.failed {
                    world.write_message(AppExit::error());
                    plan.go(Step::Done);
                } else {
                    close::request(world)?;
                    plan.go(Step::Close);
                }
            }
        }
        Step::Close if plan.reopen && plan.cube_probe.is_some() => {
            // 重开后点击行控件会留下夹具草稿，从原确认框放弃以保留已核对的文件。
            plan.pressed = close::finish_fixture(world)?;
        }
        Step::Close => {
            plan.pressed = click_text(world, "退出编辑器");
        }
        _ => {}
    }
    Ok(())
}

/// 只在独占复制夹具里走真实标签、目录和二次确认。副本卸载由正式删除流程等待。
fn advance_deletion(world: &mut World, plan: &mut Plan, observed: &author::Observation) -> Result<(), String> {
    let (source, copy) = plan.copy_pair()?;
    let (source, copy) = (source.clone(), copy.clone());
    let case = DeleteCase::read()?;
    if case.is_none() && !super::reference_probe() { return Err("缺少本轮删除选项".into()); }
    let progress = author::deletion_progress(world, &copy);
    // pending_start 也会等安全场景、历史和引用检查。只有原删除系统成功请求副本退役
    // 才会给出这个状态；此刻副本必须仍在场、尚未发出首张文件任务票。
    let waiting_for_retirement = plan.step == Step::DeleteAdopt && progress["pending"] == true
        && progress["retiring"] == true && progress["ticket"] == 0 && progress["io"] == false
        && progress["status"] == "正在等待场景资源退出";
    // 第一次实际可用、按下、释放和业务等待分开计时。只记变化，静止等待沿用定时诊断。
    if let Some(start) = plan.delete_start {
        let state = json!({"step":format!("{:?}", plan.step), "progress":progress, "current":observed.current,
            "selected":observed.selected_source,"directory_visible":observed.directory_visible,
            "directory_ready":observed.directory_ready,"pressed":plan.creation_pointer.map(|(_, down)| down)});
        let events = plan.proof["events"].as_array_mut().ok_or("缺少删除时序")?;
        if events.last().is_none_or(|last| last["state"] != state) {
            events.push(json!({"ms":start.elapsed().as_millis(), "state":state,
                "diagnostic":author::deletion_diagnostic(world, &copy)}));
        }
        if waiting_for_retirement {
            plan.proof["wait_observed"] = json!(true);
        }
    }
    let source_ready = observed.current.as_ref() == Some(&source) && !observed.dirty
        && observed.placement_count == 1 && author::source_restored(world, &source, &copy);
    if plan.delete_log.is_none_or(|time| time.elapsed() >= Duration::from_secs(3)) {
        let state = author::deletion_diagnostic(world, &copy);
        eprintln!("FEATHRISE_SCENE_DELETE_VALIDATION {:?} elapsed_ms={} {state}",
            plan.step, plan.since.elapsed().as_millis());
        plan.proof["last_deletion_state"] = json!(state);
        plan.delete_log = Some(Instant::now());
    }
    match plan.step {
        Step::DeleteCopy => {
            if !standalone::preview_ready_for(world, copy.as_str()) { return Ok(()); }
            if !snapshot(plan, "before", &source, Some(&copy))? { return Ok(()); }
            if plan.proof["before"]["record"] != plan.proof["source_before"]["record"]
                || plan.proof["before"]["record"] != json!(author::cube_save::draft_record(world, &copy))
            {
                return Err("关闭前原图、副本与落盘立方体不一致".into());
            }
            if case == Some(DeleteCase::Dense) && plan.proof["dense"].is_null() {
                let Some(dense) = author::prepare_dense_copy(world, &copy)? else { return Ok(()) };
                plan.proof["dense"] = dense;
            }
            let close = author::close_copy_button(world, &source, &copy)?;
            if close.is_some() && deletion_capture(world, plan, "delete-copy")?
                && click_creation(world, plan, close, MouseButton::Left)
            {
                plan.start_deletion(Step::DeleteRestore);
            }
        }
        Step::DeleteRestore | Step::DeleteSelect | Step::DeleteContext => {
            // 关签切回 A 后立即找正式目录行。不能先等相机、场景资源或目录索引全部就绪。
            if plan.step == Step::DeleteRestore {
                if progress["copy_open"] != false || observed.current.as_ref() != Some(&source) { return Ok(()); }
                plan.go(Step::DeleteSelect);
            }
            if plan.proof["restored"].is_null() {
                plan.proof["restored"] = json!({"source": observed.current, "placements": observed.placement_count,
                    "save_sequence": observed.save_sequence, "dirty": observed.dirty});
            }
            let selecting = plan.step == Step::DeleteSelect;
            if !observed.directory_visible {
                if plan.proof["open_directory"].is_null() {
                    let tab = text_button(world, "场景");
                    if click_creation(world, plan, tab, MouseButton::Left) {
                        plan.proof["open_directory"] = json!(true);
                    }
                }
            } else if selecting || observed.selected_source.as_ref() == Some(&copy) {
                let row = author::source_row(world, &copy)?;
                let button = if selecting { MouseButton::Left } else { MouseButton::Right };
                if click_creation(world, plan, row, button) {
                    if !selecting { plan.proof["selected"] = json!(observed.selected_source); }
                    plan.go(if selecting { Step::DeleteContext } else { Step::DeleteMenu });
                }
            }
        }
        Step::DeleteMenu if observed.directory_menu_active => {
            let button = author::delete_copy_button(world, &copy, false)?;
            if click_creation(world, plan, button, MouseButton::Left) {
                plan.go(Step::DeleteConfirm);
            }
        }
        Step::DeleteConfirm => {
            let cancel = case == Some(DeleteCase::Cancel) && plan.proof["cancelled"].is_null();
            let button = if cancel { author::cancel_delete_button(world, &copy)? }
                else { author::delete_copy_button(world, &copy, true)? };
            let Some(button) = button else { return Ok(()) };
            // 原指针移动、按下和松开跨帧完成。只发起截图，不把 GPU 回读或编码放在点击之前。
            let name = if cancel { "delete-cancel" } else { "delete-confirm" };
            if plan.creation_pointer.is_none() {
                plan.proof[format!("{name}_available")] = json!({"ms":plan.delete_start.unwrap().elapsed().as_millis(), "progress":progress});
                deletion_capture(world, plan, name)?;
            }
            if click_creation(world, plan, Some(button), MouseButton::Left) {
                if !cancel {
                    plan.proof["retirement_at_confirm"] = progress["retiring"].clone();
                    plan.proof["confirmed"] = progress;
                }
                plan.go(if cancel { Step::DeleteCancelled } else { Step::DeleteAdopt });
            }
        }
        Step::DeleteCancelled => {
            if progress["ticket"] != 0 || progress["io"] != false || progress["pending"] != false {
                return Err("取消确认却启动了删除任务".into());
            }
            if !deletion_capture(world, plan, "delete-cancel")? || !progress["confirmation"].is_null()
                || !snapshot(plan, "cancelled", &source, Some(&copy))? { return Ok(()); }
            if plan.proof["cancelled"] != plan.proof["before"] {
                return Err("取消删除后原图、副本或共享文件已变化，停止重试".into());
            }
            if plan.capture.is_none() {
                plan.proof["cancelled_progress"] = progress;
            }
            if !deletion_capture(world, plan, "delete-cancelled")? { return Ok(()); }
            plan.go(if observed.selected_source.as_ref() == Some(&copy) { Step::DeleteContext } else { Step::DeleteSelect });
        }
        Step::DeleteAdopt => {
            let parent = plan.scenes.as_ref().map(|pair| pair.parent.clone());
            let receipt = author::deletion_receipt(world, &copy, parent.as_ref())?;
            if !deletion_capture(world, plan, "delete-confirm")? { return Ok(()); }
            if parent.is_none()
                && (plan.capture.is_some() || waiting_for_retirement || receipt.is_none() && plan.since.elapsed() >= Duration::from_secs(2))
                && !deletion_capture(world, plan, "delete-waiting")?
            {
                return Ok(());
            }
            let Some((ticket, status)) = receipt else { return Ok(()) };
            if let Some(parent) = parent {
                if !has_reference(observed, plan.scenes()) || observed.dirty || observed.placement_count != 0
                    || progress["copy_open"] != false || plan.proof["parent_save_sequence"] != observed.save_sequence
                {
                    return Err("引用拒删后父图、标签或保存点发生变化".into());
                }
                if !deletion_capture(world, plan, "delete-refused")?
                    || !snapshot(plan, "after_refusal", &parent, Some(&copy))? { return Ok(()); }
                if plan.proof["before"] != plan.proof["after_refusal"] {
                    return Err("引用拒删后工程资产有改写，停止后续编辑".into());
                }
                plan.proof["refused"] = json!({"ticket":ticket, "status":status, "parent":parent, "target":copy});
                author::request_cuboid_at(world, &parent, Vec3::new(-3., 1., 0.))?;
                plan.go(Step::ContinueParent);
                return Ok(());
            }
            if observed.directory_ready && observed.catalog.as_ref().is_some_and(|rows| rows.len() == 1 && rows[0].0 == source)
                && author::source_row(world, &source)?.is_some() && author::source_row(world, &copy)?.is_none()
                && source_ready
            {
                if plan.proof["restored"]["save_sequence"] != observed.save_sequence
                    || plan.proof["child_save_sequence"] != observed.save_sequence
                    || plan.proof["before"]["record"] != json!(author::cube_save::draft_record(world, &source))
                {
                    return Err("直接删除期间原图草稿或保存状态改变".into());
                }
                plan.proof["deleted"] = json!({"ticket":ticket,"status":status,"remaining":observed.current,
                    "elapsed_ms":plan.since.elapsed().as_millis()});
                plan.go(Step::DeleteResult);
            }
        }
        Step::DeleteResult => {
            if plan.capture.is_none() && plan.proof["delete-result"].is_null() {
                plan.proof["result_progress"] = progress;
            }
            if !deletion_capture(world, plan, "delete-result")? { return Ok(()); }
            if case == Some(DeleteCase::Short) { plan.finish(None); return Ok(()); }
            if snapshot(plan, "after_delete", &source, None)? {
                if ["files", "shared", "source", "record"].iter().any(|&key|
                    plan.proof["before"][key] != plan.proof["after_delete"][key]) {
                    return Err("删除后原图或共享文件已变，停止后续编辑".into());
                }
                plan.go(Step::EditSource);
            }
        }
        _ => {}
    }
    Ok(())
}

fn snapshot(plan: &mut Plan, name: &str, source: &SceneId, copy: Option<&SceneId>) -> Result<bool, String> {
    if !plan.proof[name].is_null() { return Ok(true); }
    if plan.delete_before.is_none() {
        let root = plan.directory.parent().ok_or("缺少本轮独占工作根")?.join("project");
        let (source, copy) = (source.clone(), copy.cloned());
        plan.delete_before = Some(IoTaskPool::get().spawn(async move {
            // 引用保护涉及三张图。拒删前后整树应完全相同，包括场景索引和副本第二件摆放。
            if super::reference_probe() {
                return crate::embedded_viewport::validation::code_iteration_asset_hashes(&root).map(|hashes| json!(hashes));
            }
            super::fixture::deletion_snapshot(&root.join("assets"), &source, copy.as_ref())
        }));
    }
    let Some(result) = plan.delete_before.as_mut().and_then(check_ready) else { return Ok(false) };
    plan.delete_before = None;
    plan.proof[name] = result?;
    Ok(true)
}

fn edit_state(observed: &author::Observation, record: &feathrise_scene_content::ScenePlacementRecord) -> Value {
    json!({"scene_id": observed.current, "record": record, "revision": observed.revision,
        "save_sequence": observed.save_sequence, "undo": observed.undo_len, "redo": observed.redo_len,
        "dirty": observed.dirty})
}

/// 重做或创建摆放后，顶栏可能仍绑定旧修订。两条续作路径都在真实换绑后只点一次。
fn save_edited_cube(world: &mut World, plan: &mut Plan, observed: &author::Observation, scene: &SceneId,
    record: &feathrise_scene_content::ScenePlacementRecord, key: &str) -> Result<(), String> {
    let Some((button, bound)) = author::move_save_button(world)? else {
        if plan.creation_pointer.is_some() { return Err("保存手势期间顶栏按钮失效".into()); }
        return Ok(());
    };
    let binding = if bound { "save_bound" } else { "save_unbound" };
    if plan.proof["edit"][binding].is_null() {
        plan.proof["edit"][binding] = json!({"ms":plan.since.elapsed().as_millis(), "scene_id":scene,
            "revision":observed.revision, "ticket_before":observed.save_ticket,
            "button":format!("{button:?}"), "bound":bound});
    }
    if plan.creation_pointer.is_some_and(|(target, _)| target != button || !bound
        || plan.proof["edit"]["save_bound"]["revision"] != observed.revision)
    {
        return Err("保存手势期间场景、顶栏目标或修订已变化".into());
    }
    if bound && click_creation(world, plan, Some(button), MouseButton::Left) {
        plan.proof["edit"]["save_release_ms"] = json!(plan.since.elapsed().as_millis());
        plan.proof["edit"][key] = edit_state(observed, record);
        let runtime = author::cube_save::cube_state(world, scene, record).runtime_revision;
        plan.go(Step::CheckMove { revision: observed.revision,
            ticket: observed.save_ticket.wrapping_add(1), runtime });
    }
    Ok(())
}

/// 删完副本不重启，继续使用当前原图的树行、数值框和顶栏。每个手势只送一次，
/// 先看到该对象和历史确已变化，再提交下一步。重开只核对，不能重放原作者输入。
fn edit_source(world: &mut World, plan: &mut Plan, observed: &author::Observation) -> Result<(), String> {
    let parent = plan.scenes.is_some();
    let scene = plan.scenes.as_ref().map(|pair| &pair.parent).or(plan.child.as_ref())
        .cloned().ok_or("缺少本轮续作场景身份")?;
    if observed.current.as_ref() != Some(&scene) || !standalone::preview_ready_for(world, scene.as_str()) {
        return Ok(());
    }
    let record = author::cube_save::draft_record(world, &scene).ok_or("原图不再只有本轮立方体")?;
    let state = edit_state(observed, &record);
    plan.proof["last_edit_state"] = state.clone();
    match plan.step {
        Step::EditSource => {
            let before = &plan.proof["source_before"];
            if record.translation != [0., 1., 0.] || observed.dirty || observed.redo_len != 0
                || before["undo"] != observed.undo_len || before["record"] != state["record"]
            {
                return Err("原图未保留保存并复制时的摆放和历史".into());
            }
            let tab = text_button(world, "场景树");
            if observed.tree_visible || click_creation(world, plan, tab, MouseButton::Left) {
                plan.save_before = observed.save_sequence;
                plan.proof["edit"]["start"] = state;
                plan.go(Step::SelectPlacement);
            }
        }
        Step::SelectPlacement if observed.tree_visible => {
            let row = author::placement_tree_view(world, &scene, &record.id)?.map(|view| view.row);
            if click_creation(world, plan, row, MouseButton::Left) {
                plan.go(Step::FocusX);
            }
        }
        Step::FocusX => {
            let Some(field) = author::translation_x_input(world, &scene, &record.id)? else { return Ok(()) };
            if standalone::validation_fixture::numeric_displayed(world, field, 0.)
                && click_creation(world, plan, Some(field), MouseButton::Left)
            {
                plan.go(Step::EnterX(field));
            }
        }
        Step::EnterX(field) => {
            if author::translation_x_input(world, &scene, &record.id)? == Some(field)
                && author::type_numeric(world, Some(field), "2")?
            {
                plan.go(Step::UndoMove);
            }
        }
        Step::UndoMove | Step::RedoMove | Step::SaveMove => {
            let redo = plan.step == Step::RedoMove;
            let before = &plan.proof["edit"]["start"];
            let mut expected = before["record"].clone();
            if !redo { expected["translation"][0] = json!(2.0); }
            if state["record"] != expected { return Ok(()); }
            let history = before["undo"].as_u64().ok_or("缺少原图历史起点")? as usize;
            if observed.undo_len != history + usize::from(!redo) || observed.redo_len != usize::from(redo)
                || observed.save_sequence != plan.save_before || !redo && !observed.dirty
            {
                return Err(format!("移动、撤销或重做没有落成同一笔原图编辑：{state}"));
            }
            if plan.step == Step::SaveMove {
                return save_edited_cube(world, plan, observed, &scene, &record, "redone");
            }
            let action = author::history_button(world, redo)?;
            if click_creation(world, plan, action, MouseButton::Left) {
                let (key, next) = if redo { ("undone", Step::SaveMove) } else { ("moved", Step::RedoMove) };
                plan.proof["edit"][key] = state;
                plan.go(next);
            }
        }
        Step::CheckMove { .. } | Step::CheckReopened => {
            let cube = author::cube_save::cube_state(world, &scene, &record);
            plan.proof["last_cube"] = cube.details.clone();
            if let Step::CheckMove { revision, ticket, runtime } = plan.step {
                if observed.save_sequence == plan.save_before || observed.dirty { return Ok(()); }
                let Some(files) = author::scene_save_files(world, scene.as_str(), revision, ticket, None)?
                    else { return Ok(()) };
                if observed.save_sequence != plan.save_before.wrapping_add(1) || files.is_empty()
                    || files.iter().any(|file| file["state"] != "Written")
                    || plan.proof["edit"][if parent { "created" } else { "redone" }]["record"] != state["record"]
                {
                    return Err(format!("原图本次保存序号、文件回执或摆放不符：{files:?}"));
                }
                plan.proof["edit"]["save_files"] = json!(files);
                if cube.runtime_revision <= runtime { return Ok(()); }
            } else if observed.undo_len != 0 || observed.redo_len != 0 || observed.save_sequence != 0 || observed.dirty {
                return Err("新进程重开不应带入旧进程的历史、保存序号或草稿".into());
            }
            if !cube.runtime_ready || cube.placement_count != 1 || !cube.visible_formal || cube.visible_preview {
                return Ok(());
            }
            let mut roots = world.query::<(&feathrise_scene::ScenePlacementInstance, &Transform)>();
            let mut active = roots.iter(world).filter(|(instance, _)| instance.scene_id() == &scene && instance.is_active());
            let Some((instance, transform)) = active.next() else { return Ok(()) };
            if active.next().is_some() || !instance.matches_record(&scene, &record)
                || record.translation != (if parent { [-3., 1., 0.] } else { [2., 1., 0.] })
                || transform.translation.to_array() != record.translation
            {
                return Err("续作立方体的正式实例、实际姿态与保存的坐标不符".into());
            }
            if parent {
                if !has_reference(observed, plan.scenes()) {
                    return Err("父图续作后原有副本引用缺失".into());
                }
                plan.proof["parent_cube"] = cube.details;
                plan.go(Step::ShowTree);
                return Ok(());
            }
            let name = if plan.reopen { cube::SOURCE_REOPENED } else { cube::SOURCE_SAVED };
            if plan.source_capture.poll(world, &record, &plan.directory, name, &mut plan.proof)? {
                if plan.reopen { plan.proof["reopened"] = cube.details; }
                else { plan.proof["edit"]["saved"] = cube.details; }
                plan.finish(None);
            }
        }
        _ => {}
    }
    Ok(())
}

fn deletion_capture(world: &mut World, plan: &mut Plan, name: &str) -> Result<bool, String> {
    if plan.proof[name].is_null() {
        let Some(capture) = capture_named(world, plan, name)? else { return Ok(false) };
        plan.proof[name] = capture;
    }
    Ok(true)
}

#[derive(serde::Serialize)]
struct PreviewFocus {
    author_hwnd: usize,
    author_root_hwnd: usize,
    foreground_hwnd: usize,
    foreground_pid: u32,
    author_foreground: bool,
    bevy_focused: Option<bool>,
    viewport_focused: bool,
}

impl PreviewFocus {
    fn proof(&self, scene: &SceneId, (pid, world_id, revision): (u32, u64, u64)) -> Value {
        let mut proof = json!(self);
        proof["source"] = json!("Win32 GetForegroundWindow + Bevy Window");
        proof["author_pid"] = json!(std::process::id());
        proof["game_pid"] = json!(pid);
        proof["world_id"] = json!(world_id);
        proof["scene_id"] = json!(scene);
        proof["applied_revision"] = json!(revision);
        proof
    }
}

fn preview_focus(world: &mut World) -> PreviewFocus {
    let geometry = world.resource::<ViewportGeometry>();
    let author_hwnd = geometry.parent_hwnd;
    let viewport_focused = geometry.focused;
    let bevy_focused = world
        .query_filtered::<&Window, With<PrimaryWindow>>()
        .single(world)
        .ok()
        .map(|window| window.focused);
    let mut foreground_pid = 0;
    // 只核对生产常驻会话实际使用的作者父窗口，不激活窗口或派发实体输入。
    let (author_root, foreground) = unsafe {
        let root = GetAncestor(author_hwnd as HWND, GA_ROOT);
        let foreground = GetForegroundWindow();
        if !foreground.is_null() {
            GetWindowThreadProcessId(foreground, &mut foreground_pid);
        }
        (root, foreground)
    };
    PreviewFocus {
        author_hwnd,
        author_root_hwnd: author_root as usize,
        foreground_hwnd: foreground as usize,
        foreground_pid,
        author_foreground: !author_root.is_null() && author_root == foreground,
        bevy_focused,
        viewport_focused,
    }
}

fn click_creation(
    world: &mut World,
    plan: &mut Plan,
    candidate: Option<Entity>,
    button: MouseButton,
) -> bool {
    let Ok(window) = world
        .query_filtered::<Entity, With<PrimaryWindow>>()
        .single(world)
    else {
        return false;
    };
    crate::locale_validation::click_entity(
        world,
        &mut plan.creation_pointer,
        window,
        candidate,
        button,
    )
}

fn ui_diagnostics(world: &mut World, pending: Option<(Entity, bool)>) -> Value {
    let Ok(observed) = author::observe(world) else {
        return Value::Null;
    };
    let root = author::creation_root(world).ok().flatten();
    let action = author::creation_menu_button(world).ok().flatten();
    let focused = world
        .query_filtered::<&Window, With<PrimaryWindow>>()
        .single(world)
        .ok()
        .map(|window| window.focused);
    let interaction = |entity: Option<Entity>| {
        entity
            .and_then(|entity| world.get::<UiInteraction>(entity))
            .map(|state| format!("{state:?}"))
    };
    json!({"open": observed.open, "window_focused": focused, "current_scene_id": observed.current,
        "catalog_entries": observed.catalog.as_ref().map(Vec::len), "dialog": observed.dialog,
        "directory_visible": observed.directory_visible, "directory_ready": observed.directory_ready,
        "directory_menu_active": observed.directory_menu_active, "root_interaction": interaction(root),
        "new_scene_interaction": interaction(action), "pointer_pressed": pending.map(|(_, pressed)| pressed),
        "tree_visible": observed.tree_visible})
}

fn has_reference(observed: &author::Observation, pair: &ScenePair) -> bool {
    observed.current.as_ref() == Some(&pair.parent)
        && observed.subscenes.as_slice() == std::slice::from_ref(&pair.child)
}

fn saved(world: &World, observed: &author::Observation, before: u64) -> Result<bool, String> {
    match feathrise_editor_project_save::project_save_progress(world) {
        ProjectSaveProgress::Failed { detail } => Err(detail),
        ProjectSaveProgress::Succeeded => Ok(!observed.dirty && observed.save_sequence > before),
        _ => Ok(false),
    }
}

pub(crate) fn click_text(world: &mut World, label: &str) -> Option<Entity> {
    let entity = text_button(world, label)?;
    Some(press_button(world, entity))
}

pub(super) fn press_button(world: &mut World, entity: Entity) -> Entity {
    world
        .entity_mut(entity)
        .insert((UiInteraction::Pressed, EditorButtonClick::triggered()));
    entity
}

pub(super) fn text_button(world: &mut World, label: &str) -> Option<Entity> {
    world
        .query::<(Entity, &Text)>()
        .iter(world)
        .filter(|(_, text)| text.as_str() == label)
        .find_map(|(mut entity, _)| {
            loop {
                if !visible(world, entity) {
                    return None;
                }
                if world.get::<InteractionButton>(entity).is_some() {
                    return world
                        .get::<InteractionDisabled>(entity)
                        .is_none()
                        .then_some(entity);
                }
                entity = world.get::<ChildOf>(entity)?.parent();
            }
        })
}

pub(super) fn visible(world: &World, entity: Entity) -> bool {
    world
        .get::<ComputedNode>(entity)
        .is_some_and(|node| node.size().min_element() > 2.)
        && world
            .get::<Node>(entity)
            .is_none_or(|node| node.display != Display::None)
        && world
            .get::<InheritedVisibility>(entity)
            .is_none_or(|visibility| visibility.get())
}

fn capture(world: &mut World, plan: &mut Plan) -> Result<Option<Value>, String> {
    if plan.capture.is_some() {
        return capture_named(world, plan, "scene-tree");
    }
    // 等真实树内容出现后再回读，避免只截到切换页签前的目录或加载遮罩。
    let mut labels = [false; 3];
    for (entity, text) in world.query::<(Entity, &Text)>().iter(world) {
        if !visible(world, entity) {
            continue;
        }
        match text.as_str() {
            "场景" => labels[0] = true,
            "场景树" => labels[1] = true,
            "文件" => labels[2] = true,
            _ => {}
        }
    }
    if !labels.into_iter().all(|visible| visible)
        || !author::reference_row_visible(world, &plan.scenes().parent, if copy_only() { COPY } else { CHILD })
    {
        return Ok(None);
    }
    capture_named(world, plan, "scene-tree")
}

fn capture_named(world: &mut World, plan: &mut Plan, name: &str) -> Result<Option<Value>, String> {
    if let Some(receiver) = &plan.capture {
        return match receiver.try_recv() {
            Ok(result) => {
                plan.capture = None;
                result.map(Some)
            }
            Err(async_channel::TryRecvError::Empty) => Ok(None),
            Err(async_channel::TryRecvError::Closed) => Err("场景格式截图没有GPU回执".into()),
        };
    }
    if !matches!(name, "delete-cancel" | "delete-confirm" | "delete-waiting")
        && plan.since.elapsed() < Duration::from_millis(300)
    {
        return Ok(None);
    }
    let path = plan.directory.join(format!("{name}.png"));
    let (sender, receiver) = async_channel::bounded(1);
    plan.capture = Some(receiver);
    world
        .spawn(Screenshot::primary_window())
        .observe(move |event: On<ScreenshotCaptured>| {
            let image = event.image.clone();
            let path = path.clone();
            let sender = sender.clone();
            IoTaskPool::get()
                .spawn(async move {
                    let result = (|| -> Result<Value, String> {
                        let pixels = image.data.as_ref().ok_or("场景格式截图无GPU回读数据")?;
                        if image.width() < 320 || image.height() < 240 {
                            return Err("场景格式截图尺寸无效".into());
                        }
                        let width = image.width();
                        let height = image.height();
                        let sha256 = Sha256::digest(pixels).iter().map(|byte| format!("{byte:02x}")).collect::<String>();
                        image
                            .try_into_dynamic()
                            .map_err(|error| error.to_string())?
                            .to_rgb8()
                            .save(&path)
                            .map_err(|error| error.to_string())?;
                        let (png_sha256, _) = crate::build_artifacts::hash_file(&path, &Default::default())?;
                        Ok(json!({"source":"Bevy ScreenshotCaptured","path":path, "width":width,
                            "height":height, "sha256":sha256, "png_sha256":png_sha256}))
                    })();
                    let _ = sender.try_send(result);
                })
                .detach();
        });
    Ok(None)
}
