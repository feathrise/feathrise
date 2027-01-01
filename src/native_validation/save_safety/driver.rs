//! 仅由自建工程的原生作者子进程安装。等待真实文档、投影、保存和游戏回执，不按帧数假定完成。
use super::*;
use bevy::{
    app::AppExit, prelude::*, render::view::screenshot::{Screenshot, ScreenshotCaptured},
    tasks::IoTaskPool, window::PrimaryWindow,
};
use crate::{build_process::native_save_game, native_play::NativePlayStatus};
use feathrise_editor_scene::standalone::{self, scene_format_validation, validation_fixture::save_drafts};
use feathrise_editor_scene_model::viewport::SceneEditorViewportState;
use feathrise_runtime::project::{ReadinessPlugin, poll_camera_readiness};
use std::time::Instant;
use feathrise_editor_scene::recovery::validation as drafts;

#[derive(Debug)]
enum Phase { Catalog, ReadingPrompt, PromptClicked(Option<Entity>), Opening, Framing(Option<Entity>), Editing,
    Measuring(Box<growth::Run>), Rendering, Capturing, Playing(u64), Saving, RenderingResult, CapturingResult, Done }

#[derive(Resource)]
struct Plan {
    phase: Phase,
    started: Instant,
    project: project::Project,
    output: PathBuf,
    launch: Value,
    mode: String,
    reopen: bool,
    batch: joint::Driver,
    hashes: [String; 2],
    report: Value,
    capture: Option<async_channel::Receiver<Result<bool, String>>>,
}

fn check_launch(project: &project::Project, output: &Path, nonce: &str) -> Result<Value, String> {
    let launch = read(&output.join("launch.json"))?;
    let mut request = read(&output.join("request.json"))?;
    request["pid"] = json!(std::process::id());
    let mode = std::env::var(MODE).map_err(|_| "缺少父命令指定的验收工况")?;
    let target = project.root.parent().ok_or("无夹具根")?;
    let expected = if launch["reopen"] == true { "editor-2" } else { "editor-1" };
    if nonce.len() != 32 || !nonce.bytes().all(|c| c.is_ascii_hexdigit())
        || launch != request || launch["mode"] != mode || launch["nonce"] != nonce
        || launch["parent_pid"].as_u64().is_none_or(|p| p == 0 || p == std::process::id() as u64)
        || launch["project_id"] != project.id || launch["project_root"] != json!(project.root)
        || launch["executable"] != json!(std::env::current_exe().map_err(|e| e.to_string())?)
        || output != target.join(expected) || project.root != target.join(LABEL)
        || output.canonicalize().map_err(|e| e.to_string())? != output
        || !code_iteration_owner(&project.root)?.same_session(project) {
        return Err("拒绝处理未绑定本轮进程与工程的中断请求".into());
    }
    check_owner(project)?;
    Ok(launch)
}

pub(crate) fn install(app: &mut App, project: &project::Project, output: &Path) -> Result<bool, String> {
    let Ok(nonce) = std::env::var(TOKEN) else { return Ok(false) };
    let launch = check_launch(project, output, &nonce)?;
    let mode = launch["mode"].as_str().ok_or("无验收工况")?.to_owned();
    let reopen = launch["reopen"].as_bool().ok_or("无重开标记")?;
    let mut hashes = [String::new(), String::new()];
    app.add_plugins(ReadinessPlugin);
    scene_format_validation::install(app, false);
    if is_v1(&mode) {
        save_drafts::install(app, launch["batch_lod"].as_bool().ok_or("缺少场景编辑类型")?, mode == "editor-exit");
        if !reopen && mode == "game-exit" { native_save_game::arm(project, output, &nonce)?; }
    } else if !reopen {
        // 只有作者窗口核完两侧身份后才签发一次性故障票据。启动时读取固定的两份微型源。
        for (i, path) in joint::SOURCES.iter().enumerate() {
            hashes[i] = feathrise_scene_content::authoring_io::file_hash(&project.root.join("assets").join(path))?;
        }
        write(&output.join("v2-ticket.json"), &json!({
            "schema":1, "mode":mode, "nonce":nonce, "pid":std::process::id(), "project_root":project.root,
            "scene":fixture::SAMPLE_SCENE_GLB, "sources":joint::SOURCES,
        }))?;
    }
    app.insert_resource(Plan {
        phase: Phase::Catalog, started: Instant::now(), project: project.clone(), output: output.to_owned(),
        report: json!({"launch":launch}), launch, mode, reopen, batch: default(), hashes, capture: None,
    }).add_systems(Last, drive);
    Ok(true)
}

fn drive(world: &mut World) {
    world.resource_scope(|world, mut plan: Mut<Plan>| {
        if let Err(error) = plan.advance(world) {
            eprintln!("中断核验 {:?} 失败：{error}，作者反馈 {:?}", plan.phase, standalone::author_status(world));
            plan.phase = Phase::Done;
            world.write_message(AppExit::error());
        }
    });
}

impl Plan {
    fn advance(&mut self, world: &mut World) -> Result<(), String> {
        if matches!(self.phase, Phase::Done) { return Ok(()); }
        let timeout = match self.phase {
            Phase::Playing(_) => GAME_BUILD,
            Phase::Measuring(_) => growth::TIMEOUT,
            _ => WINDOW,
        };
        if self.started.elapsed() >= timeout {
            return Err(format!("等待实际回执超时，已采集 {}", self.report));
        }
        // 连续操作使用能直接看见撤销、重做的宽窗。普通退出与重开仍验原窄窗。
        let layout_case = if self.launch["steady"] == true { "steady-editor-exit" }
            else { layout::case(&self.mode, self.launch["batch_lod"] == true) };
        match self.phase {
            Phase::Catalog => {
                let ready = scene_format_validation::observe(world)?;
                if !ready.open || ready.catalog.is_none() { return Ok(()); }
                if !layout::prepare(world, layout_case)? { return Ok(()); }
                let Some(mut prompt) = drafts::observe(world) else { return Ok(()) };
                if prompt["recovered_batches"] != u64::from(self.reopen && self.mode == "interrupt") {
                    return Err(format!("重开事务数量异常：{prompt}"));
                }
                if self.reopen && is_v1(&self.mode) {
                    let copies = prompt["copies"].as_array().ok_or("未取得恢复列表")?;
                    if copies.len() != 3 || !["scene","glb","text"].iter().all(|kind|
                        copies.iter().any(|r| r["kind"] == *kind && r["available"] == (*kind != "text" || self.mode == "editor-exit"))) {
                        return Err(format!("重开副本归属或冲突分类异常：{prompt}"));
                    }
                }
                if prompt["open"] == true {
                    if !self.reopen { return Err("新工程不应有其他恢复记录".into()); }
                    if drafts::button(world, is_v1(&self.mode)).is_none() { return Ok(()); }
                    let window = world.query_filtered::<&Window, With<PrimaryWindow>>().single(world).map_err(|e| e.to_string())?;
                    prompt["layout"] = layout::observe(world, window, layout_case)?;
                    self.report["recovery_prompt"] = prompt;
                    self.capture = Some(capture(world, self.output.join("recovery.png")));
                    self.phase = Phase::ReadingPrompt;
                    return Ok(());
                }
                self.phase = Phase::PromptClicked(None);
            }
            Phase::ReadingPrompt => {
                match self.capture.as_ref().ok_or("缺少恢复截图任务")?.try_recv() {
                    Ok(Ok(false)) => { self.phase = Phase::Catalog; return Ok(()); }
                    Ok(result) => { result?; }
                    Err(async_channel::TryRecvError::Empty) => return Ok(()),
                    Err(_) => return Err("恢复截图已断开".into()),
                }
                let button = drafts::button(world, is_v1(&self.mode)).ok_or("恢复操作已失效")?;
                drafts::press(world, button);
                self.phase = Phase::PromptClicked(Some(button));
            }
            Phase::PromptClicked(ref mut button) => {
                if drafts::observe(world).is_none_or(|p| p["open"] != false) { return Ok(()); }
                if let Some(entity) = button.take() {
                    standalone::embedded_validation::release_pulse(world, entity);
                    return Ok(());
                }
                // 模态关闭的释放帧仍归原按钮；等实际输入门解除后再进入作者场景。
                if world.resource::<feathrise_editor_core::EditorHostOverlay>().active
                    || world.resource::<feathrise_editor_core::EditorTextInputGuard>().block_shortcuts
                    || world.resource::<feathrise_editor_core::SceneEditorNumericScrubMouseGuard>().blocked() {
                    return Ok(());
                }
                standalone::request_open_scene(world, "M1-SAMPLE")?;
                self.phase = Phase::Opening;
            }
            Phase::Opening => {
                if self.reopen && is_v1(&self.mode) && !drafts::adopted(world, "scene") { return Ok(()); }
                if !standalone::preview_ready_for(world, "M1-SAMPLE") { return Ok(()); }
                let Some(button) = joint::press_frame_scene(world) else { return Ok(()) };
                self.report["before_framing"] = json!(standalone::author_status(world));
                self.phase = Phase::Framing(Some(button));
            }
            Phase::Framing(ref mut pressed) => {
                if let Some(button) = pressed.take() {
                    standalone::embedded_validation::release_pulse(world, button);
                    return Ok(());
                }
                // 按钮请求仍须等到异步取景实际采用，不能以已发请求或布局完成代替。
                let framing = standalone::author_status(world);
                if !standalone::preview_ready_for(world, "M1-SAMPLE")
                    || framing != Some("已按实际内容查看全图") { return Ok(()); }
                self.report["framing"] = json!(framing);
                if self.reopen && is_v1(&self.mode) {
                    self.report["initial_scene_adopted"] = json!(drafts::adopted(world, "scene"));
                }
                self.report["initial_scene"] = validation_fixture::current_author_snapshot(world).ok_or("场景尚未加载")?;
                self.phase = Phase::Editing;
            }
            Phase::Editing => {
                let result = if is_v1(&self.mode) { save_drafts::step(world, self.reopen)? }
                    else { self.batch.prepare(world, self.reopen, &self.hashes)? };
                let Some(current) = result else { return Ok(()) };
                if is_v1(&self.mode) && !self.reopen {
                    let Some(copies) = drafts::captured(world)? else { return Ok(()) };
                    self.report["draft_copies"] = copies;
                    if self.launch["steady"] == true {
                        let Some(run) = growth::Run::start(world, current)? else { return Ok(()) };
                        self.phase = Phase::Measuring(Box::new(run));
                        self.started = Instant::now();
                        return Ok(());
                    }
                }
                self.report["current"] = current;
                self.report["before"] = self.batch.before.clone();
                self.phase = Phase::Rendering;
            }
            Phase::Measuring(ref mut run) => {
                if !run.advance(world)? { return Ok(()); }
                write(&self.output.join("growth.json"), &json!({"launch":self.launch,"windows":run.windows}))?;
                self.report["current"] = save_drafts::observe(world)?;
                self.started = Instant::now();
                self.phase = Phase::Rendering;
            }
            Phase::Rendering | Phase::RenderingResult => {
                // CPU 取景完成时 PBR 可能还未编译。两次截图分票，等当前作者相机在 RenderApp 真正提交。
                if !standalone::preview_ready_for(world, "M1-SAMPLE") { return Ok(()); }
                let result = matches!(self.phase, Phase::RenderingResult);
                // 保留保存回执的采集时点，结果图等正式根的真实描边重新发布后才申请相机票。
                if result && self.mode == "control" && !self.batch.saved_cube_visible(world) { return Ok(()); }
                let camera = world.resource::<SceneEditorViewportState>().camera;
                let (ready, evidence) = poll_camera_readiness(world, if result { 2 } else { 1 }, camera);
                self.report["render_readiness"] = evidence;
                if !ready { return Ok(()); }
                let window = world.query_filtered::<&Window, With<PrimaryWindow>>().single(world).map_err(|e| e.to_string())?;
                self.report["layout"] = layout::observe(world, window, layout_case)?;
                self.report["title"] = json!(window.title);
                let file = if result { "result.png" } else { "author.png" };
                self.capture = Some(capture(world, self.output.join(file)));
                self.phase = if result { Phase::CapturingResult } else { Phase::Capturing };
            }
            Phase::Capturing | Phase::CapturingResult => {
                match self.capture.as_ref().ok_or("缺少截图任务")?.try_recv() {
                    Ok(Ok(false)) => return Err("已就绪的作者截图缺少实际内容".into()),
                    Ok(result) => { result?; }
                    Err(async_channel::TryRecvError::Empty) => return Ok(()),
                    Err(_) => return Err("截图任务已断开".into()),
                }
                if matches!(self.phase, Phase::CapturingResult) {
                    write(&self.output.join("result-render.json"), &self.report["render_readiness"])?;
                    self.finish(world);
                    return Ok(());
                }
                // 进程中断没有正常退出回执，必须提前写出画面和各所有者的真实状态。
                write(&self.output.join("observed.json"), &self.report)?;
                if self.reopen { self.finish(world); }
                else if self.mode == "editor-exit" {
                    if save_drafts::observe(world)? != self.report["current"]
                        || check_launch(&self.project, &self.output, self.launch["nonce"].as_str().unwrap())? != self.launch {
                        return Err("退出前草稿或本轮启动身份已变化".into());
                    }
                    // 仅让当前已核验的作者进程退出，不发关闭命令、不运行析构、绝不重新按名称或 PID 打开进程。
                    std::process::exit(EDITOR_EXIT as i32);
                } else if self.mode == "game-exit" {
                    let request = standalone::current_saved_play_request(world, default());
                    if request.scene_id.as_deref() != Some("M1-SAMPLE") || !request.has_unsaved_changes {
                        return Err("游戏请求必须来自未保存的原样例场景".into());
                    }
                    self.phase = Phase::Playing(world.resource::<NativePlayStatus>().completed);
                    world.write_message(request);
                } else {
                    self.phase = Phase::Saving;
                }
                self.started = Instant::now();
            }
            Phase::Playing(before) => {
                let status = world.resource::<NativePlayStatus>();
                if status.completed == before || status.active { return Ok(()); }
                if status.completed != before.wrapping_add(1) || !matches!(status.last_result, Some(Err(_))) {
                    return Err("未观察到本次独立游戏异常退出".into());
                }
                let game = native_save_game::proof().map_err(|e| format!("{e}，游戏反馈 {:?}", status.last_result))?;
                let live = save_drafts::observe(world)?;
                write(&self.output.join("live.json"), &json!({"game":game,"drafts":live,"launch":self.launch}))?;
                if live != self.report["current"] { return Err("游戏退出后原编辑器草稿或历史已变化".into()); }
                self.capture_result();
            }
            Phase::Saving => {
                if let Some(result) = self.batch.save(world, self.mode == "control")? {
                    write(&self.output.join("editor-save.json"), &result)?;
                    self.capture_result();
                }
            }
            Phase::Done => {}
        }
        Ok(())
    }

    // 仅仍在运行的首窗有结果画面。强退工况只保留退出前画面和父进程的实读证据。
    fn capture_result(&mut self) {
        self.phase = Phase::RenderingResult;
        self.started = Instant::now();
    }

    fn finish(&mut self, world: &mut World) {
        self.phase = Phase::Done;
        world.write_message(AppExit::Success);
    }
}

/// 完成信号在 PNG 真正写完后返回，避免子进程抢先退出丢掉画面。
fn capture(world: &mut World, path: PathBuf) -> async_channel::Receiver<Result<bool, String>> {
    let (sender, receiver) = async_channel::bounded(1);
    world.spawn(Screenshot::primary_window()).observe(move |event: On<ScreenshotCaptured>| {
        let image = event.image.clone();
        let (path, sender) = (path.clone(), sender.clone());
        IoTaskPool::get().spawn(async move {
            let result = image.try_into_dynamic().map_err(|e| e.to_string())
                .and_then(|image| {
                    let rgb = image.to_rgb8();
                    // 首窗 UI 布局可能早于渲染管线。纯底色不能作为恢复选择的实图。
                    if rgb.pixels().all(|pixel| pixel == rgb.get_pixel(0, 0)) { return Ok(false); }
                    rgb.save(path).map_err(|e| e.to_string())?;
                    Ok(true)
                });
            let _ = sender.try_send(result);
        }).detach();
    });
    receiver
}
