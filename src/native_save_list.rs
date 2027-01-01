//! 保存清单验收复用 --native-report 的工程租约和原作者窗口。父进程独立验盘，再启动另一进程重开。
use super::{BuildControl, author_window_command, fixture, fixture_project_name, project,
    project_template, run_author_window, write_author_fixture_owner};
use crate::{locale_validation, native_play_recovery_validation::check_owner};
use bevy::{prelude::*, window::PrimaryWindow};
use feathrise_editor_domain_api::project_save::{
    ProjectSaveReport, SaveDocument, SaveKind, SaveOperation, SavePlan, SaveScope, SaveState,
};
use feathrise_editor_project_save::{ProjectSaveProgress, project_save_progress, request_save_all};
use feathrise_editor_scene::recovery::validation as recovery;
use feathrise_editor_scene::standalone::{
    embedded_validation, save_list_documents::{Documents, INITIAL_TEXT, file_hashes}, save_list_scene as scene,
    save_receipts::file, validation_fixture::{self as view, StatusAction, StatusTextRole},
};
use serde_json::{Value, json};
use std::{collections::BTreeMap, path::{Component, Path, PathBuf}};

pub(super) const ENABLE: &str = "FEATHRISE_SAVE_LIST_VALIDATION";
const TEXT: &str = view::CLOSE_DOCUMENT_PATH;
const MODEL: &str = "scene/animation.glb";
const FILES: [&str; 4] = [TEXT, MODEL, scene::SOURCE, fixture::SAMPLE_SCENE_GLB];

pub(super) fn run(work: &Path, repository: &Path, target: &Path, control: &BuildControl,
    steps: &mut Vec<Value>) -> Result<(), String>
{
    // 两组各自从原样例出发。每组在同一路径另开作者进程，不能用全部保存后的内容证明当前保存。
    for stages in [["current", "current-reopen"], ["write", "reopen"]] {
        run_case(work, repository, target, control, steps, stages)?;
    }
    Ok(())
}

fn run_case(work: &Path, repository: &Path, target: &Path, control: &BuildControl,
    steps: &mut Vec<Value>, stages: [&str; 2]) -> Result<(), String>
{
    let root = project_template::create_with_control(&work.join(format!("save-list-{}", stages[0])),
        &fixture_project_name("保存清单"), repository, control)?;
    fixture::prepare(&root, "保存清单")?;
    let project = project::open(&root)?;
    write_author_fixture_owner(&project)?;
    check_owner(&project)?;
    let assets = &project.context.asset_roots[0];
    let mut placements = fixture::read_sample_placements(assets)?;
    // 本组验证普通摆放与源文件的联动，样例没有可用于建筑五点采样的地形页。
    placements.placements.iter_mut().find(|row| row.id == "sample-model")
        .ok_or("清单夹具缺少样例摆放")?.building_preset_id = None;
    let (record, bytes) = scene::fixture()?;
    fixture::write_new(&assets.join(scene::SOURCE), &bytes)?;
    fixture::write_new(&assets.join(TEXT), INITIAL_TEXT.as_bytes())?;
    placements.placements.push(record);
    fixture::write_sample_scene_glb(assets, &placements, None)?;
    let before = file_hashes(assets, &FILES)?;
    let paths = feathrise_editor_core::EditorProjectPaths::new(&project.root, assets)?;
    let mut saved = None;
    for stage in stages {
        let output = work.join(stage);
        let mut command = author_window_command(&root, target, &output, true)?;
        command.env(ENABLE, stage);
        let (opened, observed) = run_author_window(&command, control, &root, &output)?;
        check_owner(&project)?;
        let screenshot = super::read_author_screenshot(&output.join("native-editor.png"))?;
        let proof = &observed["save_list"];
        let disk = scene::disk(assets)?;
        let after = file_hashes(assets, &FILES)?;
        if observed["scope"] != "native_full_editor_save_list" || !observed["preset_authoring"].is_null()
            || !project.same_session(&opened) || proof["stage"] != stage
            || proof["pid"] != observed["process_id"] || proof["pid"].as_u64().is_none_or(|id| id == 0)
            || !observed["window_title"].as_str().is_some_and(|title| title.contains(&project.name))
            || proof["scene"]["added_id"] != disk["added_id"]
            || proof["scene"]["meshes"] != disk["meshes"]
        { return Err(format!("保存清单进程和独立验盘不一致 {proof} {disk}")); }
        let copies = recovery::stored_copies(&paths, &project.id)?;
        if let Some((pid, written, previous)) = saved {
            if previous != copies || proof["deferred"].is_null() != copies.is_empty() {
                return Err(format!("重开时未保留首窗的恢复副本：{previous:?} → {copies:?}"));
            }
            let reopened = &proof["reopen"]["disk"];
            if pid == proof["pid"] || written != after
                || reopened["text"]["sha256"] != after[0] || reopened["glb"]["sha256"] != after[1] {
                return Err(format!("{stage} 未独立重开，或重开读到的文件与首窗结束时不符"));
            }
        } else if stage == "current" {
            for name in locale_validation::matrix_files("f1-current") {
                super::read_author_screenshot(&output.join(name))?;
            }
            if before[..2] != after[..2] || before[2..].iter().zip(&after[2..]).any(|(a, b)| a == b) {
                return Err("保存当前场景必须同时写主件与来源，并保持另一 GLB 和文本原字节".into());
            }
        } else {
            if before.iter().zip(&after).any(|(a, b)| a == b)
                || (1..FILES.len()).any(|i| proof["cancel"]["sha256"][i] != before[i])
                || proof["text"]["disk"]["sha256"] != after[0] || proof["glb"]["disk"]["sha256"] != after[1]
            {
                return Err(format!("四件目标提前改写、未全部写入或与作者回读不符 {FILES:?}"));
            }
            for label in ["f1-plan", "f1-conflict", "f1-result", "f1-close"] {
                for name in locale_validation::matrix_files(label) {
                    super::read_author_screenshot(&output.join(name))?;
                }
            }
        }
        steps.push(json!({"stage":stage,"passed":true,"root":root,"project_id":project.id,
            "window_title":observed["window_title"],"screenshot":screenshot,"proof":proof,"disk":disk,
            "files":FILES,"original_sha256":before,"sha256":after,"stored_copies":copies}));
        saved = Some((proof["pid"].clone(), after, copies));
    }
    Ok(())
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Phase {
    Start, Scene, Glb, ScenePlan, SceneClick, SceneSaved, Text, Plan, Current, External, Retry, Conflict, Restore,
    BeforeClose, Close, Cancel, SaveAll, TextSaved, GlbSaved, Result, Reopened,
}

#[derive(Resource)]
pub(crate) struct Run {
    phase: Phase,
    started: std::time::Instant,
    dir: PathBuf,
    assets: PathBuf,
    targets: BTreeMap<PathBuf, SaveDocument>,
    edit: bool,
    scope: SaveScope,
    documents: Documents,
    mouse: Option<(Entity, bool)>,
    later: Option<Entity>,
    proof: Value,
    click_wait: u8,
}

pub(crate) fn install(app: &mut App, project: &project::Project, directory: &Path) -> Result<(), String> {
    let stage = std::env::var(ENABLE).unwrap_or_default();
    let (edit, scope) = match stage.as_str() {
        "current" => (true, SaveScope::Current),
        "current-reopen" => (false, SaveScope::Current),
        "write" => (true, SaveScope::Project),
        "reopen" => (false, SaveScope::Project),
        _ => return Ok(()),
    };
    check_owner(project)?;
    let expected_root = if scope == SaveScope::Current { "save-list-current" } else { "save-list-write" };
    let work = project.root.parent().ok_or("保存清单工程缺少本轮目录")?;
    if crate::embedded_viewport::validation::code_iteration_owner(&project.root)?.id != project.id
        || project.root != work.join(expected_root) || project.context.asset_roots != [project.root.join("assets")]
        || directory != work.join(&stage) || directory.canonicalize().map_err(|e| e.to_string())? != directory
        || std::env::var_os("FEATHRISE_PREFERENCES_FILE").as_deref() != Some(directory.join("isolated-preferences.json").as_os_str())
        || std::env::var_os("FEATHRISE_VALIDATION_GLOBAL_PLUGINS").as_deref() != Some(directory.join("isolated-global-plugins").as_os_str())
    { return Err("保存清单的工程、阶段、输出目录或隔离配置归属不符".into()); }
    // 同一轮的同一阶段只准受理一次，禁止再次用已有目录启动外部改写。
    fixture::write_new(&directory.join("save-list-owner"), project.id.as_bytes())?;
    let project = project.clone();
    embedded_validation::install(app);
    view::install_locale_document_probe(app);
    app.insert_resource(Run{
        phase: Phase::Start, started: std::time::Instant::now(), dir: directory.to_owned(), edit, scope,
        assets: project.context.asset_roots[0].clone(), targets: BTreeMap::new(),
        documents: Documents::new(move || check_owner(&project)), mouse: None, click_wait: 0,
        later: None, proof: json!({"pid":std::process::id(),"stage":stage}),
    });
    Ok(())
}

pub(crate) fn enabled(world: &World) -> bool { world.contains_resource::<Run>() }

/// 保存当前场景刻意留下独立 GLB 未保存。若已经落了副本，重开时只按一次“下次再说”以核对正式件。
pub(crate) fn prepare_open(world: &mut World) -> Result<bool, String> {
    world.resource_scope(|world, mut run: Mut<Run>| {
        let Some(prompt) = recovery::observe(world) else { return Ok(false) };
        if prompt["open"] == true && run.later.is_none() {
            if run.edit || run.scope != SaveScope::Current || prompt["recovered_batches"] != 0
                || prompt["copies"] != json!([{"kind":"glb","key":MODEL,"available":true}]) {
                return Err(format!("保存清单出现意外恢复提示：{prompt}"));
            }
            let Some(button) = recovery::button(world, false) else { return Ok(false) };
            run.proof["deferred"] = prompt;
            recovery::press(world, button);
            run.later = Some(button);
        }
        Ok(recovery::released(world, &mut run.later))
    })
}

pub(crate) fn advance(world: &mut World, ready: bool) -> Result<Option<Value>, String> {
    world.resource_scope(|world, mut run: Mut<Run>| {
        if run.started.elapsed().as_secs() > 240 {
            return Err(format!("保存清单等待 {:?} 超时，原进度 {:?}，状态栏 {:?}，证据 {}",
                run.phase, project_save_progress(world), view::status_text(world, StatusTextRole::Detail), run.proof));
        }
        if run.click_wait != 0 { run.click_wait -= 1; return Ok(None); }
        let before = run.phase;
        let result = run.drive(world, ready).map_err(|e| format!("保存清单 {:?} 失败 {e}", run.phase))?;
        if before != run.phase {
            eprintln!("保存清单 {:?} → {:?}", before, run.phase);
        }
        Ok(result.then(|| std::mem::take(&mut run.proof)))
    })
}

fn window(world: &mut World) -> Result<Entity, String> {
    world.query_filtered::<Entity, With<PrimaryWindow>>().single(world).map_err(|e| e.to_string())
}

impl Run {
    /// 只认本轮工程内的完整路径。关闭清单重新冻结文本重做后的修订，场景主从件仍须属于同一会话。
    fn capture_plan(&mut self, world: &World, closing: bool) -> Result<(), String> {
        let plan = world.resource::<SavePlan>();
        let glb = self.documents.glb_file(world)?;
        let text = (self.scope == SaveScope::Project).then(|| self.documents.text_file(world)).transpose()?;
        let main = self.assets.join(fixture::SAMPLE_SCENE_GLB);
        let scene = &plan.files().find(|row| row.path == main).ok_or("清单缺少主场景")?.document;
        if scene.kind != SaveKind::Scene || scene.key != Path::new("M1-SAMPLE")
            || self.proof["scene"]["revision"] != scene.revision || plan.pending
        { return Err(format!("清单场景或修订不符 {scene:?}")); }
        self.targets.clear();
        for row in plan.files() {
            let path = row.path.strip_prefix(&self.assets).map_err(|_| format!("清单目标越界 {row:?}"))?;
            let matches = if path == Path::new(MODEL) { row == &glb }
                else if path == Path::new(TEXT) { Some(row) == text.as_ref() }
                else { row.document == *scene };
            let current = if text.is_some() { SaveKind::Text } else { SaveKind::Scene };
            if !matches || row.operation != SaveOperation::Write || row.state != SaveState::Planned
                || row.document.ticket != 0 || path.components().any(|part| !matches!(part, Component::Normal(_)))
                || !closing && plan.is_current(row) != (row.document.kind == current)
                || self.targets.insert(row.path.clone(), row.document.clone()).is_some()
            { return Err(format!("清单目标重复、范围或文档身份不符 {row:?}")); }
        }
        for path in FILES {
            if self.targets.contains_key(&self.assets.join(path)) != (path != TEXT || text.is_some()) {
                return Err(format!("清单目标范围错误 {path}"));
            }
        }
        self.proof[if closing { "close_plan" } else { "plan" }] = Value::Array(plan.files().map(file).collect());
        Ok(())
    }

    /// 作者完成顺序可以不同。每张票只核销已计划的文件，场景全部联动行共用一次提交。
    fn verify_results(&mut self, report: &ProjectSaveReport) -> Result<(), String> {
        if self.scope == SaveScope::Current { self.targets.remove(&self.assets.join(MODEL)); }
        if report.scope() != self.scope || report.in_queue() || report.len() != self.targets.len() {
            return Err(format!("保存回执范围或行数不符 {:?}", report.files().collect::<Vec<_>>()));
        }
        let mut ticket = None;
        for row in report.files() {
            let mut expected = self.targets.remove(&row.path).ok_or_else(|| format!("重复或未计划的回执 {row:?}"))?;
            expected.ticket = row.document.ticket;
            if row.operation != SaveOperation::Write || row.state != SaveState::Written
                || expected.ticket == 0 || row.document != expected
                || expected.kind == SaveKind::Scene && *ticket.get_or_insert(expected.ticket) != expected.ticket
            { return Err(format!("回执未写入、文档换代或联动票据不一致 {row:?}")); }
        }
        self.proof["results"] = Value::Array(report.files().map(|r| file(&r)).collect());
        Ok(())
    }

    fn drafts(&self, world: &World) -> Result<Value, String> {
        let scene = embedded_validation::probe(world)?;
        let glb = self.documents.glb_snapshot(world)?;
        let text = view::close_document_snapshot(world).ok_or("关闭时原文本消失")?;
        let conflict = self.documents.pending_conflict(world)?;
        if !scene.dirty || self.proof["scene"]["save_sequence"] != scene.save_sequence
            || self.proof["scene"]["revision"] != scene.revision || text["dirty"] != true
            || glb["dirty"] != true || glb["same_document"] != true || glb["source_changed"] != false
            || self.proof["conflict"]["receipt"]["ticket"] != conflict.document.ticket
        { return Err("关闭前后原草稿、冲突票或场景保存序号已变化".into()); }
        Ok(json!({"scene":scene, "glb":glb, "text":text, "conflict":file(conflict)}))
    }

    fn click(&mut self, world: &mut World, action: StatusAction) -> Result<bool, String> {
        let candidate = view::status_button(world, action);
        let window = window(world)?;
        let done = locale_validation::click_entity(world, &mut self.mouse, window, candidate, MouseButton::Left);
        if done { self.click_wait = 3; }
        Ok(done)
    }

    fn show(&mut self, world: &mut World, label: &str, key: &str) -> Result<bool, String> {
        // 真实点击“详情”和“保存清单”。只在业务方完成投影且本地化文本可见后取图。
        if view::status_button(world, StatusAction::Close).is_none() {
            self.click(world, StatusAction::Toggle)?;
            return Ok(false);
        }
        if view::status_button(world, StatusAction::SaveList).is_some() {
            self.click(world, StatusAction::SaveList)?;
            return Ok(false);
        }
        if world.get_resource::<SavePlan>().is_none_or(|plan| plan.pending) { return Ok(false); }
        locale_validation::capture_matrix(world, &self.dir, label, |world, locale| {
            view::status_text(world, StatusTextRole::Detail).is_some_and(|text| text.contains(locale.text(key)))
        })
    }

    fn drive(&mut self, world: &mut World, ready: bool) -> Result<bool, String> {
        use Phase::*;
        let phase = self.phase;
        match phase {
            Start if ready => self.phase = Scene,
            Scene => {
                let scene = if self.edit { scene::edit(world)? } else { scene::reopened(world)? };
                if let Some(proof) = scene {
                    self.proof["scene"] = proof;
                    self.phase = Glb;
                }
            }
            Glb if self.documents.glb(world, self.edit)? => {
                self.phase = if self.edit && self.scope == SaveScope::Current { ScenePlan } else { Text };
            }
            ScenePlan if self.show(world, "f1-current", "save.list.current")? => {
                self.capture_plan(world, false)?;
                self.phase = SceneClick;
            }
            SceneClick => {
                if view::status_button(world, StatusAction::Close).is_some() {
                    self.click(world, StatusAction::Close)?;
                } else {
                    let button = scene::save_button(world)?;
                    let window = window(world)?;
                    if locale_validation::click_entity(world, &mut self.mouse, window, button, MouseButton::Left) {
                        self.phase = SceneSaved;
                    }
                }
            }
            SceneSaved => {
                let report = world.resource::<ProjectSaveReport>();
                let probe = embedded_validation::probe(world)?;
                if report.is_empty() || report.files().any(|f| matches!(f.state, SaveState::Running | SaveState::PendingAdoption)) {
                    return Ok(false);
                }
                let glb = self.documents.glb_snapshot(world)?;
                if probe.dirty
                    || Some(probe.save_sequence) <= self.proof["scene"]["save_sequence"].as_u64()
                    || glb["dirty"] != true || glb["same_document"] != true || glb["clip_count"] != 2
                { return Err(format!("当前场景保存回执或独立草稿异常 {:?}", report.files().collect::<Vec<_>>())); }
                self.proof["glb"] = glb;
                self.verify_results(report)?;
                return Ok(true);
            }
            Text if self.documents.text(world, self.edit)? => {
                self.phase = if self.edit { Plan } else { Reopened };
            }
            Plan if self.show(world, "f1-plan", "save.list.plan")? => {
                self.capture_plan(world, false)?;
                self.phase = Current;
            }
            Current => {
                if view::status_button(world, StatusAction::Close).is_some() {
                    self.click(world, StatusAction::Close)?;
                } else {
                    let window = window(world)?;
                    if self.documents.save_text(world, window, true)? { self.phase = External; }
                }
            }
            External => {
                if self.proof["current"].is_null() {
                    let Some(saved) = self.documents.verify_text(world, SaveState::Written)? else { return Ok(false); };
                    if !embedded_validation::probe(world)?.dirty || self.documents.glb_snapshot(world)?["dirty"] != true
                    { return Err("当前保存错误覆盖其他草稿或回执范围不符".into()); }
                    self.proof["current"] = saved;
                }
                if self.documents.external_text(world)? { self.phase = Retry; }
            }
            Retry => {
                let window = window(world)?;
                if self.documents.save_text(world, window, false)? { self.phase = Conflict; }
            }
            Conflict => {
                if self.proof["conflict"].is_null() {
                    let Some(row) = self.documents.verify_text(world, SaveState::Conflict)? else { return Ok(false); };
                    self.proof["conflict"] = row;
                }
                if self.show(world, "f1-conflict", "save.list.conflict")? {
                    self.phase = Restore;
                }
            }
            Restore => {
                if view::status_button(world, StatusAction::Close).is_some() {
                    self.click(world, StatusAction::Close)?;
                } else if self.documents.restore_text(world)? {
                    self.phase = BeforeClose;
                }
            }
            BeforeClose => {
                let Some(hashes) = self.documents.close_hashes(&FILES)? else { return Ok(false); };
                if hashes[0] != self.proof["current"]["disk"]["sha256"] {
                    return Err("关闭前文本没有恢复到首笔写入版本".into());
                }
                self.proof["before_close"] = json!({"drafts":self.drafts(world)?, "sha256":hashes});
                crate::native_project_close::request_validation_close(world)?;
                self.phase = Close;
            }
            Close if locale_validation::capture_matrix(world, &self.dir, "f1-close", |world, locale| {
                world.get_resource::<SavePlan>().is_some_and(|plan| !plan.pending)
                    && crate::native_project_close::shows_save_plan(world, locale.text("save.list.all"))
            })? => {
                self.capture_plan(world, true)?;
                crate::native_project_close::cancel_validation_close(world)?;
                self.phase = Cancel;
            }
            Cancel if !world.resource::<crate::native_project_close::NativeProjectCloseState>().captures_input() => {
                let drafts = self.drafts(world)?;
                if !world.resource::<Messages<AppExit>>().is_empty() || project_save_progress(world) != ProjectSaveProgress::Idle
                    || drafts != self.proof["before_close"]["drafts"]
                { return Err("取消关闭没有退回空闲状态，或已改变原草稿和冲突回执".into()); }
                let Some(hashes) = self.documents.close_hashes(&FILES)? else { return Ok(false); };
                if hashes != self.proof["before_close"]["sha256"] {
                    return Err(format!("取消关闭时四个文件发生变化 {hashes}"));
                }
                self.proof["cancel"] = json!({"drafts":drafts, "sha256":hashes});
                request_save_all(world)?;
                self.phase = SaveAll;
            }
            SaveAll => match project_save_progress(world) {
                ProjectSaveProgress::Running{..} => (),
                ProjectSaveProgress::Succeeded => self.phase = TextSaved,
                other => return Err(format!("工程队列没有成功 {other:?}")),
            },
            TextSaved => {
                if let Some(text) = self.documents.verify_text(world, SaveState::Written)? {
                    self.proof["text"] = text;
                    self.phase = GlbSaved;
                }
            }
            GlbSaved => {
                if let Some(model) = self.documents.verify_glb(world)? {
                    self.proof["glb"] = model;
                    let report = world.resource::<ProjectSaveReport>();
                    let scene = embedded_validation::probe(world)?;
                    if scene.dirty || Some(scene.save_sequence) <= self.proof["scene"]["save_sequence"].as_u64() {
                        return Err("工程保存后场景仍脏或保存序号未推进".into());
                    }
                    self.verify_results(report)?;
                    self.phase = Result;
                }
            }
            Result if self.show(world, "f1-result", "save.list.project_result")? => return Ok(true),
            Reopened => if let Some(proof) = self.documents.verify_reopened(world, self.scope == SaveScope::Project)? {
                self.proof["reopen"] = proof;
                return Ok(true);
            },
            _ => (),
        }
        Ok(false)
    }
}
