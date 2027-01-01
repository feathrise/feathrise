//! V2 只在自有工程的一次后台联合保存中取证。普通构建不装配观测、故障或退出路径。
use super::{DraftSaveError, safe_asset_path};
use feathrise_scene_content::{
    authoring_io::{bytes_hash, file_hash},
    authoring_transaction::{PreparedWrite, write::PreparedProducer},
    project_descriptor::{
        DESCRIPTOR_FILE_NAME, DESCRIPTOR_MAX_BYTES, ordinary, parse_descriptor, read_small_file,
        read_small_json,
    },
};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::{
    fs::{self, File},
    io::Write,
    path::{Path, PathBuf},
};

#[cfg(test)]
mod tests;

const SCENE: &str = "scenes/M1-SAMPLE/scene.glb";
const SOURCES: [&str; 2] = ["scene/safety-a.glb", "scene/safety-b.glb"];
const TICKET: &str = "v2-ticket.json";
const BATCH: &str = "v2-batch.json";
const INTERRUPT: &str = "v2-interrupt.json";
const RESULT: &str = "v2-result.json";

#[derive(Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "kebab-case")]
enum Mode {
    Control,
    StageError,
    ReplaceError,
    Interrupt,
}

#[derive(Deserialize, PartialEq, Eq)]
struct Ticket {
    schema: u8,
    mode: Mode,
    pid: u32,
    nonce: String,
    project_root: PathBuf,
    scene: String,
    sources: [String; 2],
    // 从父进程记录冻结，票据自身无权指定或改写启动身份。
    #[serde(skip)]
    launch: Value,
}

fn message(error: std::io::Error) -> String {
    error.to_string()
}

fn canonical(path: &Path) -> Result<PathBuf, String> {
    if !ordinary(&fs::symlink_metadata(path).map_err(message)?) {
        return Err(format!("V2 验收路径不能经过链接：{}", path.display()));
    }
    path.canonicalize().map_err(message)
}

fn verify(root: &Path, output: &Path, nonce: &str) -> Result<Ticket, String> {
    let project = root.parent().ok_or("V2 缺少工程根")?;
    let work = project.parent().ok_or("V2 缺少自有工作目录")?;
    if canonical(root)? != root || root != project.join("assets") || canonical(project)? != project
        || project != work.join("独立工程 A") || output != work.join("editor-1")
        || canonical(output)? != output
    {
        return Err("V2 工程或输出目录与本轮夹具不符".into());
    }
    let mut ticket: Ticket = serde_json::from_value(read_small_json(&output.join(TICKET), 4096)?)
        .map_err(|error| error.to_string())?;
    if ticket.schema != 1 || ticket.pid != std::process::id() || ticket.nonce != nonce
        || nonce.len() != 32 || !nonce.bytes().all(|c| c.is_ascii_digit() || matches!(c, b'a'..=b'f'))
        || ticket.project_root != project || ticket.scene != SCENE || ticket.sources != SOURCES
    {
        return Err("V2 票据的进程、验收任务或目标已改变".into());
    }
    // 票据仅标识本次子进程，工程还须持有父驱动建立的原租约及其对应的清单。
    let owner = read_small_json(&project.join(".new-editor-recovery-owner.json"), 4096)?;
    let bytes = read_small_file(&project.join(DESCRIPTOR_FILE_NAME), DESCRIPTOR_MAX_BYTES as u64)?;
    let descriptor: Value = parse_descriptor(DESCRIPTOR_FILE_NAME, &bytes)?;
    if owner["schema"] != 1 || owner["purpose"] != "native-play-recovery"
        || owner["project_id"].as_str().is_none_or(str::is_empty)
        || owner["project_id"] != descriptor["id"] || owner["project_root"] != json!(project)
        || owner["descriptor_sha256"] != bytes_hash(&bytes)
    {
        return Err("V2 缺少当前工程的有效验收租约".into());
    }
    // 与原生验收入口核对同一组父级 owner、正式夹具来源和启动请求。仅凭可编辑的故障票据不能退出。
    let work_owner = read_small_json(&work.join(".feathrise-native-validation-owner.json"), 4096)?;
    let source = read_small_json(&project.join(".native-fixture-provenance.json"), 128 * 1024)?;
    if work_owner["schema"] != 1 || work_owner["purpose"] != "ordinary-author-boundary-validation"
        || work_owner["work_root"] != json!(work) || source["schema"] != 1
        || source["purpose"] != work_owner["purpose"] || source["project_root"] != json!(project)
        || source["project_id"] != descriptor["id"] || source["not_in_normal_template"] != true
        || source["scope"] != "explicit-owned-native-fixture-only"
    {
        return Err("V2 验收工作目录或夹具来源已失效".into());
    }
    let mut request = read_small_json(&output.join("request.json"), 4096)?;
    let launch = read_small_json(&output.join("launch.json"), 4096)?;
    if request["mode"] != json!(ticket.mode) || request["reopen"] != false
        || request["nonce"] != nonce || request["project_root"] != json!(project)
        || request["project_id"] != descriptor["id"] || request.get("pid").is_some()
        || request["parent_pid"].as_u64().and_then(|pid| u32::try_from(pid).ok())
            .is_none_or(|pid| pid == 0 || pid == ticket.pid)
        || request["executable"] != json!(std::env::current_exe().map_err(message)?)
    {
        return Err("V2 故障票据与本次父进程请求不一致".into());
    }
    request["pid"] = json!(ticket.pid);
    if launch != request {
        return Err("V2 启动记录与请求或实际子进程不一致".into());
    }
    ticket.launch = launch;
    Ok(ticket)
}

#[derive(Serialize)]
struct Entry {
    path: String,
    old: String,
    #[cfg(windows)]
    old_identity: Option<(u64, [u8; 16])>,
    new: String,
    stage: String,
    backup: String,
    backup_digest: String,
}

pub(super) struct Probe {
    ticket: Ticket,
    output: PathBuf,
    targets: Vec<String>,
    first: Option<Entry>,
    first_verified: bool,
    #[cfg(windows)]
    _reader: Option<File>,
}

impl Probe {
    pub(super) fn arm(
        root: &Path, writes: &mut Vec<PreparedWrite<'_>>, no_deletions: bool,
    ) -> Result<Option<Self>, String> {
        let Some(ticket) = std::env::var_os("FEATHRISE_V2_SAVE_TICKET") else { return Ok(None) };
        let nonce = std::env::var("FEATHRISE_V2_SAVE_NONCE").map_err(|_| "V2 缺少任务标识")?;
        let mode = std::env::var("FEATHRISE_SAVE_SAFETY_VALIDATION").map_err(|_| "V2 缺少启动模式")?;
        let directory = std::env::var_os("NEW_EDITOR_NATIVE_SMOKE_DIR").ok_or("V2 缺少验收输出目录")?;
        let output = canonical(Path::new(&directory))?;
        if canonical(Path::new(&ticket))? != output.join(TICKET) || !no_deletions
            || std::env::var("FEATHRISE_SAVE_PROBE_NONCE").as_deref() != Ok(nonce.as_str())
            || !std::env::args_os().any(|arg| arg == "--native-editor")
        {
            return Err("V2 只允许原作者验收子进程的非删除批次".into());
        }
        Self::prepare(root, output, &nonce, &mode, writes).map(Some)
    }

    fn prepare(
        root: &Path, output: PathBuf, nonce: &str, mode: &str, writes: &mut Vec<PreparedWrite<'_>>,
    ) -> Result<Self, String> {
        let ticket = verify(root, &output, nonce)?;
        if ticket.launch["mode"] != mode {
            return Err("V2 票据与父进程指定的启动模式不一致".into());
        }
        for marker in [BATCH, INTERRUPT, RESULT] {
            if output.join(marker).try_exists().map_err(message)? {
                return Err(format!("V2 输出已存在，拒绝复用旧验收：{marker}"));
            }
        }
        let mut targets = Vec::with_capacity(writes.len());
        for write in writes.iter() {
            let relative = write.path.strip_prefix(root).ok().and_then(Path::to_str)
                .ok_or("V2 目标不在自有资产根")?.replace('\\', "/");
            let path = safe_asset_path(root, &relative)?;
            let required = relative == SCENE || SOURCES.contains(&relative.as_str());
            // 场景可能首次登记附属文件；只允许缺席的附属目标，三份待编辑 GLB 必须有原件。
            let valid = match fs::symlink_metadata(&path) {
                Ok(meta) => meta.is_file() && canonical(&path)? == path,
                Err(error) if !required && error.kind() == std::io::ErrorKind::NotFound => {
                    let parent = path.parent().ok_or("V2 缺少目标目录")?;
                    canonical(parent)? == parent
                }
                Err(error) => return Err(message(error)),
            };
            if !valid {
                return Err(format!("V2 目标不是自有原件：{relative}"));
            }
            targets.push(relative);
        }
        for required in [SCENE, SOURCES[0], SOURCES[1]] {
            if targets.iter().filter(|path| path.as_str() == required).count() != 1 {
                return Err(format!("V2 联合批次缺少唯一正式目标：{required}"));
            }
        }
        let probe = Self {
            ticket, output, targets, first: None, first_verified: false,
            #[cfg(windows)]
            _reader: None,
        };
        if probe.ticket.mode == Mode::StageError {
            // 原 GLB 候选仍由业务生成。在原事务的流式 stage 内写出半份并刷新后模拟写入失败。
            let index = probe.targets.iter().position(|p| p == SOURCES[1]).unwrap();
            let write = writes.remove(index);
            let path = write.path.clone();
            let PreparedProducer::Bytes(produce) = write.into_producer() else {
                return Err("V2 源 GLB 不再是字节写入项".into());
            };
            writes.insert(index, PreparedWrite::streaming(path, move |writer| {
                let bytes = produce()?;
                let bytes = bytes.as_slice();
                writer.write_all(&bytes[..bytes.len() / 2]).and_then(|()| writer.flush()).map_err(message)?;
                Err(format!("V2 stage-error：{} 已写出 {} 字节后模拟失败", SOURCES[1], bytes.len() / 2))
            }));
            // 没有任何 replace 回调，不能把尚未全部生成的 stage 记作已确认的新版本。
            probe.write(BATCH, json!({"targets":probe.targets, "entries":[], "stage_error":SOURCES[1]}))?;
        }
        Ok(probe)
    }

    fn write(&self, name: &str, mut data: Value) -> Result<(), String> {
        // IO 可能跨过父驱动撤票、换工程或输出目录重建。包括中断信号在内的每份证据都须复核。
        if verify(&self.ticket.project_root.join("assets"), &self.output, &self.ticket.nonce)? != self.ticket {
            return Err("V2 取证前票据已失效".into());
        }
        data["mode"] = json!(self.ticket.mode);
        data["nonce"] = json!(self.ticket.nonce);
        data["pid"] = json!(self.ticket.pid);
        let mut file = File::create_new(self.output.join(name)).map_err(message)?;
        file.write_all(data.to_string().as_bytes()).and_then(|()| file.sync_all()).map_err(message)
    }

    /// SDK 从 1 开始编号，短时共享冲突会多次回调同一序号。只观察一次，不按重试次数计数。
    pub(super) fn before_replace(&mut self, index: usize, path: &Path) -> Result<bool, String> {
        let root = self.ticket.project_root.join("assets");
        if index == 1 && self.first.is_none() {
            let entries = snapshot(&root, path, &self.targets)?;
            self.write(BATCH, json!({"targets":self.targets, "entries":entries}))?;
            self.first = entries.into_iter().next();
            if self.ticket.mode == Mode::ReplaceError {
                // 整批已做独立备份。只锁住第二份源的正式文件，版本检查照常执行，真实替换由系统拒绝。
                #[cfg(windows)]
                {
                    use std::os::windows::fs::OpenOptionsExt;
                    const SHARE_READ_WRITE: u32 = 1 | 2;
                    self._reader = Some(File::options().read(true).share_mode(SHARE_READ_WRITE)
                        .open(root.join(SOURCES[1])).map_err(message)?);
                }
                #[cfg(not(windows))]
                return Err("V2 replace-error 需要 Windows 文件共享语义".into());
            }
        }
        if index == 2 && !self.first_verified {
            let first = self.first.as_ref().ok_or("V2 未观测到第一项替换")?;
            if path != root.join(&self.targets[1]) || root.join(&first.stage).try_exists().map_err(message)?
                || file_hash(&root.join(&first.path))? != first.new
                || file_hash(&root.join(&first.backup))? != first.old
            {
                return Err("V2 首项发布或旧副本未获确认".into());
            }
            self.first_verified = true;
            if self.ticket.mode == Mode::Interrupt {
                self.write(INTERRUPT, json!({
                    "first":first.path, "second":self.targets[1], "first_verified":true,
                    "first_changed": first.old != first.new,
                }))?;
                return Ok(true);
            }
        }
        Ok(false)
    }

    pub(super) fn record(self, result: &Result<(), DraftSaveError>) {
        let failure = result.as_ref().err();
        let evidence = self.write(RESULT, json!({
            "success":result.is_ok(), "first_verified":self.first_verified,
            "rollback_complete":failure.map(DraftSaveError::rollback_complete),
            "rollback_targets":failure.map(DraftSaveError::reload_asset_paths).unwrap_or_default(),
            "error":failure.map(ToString::to_string),
        }));
        if let Err(error) = evidence {
            // 取证失败由父驱动判为未验，不能把已完成的文件事务改报为失败。
            eprintln!("V2 保存回执未能落盘：{error}");
        }
    }
}

/// 只读 SDK 已产生的同目录阶段文件。若同 PID 有多份候选，拒绝猜测本次事务号。
fn snapshot(root: &Path, first: &Path, targets: &[String]) -> Result<Vec<Entry>, String> {
    let name = first.file_name().and_then(|name| name.to_str()).ok_or("V2 无首项文件名")?;
    let prefix = format!(".{name}.scene-save-{}-", std::process::id());
    let mut counter = None;
    for entry in fs::read_dir(first.parent().ok_or("V2 无首项目录")?).map_err(message)? {
        let entry = entry.map_err(message)?;
        let name = entry.file_name();
        if let Some(id) = name.to_str().and_then(|name| name.strip_prefix(&prefix))
            .and_then(|s| s.strip_suffix("-0.stage")).and_then(|s| s.parse::<u64>().ok())
            && counter.replace(id).is_some()
        {
            return Err("V2 首项存在多份同进程暂存，无法确认归属".into());
        }
    }
    let counter = counter.ok_or("V2 未找到本进程首项暂存")?;
    targets.iter().enumerate().map(|(index, path)| {
        let (dir, file) = path.split_at(path.rfind('/').map_or(0, |i| i + 1));
        let stem = format!("{dir}.{file}.scene-save-{}-{counter}-{index}", std::process::id());
        let stage = format!("{stem}.stage");
        let backup = format!("{stem}.backup");
        let staged = root.join(&stage);
        if canonical(&staged)? != staged {
            return Err(format!("V2 暂存路径已改变：{stage}"));
        }
        let old = file_hash(&root.join(path))?;
        let new = file_hash(&staged)?;
        // 首项发布前必须实读每份备份。原本缺席的新增件也不能凭空多出旧版。
        let copy = root.join(&backup);
        let backup_digest = file_hash(&copy)?;
        if backup_digest != old || old != "missing" && canonical(&copy)? != copy {
            return Err(format!("V2 发布前备份与原件不符：{path}"));
        }
        if new == "missing" || (path == SCENE || SOURCES.contains(&path.as_str())) && new == old {
            return Err(format!("V2 缺少实际写入的候选版本：{path}"));
        }
        // 首件被换出后旧文件号不再可读，首个替换回调就固定原身份供父进程核对。
        #[cfg(windows)]
        let old_identity = if old == "missing" { None } else {
            let target = root.join(path);
            let key = feathrise_editor_assets::files::identity::file_key(&File::open(&target).map_err(message)?, &target)?;
            Some((key.volume, key.id))
        };
        Ok(Entry { path: path.clone(), old, new, stage, backup, backup_digest,
            #[cfg(windows)]
            old_identity,
        })
    }).collect()
}
