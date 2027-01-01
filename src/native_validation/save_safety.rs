//! 保存前退出和联合保存中断的独占工程。每种故障均由新的作者进程触发，父驱动在重开前先查盘。
use super::{BuildControl, author_window_command, build_process, digest, fixture, fixture_project_name,
    project, project_template, read_author_screenshot, tail, write_author_fixture_owner};
use crate::embedded_viewport::validation::{code_iteration_asset_hashes, code_iteration_owner};
use crate::native_play_recovery_validation::check_owner;
use feathrise_editor_scene::standalone::{save_batch_validation as joint, validation_fixture};
use serde_json::{Value, json};
use std::{collections::BTreeMap, fs, path::{Path, PathBuf}, process::Command, time::Duration};

mod audit;
mod driver;
mod growth;
mod layout;
mod retry;
mod verify;
pub(crate) use driver::install;

pub(super) const MODE: &str = "FEATHRISE_SAVE_SAFETY_VALIDATION";
const TOKEN: &str = "FEATHRISE_SAVE_PROBE_NONCE";
const LABEL: &str = "独立工程 A";
const INITIAL: &str = "自有工程的关闭验收文本\n";
const EXTERNAL: &str = "本轮外部新版\n";
const MODEL: &str = "scene/animation.glb";
const TEXT: &str = validation_fixture::CLOSE_DOCUMENT_PATH;
const EDITOR_EXIT: u32 = 85;
const BATCH_EXIT: u32 = 86;
// 本机冷构建已超过普通窗口专项的 30 分钟。仅为包含游戏编译的验收留出构建时段。
const GAME_BUILD: Duration = Duration::from_secs(3600);
const WINDOW: Duration = Duration::from_secs(120);
type Hashes = BTreeMap<PathBuf, String>;

fn is_v1(mode: &str) -> bool { matches!(mode, "game-exit" | "editor-exit") }

fn read(path: &Path) -> Result<Value, String> {
    let bytes = fs::read(path).map_err(|e| format!("读取 {} 失败：{e}", path.display()))?;
    serde_json::from_slice(&bytes).map_err(|e| format!("无法解析 {}：{e}", path.display()))
}

fn write(path: &Path, record: &Value) -> Result<(), String> {
    fixture::write_new(path, &serde_json::to_vec_pretty(record).map_err(|e| e.to_string())?)
}

/// 在持有本次 Job 的父进程登记实际子 PID。一般 Cargo 命令、其他验收或继承的环境不构成许可。
pub(crate) fn record_child(command: &Command, pid: u32) {
    let env = |name: &str| command.get_envs().find_map(|(key, value)| (key == name).then_some(value).flatten());
    let (Some(nonce), Some(directory)) = (env(TOKEN), env("NEW_EDITOR_NATIVE_SMOKE_DIR")) else { return };
    let output = Path::new(directory);
    let Ok(mut record) = read(&output.join("request.json")) else { return };
    let mut args = command.get_args();
    if record["parent_pid"] != std::process::id() || record["nonce"].as_str() != nonce.to_str()
        || record["mode"].as_str() != env(MODE).and_then(|mode| mode.to_str())
        || record["executable"] != json!(Path::new(command.get_program()))
        || args.next() != Some("--native-editor".as_ref()) || args.next() != Some("--project".as_ref())
        || args.next().map(Path::new) != record["project_root"].as_str().map(Path::new) { return; }
    record["pid"] = json!(pid);
    if let Err(error) = write(&output.join("launch.json"), &record) { eprintln!("{error}"); }
}

fn snapshot(project: &project::Project) -> Result<Hashes, String> {
    let root = &project.root;
    let assets = root.join("assets");
    check_owner(project)?;
    if !code_iteration_owner(root)?.same_session(project) || project.context.asset_roots != [assets.clone()]
        || assets.canonicalize().map_err(|e| e.to_string())? != assets {
        return Err("中断验收工程或资产根已变更".into());
    }
    code_iteration_asset_hashes(root)
}

/// 原动画小夹具提供完整三角形和通道。两条独立路径和节点名使错写另一份源也能从重开结果识别。
fn prepare(project: &project::Project, v1: bool) -> Result<(), String> {
    use bevy::gltf::gltf::Glb;
    let assets = project.root.join("assets");
    if v1 { return fixture::write_new(&assets.join(TEXT), INITIAL.as_bytes()); }
    let mut placements = fixture::read_sample_placements(&assets)?;
    let bytes = fs::read(assets.join(MODEL)).map_err(|e| e.to_string())?;
    let mut glb = Glb::from_slice(&bytes).map_err(|e| e.to_string())?;
    let mut doc: Value = serde_json::from_slice(&glb.json).map_err(|e| e.to_string())?;
    for (index, path) in joint::SOURCES.iter().enumerate() {
        doc["nodes"][0]["name"] = json!(joint::ORIGINAL[index]);
        // 网格和节点必须异名，避免旧网格名在重开时冒充改名后的节点。
        doc["meshes"][0]["name"] = json!(joint::MESHES[index]);
        glb.json = std::borrow::Cow::Owned(serde_json::to_vec(&doc).map_err(|e| e.to_string())?);
        fixture::write_new(&assets.join(path), &glb.to_vec().map_err(|e| e.to_string())?)?;
        placements.placements.push(serde_json::from_value(json!({
            "id":format!("safety-{index}"),"asset_path":path,"asset_target":{"kind":"scene0","collision":false},
            "translation":[if index == 0 { -3.0 } else { 3.0 },1.0,0.0],"yaw_degrees":0,"scale":[1,1,1]
        })).map_err(|e| e.to_string())?);
    }
    fixture::write_sample_scene_glb(&assets, &placements, None)?;
    // 保存前注入第三方字段。长整数超出 u64，不能以两次同样舍入的 Value 比较冒充无损。
    for relative in EXTENSION_FILES {
        let file = assets.join(relative);
        let mut value: Value = feathrise_scene_content::authoring_io::read_json_file(&file)?;
        value["external_probe"] = json!({"value":"large-integer-probe"});
        if relative == feathrise_scene_content::SCENE_CATALOG_ASSET_PATH {
            let entry = value["scenes"].as_array_mut().and_then(|rows|
                rows.iter_mut().find(|row| row["id"] == "M1-SAMPLE")).ok_or("缺少原场景条目")?;
            entry["vendor"] = json!({"keep":[1,2,3]});
        }
        let text = value.to_string().replace("\"large-integer-probe\"", PROBE_INTEGER);
        fs::write(file, format!("\u{feff}{text}\n")).map_err(|e| e.to_string())?;
    }
    Ok(())
}

const PROBE_INTEGER: &str = "1844674407370955161707";
const EXTENSION_FILES: [&str; 3] = [
    feathrise_scene_content::SCENE_CATALOG_ASSET_PATH, super::CLOSE_SCENE_MANIFEST_PATH,
    "scenes/M1-SAMPLE/portals.scene_portals.json",
];

struct Run<'a> {
    project: &'a project::Project,
    target: &'a Path,
    control: &'a BuildControl,
    work: &'a Path,
    mode: &'a str,
    batch_lod: bool,
    steady: bool,
}

impl Run<'_> {
    // 恢复失败时，作者在创建窗口前就应拒绝加载。仍需同一份父子身份、进程退出与清退记录。
    fn launch(&self, name: &str, reopen: bool, expected: u32, steps: &mut Vec<Value>) -> Result<(Value, String), String> {
        let output = self.work.join(name);
        let mut command = author_window_command(&self.project.root, self.target, &output, true)?;
        let nonce = bevy::asset::uuid::Uuid::new_v4().simple().to_string();
        command.env(TOKEN, &nonce).env(MODE, self.mode)
            .env_remove("FEATHRISE_V2_SAVE_TICKET").env_remove("FEATHRISE_V2_SAVE_NONCE");
        if reopen {
            // 第二个进程只更换证据目录，仍用本工程原来的隔离偏好和插件，不能用清空状态代替重启。
            let previous = self.work.join("editor-1");
            command.env("FEATHRISE_PREFERENCES_FILE", previous.join("isolated-preferences.json"))
                .env("FEATHRISE_VALIDATION_GLOBAL_PLUGINS", previous.join("isolated-global-plugins"));
        } else {
            // 只预置本轮首窗的语言。重开必须从同一份个人偏好读取，不能再次写入掩盖变化。
            write(&output.join("isolated-preferences.author.json"), &layout::preferences(layout::case(self.mode, self.batch_lod)))?;
            if !is_v1(self.mode) {
                command.env("FEATHRISE_V2_SAVE_TICKET", output.join("v2-ticket.json"))
                    .env("FEATHRISE_V2_SAVE_NONCE", &nonce);
            }
        }
        let mut request = json!({"mode":self.mode, "batch_lod":self.batch_lod,
            "reopen":reopen,"nonce":nonce, "project_root":self.project.root,
            "project_id":self.project.id, "parent_pid":std::process::id(), "executable":Path::new(command.get_program())});
        if self.steady && !reopen { request["steady"] = json!(true); }
        write(&output.join("request.json"), &request)?;
        let timeout = if !reopen && self.mode == "game-exit" { GAME_BUILD + WINDOW * 2 }
            else if self.steady && !reopen { growth::TIMEOUT + WINDOW * 2 } else { WINDOW * 3 };
        let result = build_process::run(&command, self.control, Some(timeout), tail)?;
        fixture::write_new(&output.join("process.log"), format!("{}\n{}", result.stdout, result.stderr).as_bytes())?;
        let launch = read(&output.join("launch.json"))?;
        let mut expected_launch = request;
        expected_launch["pid"] = launch["pid"].clone();
        steps.push(json!({"stage":"owned_editor","launch":launch,"exit_code":result.exit_code,
            "expected":expected,"job_empty":!self.control.cleanup_failed(),"log":output.join("process.log")}));
        if result.exit_code != expected || self.control.cleanup_failed() {
            return Err(format!("作者子进程退出 {}，期望 {expected}，见 {}", result.exit_code, output.display()));
        }
        if expected_launch != launch || launch["pid"].as_u64().is_none_or(|id| id == 0 || id == std::process::id() as u64) {
            return Err("作者进程与本次启动请求不一致".into());
        }
        Ok((launch, result.stderr))
    }

    fn editor(&self, reopen: bool, steps: &mut Vec<Value>) -> Result<Value, String> {
        let name = if reopen { "editor-2" } else { "editor-1" };
        let output = self.work.join(name);
        let expected = match (reopen, self.mode) {
            (false, "editor-exit") => EDITOR_EXIT,
            (false, "interrupt") => BATCH_EXIT,
            _ => 0,
        };
        let (launch, _) = self.launch(name, reopen, expected, steps)?;
        let state = read(&output.join("observed.json"))?;
        if state["launch"] != launch
            || !state["title"].as_str().is_some_and(|title| title.contains(&self.project.name)) {
            return Err("作者窗口、工程与父进程启动记录不一致".into());
        }
        let image = read_author_screenshot(&output.join("author.png"))?;
        if state["render_readiness"]["ready"] != true || state["render_readiness"]["ticket"] != 1 {
            return Err("缺少本轮作者取景的渲染回执".into());
        }
        if state["layout"]["physical"] != json!([image["width"], image["height"]]) {
            return Err("作者截图与实际窗口尺寸不符".into());
        }
        if let Some(recovery) = state.get("recovery_prompt") {
            let prompt = read_author_screenshot(&output.join("recovery.png"))?;
            if recovery["layout"]["physical"] != json!([prompt["width"], prompt["height"]]) {
                return Err("恢复提示截图与窗口尺寸不符".into());
            }
            steps.push(json!({"stage":"recovery_prompt","state":recovery,"image":prompt}));
        } else if reopen && (is_v1(self.mode) || self.mode == "interrupt") {
            return Err("重开缺少实际恢复选择与截图".into());
        }
        steps.push(json!({"stage":"editor_observation","observation":state,"image":image}));
        if !reopen && expected == 0 {
            let result = read_author_screenshot(&output.join("result.png"))?;
            if state["layout"]["physical"] != json!([result["width"], result["height"]]) {
                return Err("结果截图与原作者窗口尺寸不符".into());
            }
            let rendered = read(&output.join("result-render.json"))?;
            if rendered["ready"] != true || rendered["ticket"] != 2 {
                return Err("缺少本次操作后的渲染回执".into());
            }
            steps.push(json!({"stage":"editor_result","image":result,"render_readiness":rendered}));
        }
        Ok(state)
    }
}

pub(super) fn run(work: &Path, repository: &Path, target: &Path, control: &BuildControl,
    steps: &mut Vec<Value>, requested: &str) -> Result<(), String> {
    // lod- 只切换场景编辑。子窗及游戏冷构建时限共用原工况，最终报告保留完整名称。
    let (mode, batch_lod) = match requested {
        "interrupt-retry" => ("interrupt", false),
        "steady-editor-exit" => ("editor-exit", false),
        _ => match requested.strip_prefix("lod-") {
            Some(mode) if is_v1(mode) => (mode, true),
            _ => (requested, false),
        },
    };
    if !is_v1(mode) && !matches!(mode, "control" | "stage-error" | "replace-error" | "interrupt") {
        return Err(format!("未定义的中断验收：{mode}"));
    }
    let root = project_template::create_with_control(&work.join(LABEL), &fixture_project_name("保存中断核验"), repository, control)?;
    fixture::prepare(&root, "保存中断核验")?;
    let project = project::open(&root)?;
    write_author_fixture_owner(&project)?;
    prepare(&project, is_v1(mode))?;
    if batch_lod { super::history::prepare_chests(&project.root.join("assets"))?; }
    let before = snapshot(&project)?;
    write(&work.join("before.json"), &json!(before))?;
    let run = Run { project: &project, target, control, work, mode, batch_lod, steady: requested == "steady-editor-exit" };
    let first = run.editor(false, steps)?;
    let mut disk = snapshot(&project)?;
    write(&work.join("after-exit.json"), &json!(disk))?;
    let output = work.join("editor-1");
    let mut checked = None;
    if is_v1(mode) {
        if run.steady {
            let evidence = read(&output.join("growth.json"))?;
            growth::verify(&evidence, &first)?;
            steps.push(json!({"stage":"continuous_history","windows":evidence["windows"]}));
        }
        if disk != before { return Err("三类草稿在未保存退出时改变了源资产".into()); }
        if mode == "game-exit" {
            let live = read(&output.join("live.json"))?;
            let game = super::verify_game(&project.root, &output.join("game"))?;
            verify::live_after_game(&first, &live, &game, read(&output.join("game/launch.json"))?)?;
            steps.push(json!({"stage":"live_after_game_exit","proof":live,
                "game_screenshot":read_author_screenshot(&output.join("game/game.png"))?}));
        } else if output.join("live.json").exists() || output.join("game").exists() {
            return Err("仅中断作者进程时出现了游戏验收记录".into());
        }
        // 一组核实完整恢复，一组在重开前人为外改文本，确认只跳过冲突项。
        if mode == "game-exit" {
            verify::external_change(&project, &before)?;
            disk.insert(PathBuf::from(TEXT), digest(EXTERNAL.as_bytes()));
            if snapshot(&project)? != disk { return Err("外部写入影响了文本以外的资产".into()); }
        }
    } else {
        let launch = &first["launch"];
        let details = audit::audit(&output, mode, launch["pid"].as_u64().ok_or("缺少进程号")? as u32,
            launch["nonce"].as_str().ok_or("缺少本轮身份")?, &before, &disk)?;
        steps.push(json!({"stage":"transaction","audit":details}));
        if requested == "interrupt-retry" { checked = Some(retry::exercise(&run, &details, &before, &disk, steps)?); }
    }
    let second = run.editor(true, steps)?;
    let final_disk = snapshot(&project)?;
    write(&work.join("after-reopen.json"), &json!(final_disk))?;
    // 只在未提交的联合批次期待恢复旧版。其余工况（包括文本外改）重开不能改动实盘。
    let expected = if mode == "interrupt" { &before } else { &disk };
    if first["launch"]["pid"] == second["launch"]["pid"] || &final_disk != expected {
        return Err("未取得独立进程，或重开后的完整资产清单与预期不符".into());
    }
    if let Some(files) = checked {
        // 已核阶段只准清理双侧凭据。即使内容相同，替换正式件也会更换文件号。
        let actual = retry::inventory(&run)?;
        write(&work.join("editor-2/after.json"), &json!(actual))?;
        if actual != files { return Err("清理已核凭据时正式件发生变化".into()); }
    }
    let review = if is_v1(mode) { verify::drafts(&first, &second, mode, &before)? }
        else { verify::batch(&project, &first, &second, mode, &before)? };
    steps.push(json!({"stage":"independent_reopen","mode":requested,"review":review,"passed":true}));
    Ok(())
}
