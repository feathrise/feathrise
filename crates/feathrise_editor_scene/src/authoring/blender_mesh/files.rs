//! Blender 进程的收件与发布。标准 GLB 是唯一模型数据，所有文件操作都在 IO 任务中执行。

use feathrise_editor_assets::{
    blender_export::{self, EXPORTER_FILENAME},
    glb_metadata::{open_glb, ordinary},
};
use feathrise_editor_project_browser_model::file_operations::FileEntryStamp;
use feathrise_scene_content::{
    ScenePlacementRecord, ScenePlacementsAsset,
    authoring_io::{bytes_hash, file_hash, safe_content_path},
    write_scene_placements_glb,
};
use std::{
    fs::{self, File, OpenOptions},
    io::{self, Read, Seek, SeekFrom, Write},
    path::{Path, PathBuf},
    process::{Child, Command, ExitStatus, Stdio},
    sync::{Arc, OnceLock},
    time::{SystemTime, UNIX_EPOCH},
};

const BRIDGE: &str = include_str!("网格编辑会话.py");
const BRIDGE_MODULES: &[(&str, &str)] = &[
    ("多边面往返.py", include_str!("多边面往返.py")),
    ("骨架动作往返.py", include_str!("骨架动作往返.py")),
];
const VERSION: &str = "save.version";
const RESULT: &str = "model.glb";
const GLB_FORMAT_MAX_BYTES: u64 = u32::MAX as u64; // GLB 文件头以 32 位无符号整数记录文件总长度。

pub(super) struct BlenderProcess {
    bridge: Bridge,
    root: PathBuf,
    folder: String,
    revision: u64,
    digest: String,
}

/// 草稿交接必须等实际导入完成。只有协调器能放行，取消或离开工程会关闭本次交接。
pub(super) struct PreparedLaunch(Arc<LaunchGate>);

#[derive(Default)]
pub(super) struct LaunchGate {
    ready: OnceLock<()>,
    failed: OnceLock<String>,
    accept: OnceLock<bool>,
}

impl PreparedLaunch {
    pub(super) fn new() -> (Self, Arc<LaunchGate>) {
        let gate = Arc::new(LaunchGate::default());
        (Self(gate.clone()), gate)
    }

    pub(super) fn poll(&self) -> Option<Result<(), String>> {
        if let Some(error) = self.0.failed.get() { return Some(Err(error.clone())); }
        self.0.ready.get().map(|_| Ok(()))
    }

    pub(super) fn accept(self) { let _ = self.0.accept.set(true); }
}

impl Drop for PreparedLaunch {
    fn drop(&mut self) { let _ = self.0.accept.set(false); }
}

impl LaunchGate {
    pub(super) fn fail(&self, error: String) { let _ = self.failed.set(error); }
}

struct Bridge {
    child: Child,
    directory: PathBuf,
    handoff: Option<Arc<LaunchGate>>,
}

enum BridgeStatus {
    Running(Option<ExitStatus>),
    Holding,
    Closed(Result<(), String>),
}

impl Bridge {
    fn poll(&mut self) -> Result<BridgeStatus, String> {
        let status = self.child.try_wait().map_err(|error| {
            let message = format!("无法查询 Blender 进程（{error}）");
            if let Some(gate) = &self.handoff { gate.fail(message.clone()); }
            message
        })?;
        let Some(gate) = &self.handoff else { return Ok(BridgeStatus::Running(status)); };
        if status.is_some() {
            if gate.accept.get() != Some(&false) && gate.failed.get().is_none() {
                let log = log_tail(&self.directory);
                gate.fail(if log.is_empty() { "Blender 在草稿交接完成前已退出".into() } else { log });
            }
            return Ok(BridgeStatus::Closed(gate.failed.get().cloned().map_or(Ok(()), Err)));
        }
        if gate.failed.get().is_some() || gate.accept.get() == Some(&false) {
            // EOF 会结束仍在导入或等候交接的专属进程；后续轮询确认退出后才释放文件租约。
            drop(self.child.stdin.take());
        } else if gate.accept.get() == Some(&true) {
            let result = self.child.stdin.take().ok_or_else(|| "缺少 Blender 交接管道".to_owned())
                .and_then(|mut input| input.write_all(b"1").map_err(|error| format!("无法交接 Blender 工作副本（{error}）")));
            match result {
                Ok(()) => { self.handoff = None; return Ok(BridgeStatus::Running(None)); }
                Err(error) => gate.fail(error),
            }
        } else if gate.ready.get().is_none() {
            match read_receipt(&self.directory) {
                Ok(receipt) if parse_receipt(&receipt).is_ok_and(|r| r.revision == 0 && r.state == "ready" && !r.baseline.is_empty()) => {
                    let _ = gate.ready.set(());
                }
                Ok(_) => gate.fail("Blender 工作副本的初始回执无效".into()),
                Err(error) if error.kind() == io::ErrorKind::NotFound => {}
                Err(error) => gate.fail(format!("无法读取 Blender 工作副本回执（{error}）")),
            }
        }
        Ok(BridgeStatus::Holding)
    }
}

pub(super) enum Export {
    Idle,
    Writing,
    Ready(MeshExport),
}

pub(super) struct MeshExport {
    pub(super) relative: String,
    digest: String,
    bytes: Vec<u8>,
}

pub(super) struct PublishedMesh {
    pub(super) relative: String,
    digest: String,
}

#[derive(Clone, Default)]
pub(super) enum SourceVersion {
    #[default]
    Current,
    Stamp(FileEntryStamp),
    Hash(String),
    // 认领编辑器真实回执。摘要在 IO 任务计算，大小随模型变化的操作不进入输入帧。
    Saved(Arc<[u8]>),
}

impl SourceVersion {
    fn digest(&self, path: &Path) -> Result<String, String> {
        let actual = file_hash(path)?;
        match self {
            Self::Hash(expected) if &actual != expected => return Err(changed(path)),
            Self::Saved(bytes) if actual != bytes_hash(bytes) => return Err(changed(path)),
            Self::Stamp(stamp) => { checked_file(path, *stamp)?; }
            _ => {}
        }
        Ok(actual)
    }
}

impl BlenderProcess {
    pub fn start(
        root: PathBuf,
        folder: String,
        record: &ScenePlacementRecord,
        source_version: &SourceVersion,
        saved_executable: Option<&Path>,
        handoff: Option<Arc<LaunchGate>>,
    ) -> Result<Self, String> {
        let executable = blender_executable(saved_executable)?;
        let root = root.canonicalize().map_err(|error| error.to_string())?;
        safe_content_path(&root, &folder)?;

        let directory = create_session_directory()?;
        let launch = input_glb(&root, &directory, record).and_then(|input| {
            // 外链引用须将同一版本交给真实导入器；内置种子的私有输入不会换代。
            let expected = if record.asset_target.is_builtin() { None } else { Some(source_version.digest(&input)?) };
            launch_bridge(&executable, &directory, &input, &[], expected.as_deref(), handoff)
        });
        match launch {
            Ok(bridge) => Ok(Self { bridge, root, folder, revision: 0, digest: String::new() }),
            Err(error) => {
                cleanup_directory(&directory);
                Err(error)
            }
        }
    }

    pub fn poll(&mut self) -> (bool, Result<Export, String>) {
        let status = match self.bridge.poll() {
            Ok(BridgeStatus::Running(status)) => status,
            Ok(BridgeStatus::Holding) => return (false, Ok(Export::Writing)),
            Ok(BridgeStatus::Closed(result)) => return (true, result.map(|()| Export::Idle)),
            Err(error) => return (false, Err(error)),
        };
        let exited = status.is_some();
        let result = self.read_result(exited).and_then(|result| {
            if matches!(result, Export::Ready(_)) || status.is_none_or(|status| status.success()) {
                return Ok(result);
            }
            let log = log_tail(self.directory());
            Err(if log.is_empty() { "Blender 异常退出".into() } else { log })
        });
        (exited, result)
    }

    pub fn directory(&self) -> &Path {
        &self.bridge.directory
    }

    pub fn cleanup(self) {
        cleanup_directory(self.directory());
    }

    pub(super) fn publish(&self, result: MeshExport) -> Result<PublishedMesh, String> {
        let destination = safe_content_path(&self.root, &result.relative)?;
        let tag = self.directory().file_name().ok_or("Blender 会话目录名称无效")?.to_string_lossy();
        // 主线程先将新路径纳入当前 Blender 许可。发布和 Bevy 回填都持有同一租约。
        publish_model(&destination, &tag, &result.digest, &result.bytes)?;
        Ok(PublishedMesh { relative: result.relative, digest: result.digest })
    }

    pub(super) fn adopted(&mut self, result: PublishedMesh) {
        // 下一次相同导出只有在当前字节已经回填之后才可跳过。
        self.digest = result.digest;
    }

    fn read_result(&mut self, exited: bool) -> Result<Export, String> {
        let receipt = match read_receipt(self.directory()) {
            Ok(receipt) => receipt,
            Err(error) if error.kind() == io::ErrorKind::NotFound && !exited => return Ok(Export::Idle),
            Err(error) if error.kind() == io::ErrorKind::NotFound => {
                let log = log_tail(self.directory());
                return Err(if log.is_empty() { "Blender 尚未创建工作模型".into() } else { log });
            }
            Err(error) => return Err(error.to_string()),
        };
        let Receipt { revision, state, baseline, detail } = parse_receipt(&receipt)?;
        if self.digest.is_empty() {
            self.digest = baseline.to_owned();
        }
        if state == "writing" {
            return if exited { Err("Blender 在导出期间退出".into()) } else { Ok(Export::Writing) };
        }
        if state == "error" && (revision > self.revision || exited) {
            self.revision = revision;
            return Err(detail.unwrap_or("Blender 导出失败").to_owned());
        }
        if revision <= self.revision {
            return Ok(Export::Idle);
        }
        if state != "ready" {
            return Err("Blender 保存回执状态无效".into());
        }

        let mut bytes = Vec::new();
        let path = self.directory().join(RESULT);
        let read = open_glb(&path, GLB_FORMAT_MAX_BYTES).and_then(|file| {
            file.take(GLB_FORMAT_MAX_BYTES + 1).read_to_end(&mut bytes).map_err(|error| error.to_string())
        });
        // 两次回执锁定一次完整替换。新保存的半成品也可能导致读取失败，先检查是否已经换代。
        if read_receipt(self.directory()).map_err(|error| error.to_string())? != receipt {
            return if exited {
                Err("读取 Blender GLB 时保存回执已换代".into())
            } else {
                Ok(Export::Writing)
            };
        }
        read?;
        if bytes.len() as u64 > GLB_FORMAT_MAX_BYTES || !bytes.starts_with(b"glTF") {
            return Err("Blender 回传文件超出 GLB 格式长度范围或缺少 GLB 文件头".into());
        }
        let digest = bytes_hash(&bytes);
        if digest == self.digest {
            self.revision = revision;
            return Ok(Export::Idle);
        }
        self.revision = revision;
        let relative = format!("{}/models/blender-{digest}.glb", self.folder);
        Ok(Export::Ready(MeshExport { relative, digest, bytes }))
    }
}

pub(super) struct MainSceneProcess {
    bridge: Bridge,
    source: PathBuf,
    initial: String,
    file_window: bool,
}

pub(super) enum DirectPoll {
    Idle,
    Pending,
    Exited(Result<Option<String>, String>),
}

impl MainSceneProcess {
    pub fn start_file(source: &Path, version: &SourceVersion, saved_executable: Option<&Path>, handoff: Option<Arc<LaunchGate>>) -> Result<Self, String> {
        let executable = blender_executable(saved_executable)?;
        let source = source.canonicalize().map_err(|error| format!("无法打开 GLB（{error}）"))?;
        open_glb(&source, GLB_FORMAT_MAX_BYTES)?;
        let initial = version.digest(&source)?;
        // 从磁盘 GLB 导入，不读取可能已经过时的同名 Blend，也不在打开时覆盖任何资产。
        Self::launch(&executable, source, initial, None, handoff)
    }

    pub fn start(
        root: &Path,
        scene_id: &str,
        relative: &str,
        version: &SourceVersion,
        saved_executable: Option<&Path>,
        handoff: Option<Arc<LaunchGate>>,
    ) -> Result<Self, String> {
        let executable = blender_executable(saved_executable)?;
        let source = safe_content_path(root, relative)?;
        open_glb(&source, GLB_FORMAT_MAX_BYTES)?;
        let expected = version.digest(&source)?;
        Self::launch(&executable, source, expected, Some(scene_id), handoff)
    }

    fn launch(executable: &Path, source: PathBuf, initial: String, scene_id: Option<&str>, handoff: Option<Arc<LaunchGate>>) -> Result<Self, String> {
        let directory = create_session_directory()?;
        // 会话启动只交接正式 GLB 的路径与版本。之后的 Blender 保存仍会核对源版本。
        let file_window = scene_id.is_none();
        let mut args = vec![if file_window { "asset_file" } else { "main_scene" }];
        args.extend(scene_id);
        args.push(&initial);
        match launch_bridge(executable, &directory, &source, &args, None, handoff) {
            Ok(bridge) => Ok(Self { bridge, source, initial, file_window }),
            Err(error) => {
                cleanup_directory(&directory);
                Err(error)
            }
        }
    }

    pub(super) fn poll(&mut self, closing: bool) -> Result<DirectPoll, String> {
        match self.bridge.poll()? {
            BridgeStatus::Holding => return Ok(DirectPoll::Pending),
            BridgeStatus::Closed(result) => return Ok(DirectPoll::Exited(result.map(|()| None))),
            BridgeStatus::Running(Some(status)) => return Ok(DirectPoll::Exited(self.final_export(status))),
            BridgeStatus::Running(None) => {}
        }
        // 工程关闭仍允许空闲会话继续打开。原地保存一旦发生，就等待最后回执和刷新。
        if closing && read_receipt(self.directory()).is_ok_and(|receipt| receipt.lines().take(2).eq(["0", "ready"])) {
            return Ok(DirectPoll::Idle);
        }
        Ok(DirectPoll::Pending)
    }

    fn final_export(&self, status: ExitStatus) -> Result<Option<String>, String> {
        let receipt = read_receipt(self.directory()).map_err(|error| {
            if error.kind() == io::ErrorKind::NotFound { self.failure() } else { error.to_string() }
        })?;
        let Receipt { revision, state, baseline: initial, detail } = parse_receipt(&receipt)?;
        if initial != self.initial { return Err("Blender 保存回执与打开的版本不一致".into()); }
        let expected = match state {
            "ready" if revision == 0 => initial,
            "ready" => detail.ok_or("Blender 保存回执缺少出件摘要")?,
            "error" => return Err(detail.unwrap_or("Blender 导出失败").into()),
            "writing" => return Err("Blender 在导出期间退出".into()),
            _ => return Err("Blender 保存回执状态无效".into()),
        };
        check_digest(&self.source, expected)?;
        if expected != initial { return Ok(Some(expected.to_owned())); }
        if !status.success() { return Err(self.failure()); }
        Ok(None)
    }

    pub fn directory(&self) -> &Path {
        &self.bridge.directory
    }

    pub fn failure(&self) -> String {
        let log = log_tail(self.directory());
        if log.is_empty() { "Blender 异常退出".into() } else { log }
    }

    pub fn cleanup(self) {
        if self.file_window { cleanup_file_directory(self.directory()); }
        else { cleanup_directory(self.directory()); }
    }

    #[cfg(feature = "validation")]
    pub(super) fn stop_validation_file(mut self) -> Result<u32, String> {
        // 只终止该会话持有的子进程；验收夹具与用户已有 Blender 无关。
        let id = self.bridge.child.id();
        self.bridge.child.kill().map_err(|error| format!("无法结束验收 Blender 子进程 {id}：{error}"))?;
        self.bridge.child.wait().map_err(|error| format!("无法回收验收 Blender 子进程 {id}：{error}"))?;
        self.cleanup();
        Ok(id)
    }
}

fn checked_file(source: &Path, stamp: FileEntryStamp) -> Result<PathBuf, String> {
    let source = source.canonicalize().map_err(|error| format!("无法打开 GLB（{error}）"))?;
    let file = open_glb(&source, GLB_FORMAT_MAX_BYTES)?;
    if !stamp.matches(&file.metadata().map_err(|error| error.to_string())?) {
        return Err("文件已改变，请刷新后重新选择 GLB".into());
    }
    Ok(source)
}

fn check_digest(path: &Path, expected: &str) -> Result<(), String> {
    if file_hash(path)? == expected { return Ok(()); }
    Err(changed(path))
}

fn changed(path: &Path) -> String {
    format!("GLB 已被其他程序修改，请重新打开：{}", path.display())
}

fn cleanup_file_directory(directory: &Path) {
    // 文件导入会话不拥有任何 Blend 或 GLB；作者可以主动另存到会话目录。
    for name in ["bridge.py", EXPORTER_FILENAME, VERSION, ".save.version.tmp", "stdout.log", "stderr.log"]
        .into_iter().chain(BRIDGE_MODULES.iter().map(|(name, _)| *name))
    {
        let _ = fs::remove_file(directory.join(name));
    }
    let _ = fs::remove_dir(directory);
}

fn blender_executable(saved_executable: Option<&Path>) -> Result<PathBuf, String> {
    super::super::find_blender_executable(saved_executable)?
        .canonicalize().map_err(|error| error.to_string())
}

fn create_session_directory() -> Result<PathBuf, String> {
    // 旧点面往返会话另属 v1。新进程只创建、清理自己独占的目录。
    let cache = std::env::temp_dir().join("feathrise/blender-glb-v2");
    fs::create_dir_all(&cache).map_err(|error| error.to_string())?;
    let time = SystemTime::now().duration_since(UNIX_EPOCH).map_err(|error| error.to_string())?;
    let directory = cache.join(format!("session-{}-{}", std::process::id(), time.as_nanos()));
    fs::create_dir(&directory).map_err(|error| error.to_string())?;
    Ok(directory)
}

fn launch_bridge(
    executable: &Path, directory: &Path, input: &Path, extra: &[&str], placement_digest: Option<&str>, handoff: Option<Arc<LaunchGate>>,
) -> Result<Bridge, String> {
    let (script, exporter) = prepare_bridge(directory)?;
    let mut command = Command::new(executable);
    // 正常 Blender 启动读取用户偏好，脚本只替换本进程里的场景。
    command.args(["--disable-autoexec", "--python-exit-code", "1", "--python"])
        .arg(script).arg("--").arg(directory).arg(input).arg(exporter).args(extra)
        .current_dir(if extra.first() == Some(&"asset_file") { input.parent().unwrap_or(directory) } else { directory })
        .env("PYTHONDONTWRITEBYTECODE", "1")
        .env("PYTHONIOENCODING", "utf-8")
        .stdout(File::create(directory.join("stdout.log")).map_err(|error| error.to_string())?)
        .stderr(File::create(directory.join("stderr.log")).map_err(|error| error.to_string())?);
    if handoff.is_some() {
        command.env("FEATHRISE_BLENDER_AUTHOR_HANDOFF", "1").stdin(Stdio::piped());
    } else {
        command.env_remove("FEATHRISE_BLENDER_AUTHOR_HANDOFF").stdin(Stdio::null());
    }
    if let Some(digest) = placement_digest { command.env("FEATHRISE_BLENDER_PLACEMENT_SHA256", digest); }
    else { command.env_remove("FEATHRISE_BLENDER_PLACEMENT_SHA256"); }
    let child = command.spawn().map_err(|error| format!("无法启动 Blender（{error}）"))?;
    Ok(Bridge { child, directory: directory.to_owned(), handoff })
}

fn prepare_bridge(directory: &Path) -> Result<(PathBuf, PathBuf), String> {
    let exporter = blender_export::prepare(directory, std::env::var_os("FEATHRISE_BLENDER_TOOLS_DIR"))?;
    let script = directory.join("bridge.py");
    fs::write(&script, BRIDGE).map_err(|error| error.to_string())?;
    for &(name, module) in BRIDGE_MODULES {
        fs::write(directory.join(name), module).map_err(|error| error.to_string())?;
    }
    Ok((script, exporter))
}

fn input_glb(root: &Path, directory: &Path, record: &ScenePlacementRecord) -> Result<PathBuf, String> {
    if record.asset_target.is_builtin() {
        // 现有场景 GLB 写入器烘焙作者网格和材质。实例摆放由当前场景保留。
        let local = ScenePlacementRecord {
            translation: [0.0; 3],
            yaw_degrees: 0.0,
            scale: [1.0; 3],
            ..record.clone()
        };
        let scene = ScenePlacementsAsset { placements: vec![local], ..Default::default() };
        let bytes = write_scene_placements_glb(&scene, "input.glb", None)?;
        let input = directory.join("input.glb");
        fs::write(&input, bytes).map_err(|error| error.to_string())?;
        return Ok(input);
    }
    if !record.asset_target.is_scene0()
        || !Path::new(&record.asset_path).extension().is_some_and(|value| value.eq_ignore_ascii_case("glb"))
    {
        return Err("在 Blender 编辑需要内置网格或完整 GLB 模型".into());
    }
    let path = safe_content_path(root, &record.asset_path)?;
    open_glb(&path, GLB_FORMAT_MAX_BYTES)?;
    Ok(path)
}

fn read_receipt(directory: &Path) -> io::Result<String> {
    let mut text = String::new();
    File::open(directory.join(VERSION))?.take(4096).read_to_string(&mut text)?;
    Ok(text)
}

struct Receipt<'a> {
    revision: u64,
    state: &'a str,
    baseline: &'a str,
    detail: Option<&'a str>,
}

fn parse_receipt(receipt: &str) -> Result<Receipt<'_>, String> {
    let mut lines = receipt.lines();
    Ok(Receipt {
        revision: lines.next().and_then(|value| value.parse().ok()).ok_or("Blender 保存版本无效")?,
        state: lines.next().ok_or("Blender 保存回执不完整")?,
        baseline: lines.next().ok_or("Blender 保存回执缺少初始摘要")?,
        detail: lines.next(),
    })
}

fn publish_model(path: &Path, tag: &str, digest: &str, bytes: &[u8]) -> Result<(), String> {
    let same_content = || -> Result<(), String> {
        let metadata = ordinary(path)?;
        if metadata.is_file() && metadata.len() == bytes.len() as u64 && file_hash(path)? == digest {
            return Ok(());
        }
        Err(format!("Blender 生成路径已被不同内容占用：{}", path.display()))
    };
    match fs::symlink_metadata(path) {
        Ok(_) => return same_content(),
        Err(error) if error.kind() == io::ErrorKind::NotFound => {}
        Err(error) => return Err(error.to_string()),
    }
    let parent = path.parent().ok_or("Blender 模型路径缺少父目录")?;
    fs::create_dir_all(parent).map_err(|error| error.to_string())?;
    let staged = parent.join(format!(".blender-{tag}.tmp"));
    let mut file = OpenOptions::new().write(true).create_new(true).open(&staged)
        .map_err(|error| error.to_string())?;
    let written = file.write_all(bytes).and_then(|()| file.sync_all());
    drop(file);
    // 同目录硬链接沿用不可变体积载体的发布方式，保证即使另一个作者并发生成也不替换目标。
    let result = written.and_then(|()| fs::hard_link(&staged, path));
    let _ = fs::remove_file(&staged);
    match result {
        Ok(()) => Ok(()),
        Err(error) if error.kind() == io::ErrorKind::AlreadyExists => same_content(),
        Err(error) => Err(format!("无法发布 Blender 模型（{error}）")),
    }
}

fn log_tail(directory: &Path) -> String {
    let mut message = Vec::new();
    if let Ok(mut file) = File::open(directory.join("stderr.log")) {
        let length = file.metadata().map_or(0, |metadata| metadata.len());
        let _ = file.seek(SeekFrom::Start(length.saturating_sub(1024)));
        let _ = file.take(1024).read_to_end(&mut message);
    }
    String::from_utf8_lossy(&message).trim().to_owned()
}

fn cleanup_directory(directory: &Path) {
    if !ordinary(directory).is_ok_and(|metadata| metadata.is_dir()) {
        return;
    }
    let Ok(entries) = fs::read_dir(directory) else { return; };
    for entry in entries.flatten() {
        let file_name = entry.file_name();
        let name = file_name.to_string_lossy();
        let backup = name.strip_prefix("model.blend")
            .is_some_and(|suffix| !suffix.is_empty() && suffix.bytes().all(|byte| byte.is_ascii_digit()));
        let exporter_stage = name.strip_prefix(".model.").and_then(|value| value.strip_suffix(".exporting.glb"))
            .is_some_and(|pid| !pid.is_empty() && pid.bytes().all(|byte| byte.is_ascii_digit()));
        if backup || exporter_stage || BRIDGE_MODULES.iter().any(|(file, _)| *file == &*name)
            || matches!(name.as_ref(), "model.blend" | RESULT | "input.glb"
            | "bridge.py" | EXPORTER_FILENAME | VERSION | ".save.version.tmp" | "stdout.log" | "stderr.log" | "quit.blend")
        {
            let _ = fs::remove_file(entry.path());
        }
    }
    // Blender 中主动另存的其他文件不属于自动清理范围。
    let _ = fs::remove_dir(directory);
}

#[cfg(test)]
mod file_tests {
    use super::*;
    use feathrise_editor_project_browser_model::file_operations::FileEntryStamp;

    // 后台 Blender 打开 SDK 真实主场景，修改其中一个立方体。两端都读回，不能仅检查 Python 自己生成的摘要。
    #[test]
    #[ignore = "需要 FEATHRISE_VALIDATION_REAL_BLENDER 指向本机 Blender"]
    fn blender_polygon_main_scene_roundtrip() {
        use feathrise_editor_animation_model::data::{GlbParent, GlbStructure};
        use feathrise_scene_content::{SceneId, read_scene_placements};
        use std::sync::atomic::AtomicBool;
        let executable = std::env::var_os("FEATHRISE_VALIDATION_REAL_BLENDER").expect("指定隔离验收用 Blender");
        let directory = create_session_directory().unwrap();
        let (bridge, exporter) = prepare_bridge(&directory).unwrap();
        let source = directory.join("scene.glb");
        let mut draft = ScenePlacementsAsset {
            scene_id: SceneId::parse("SCENE-polygon").unwrap(), ..Default::default()
        };
        for (id, size) in [("edit", 2000), ("other", 3100)] {
            draft.placements.push(serde_json::from_value(serde_json::json!({
                "id":id, "translation":[0,0,0], "yaw_degrees":0, "scale":[1,1,1],
                "asset_target":{"kind":"cuboid","size_mm":[size,2000,2000],
                    "color_srgb":[164,132,88],"roughness_milli":850,"collision":true}
            })).unwrap());
        }
        let bytes = write_scene_placements_glb(&draft, "scene.glb", None).unwrap();
        fs::write(&source, &bytes).unwrap();
        let probe = r#"import bpy
objects = {o.get("feathrise_id"): o for o in bpy.context.scene.objects if o.type == "MESH"}
assert set(objects) == {"edit", "other"}
for obj in objects.values():
    assert (len(obj.data.vertices), len(obj.data.edges), len(obj.data.polygons)) == (8, 12, 6)
mesh = objects["edit"].data
mesh.vertices[0].co.x -= 0.125
mesh.edges[0].use_seam = True
mesh.update()
assert "FINISHED" in bpy.ops.wm.save_mainfile()
"#;
        let output = Command::new(executable)
            .env("BLENDER_USER_RESOURCES", directory.join("blender-user"))
            .env("PYTHONIOENCODING", "utf-8")
            .args(["--background", "--factory-startup", "--disable-autoexec", "--python-exit-code", "1", "--python"])
            .arg(bridge).args(["--python-expr", probe, "--"]).arg(&directory).arg(&source).arg(&exporter)
            .args(["main_scene", draft.scene_id.as_str()]).arg(bytes_hash(&bytes)).output().unwrap();
        let received = read_receipt(&directory).unwrap_or_default();
        assert!(output.status.success() && received.lines().take(2).eq(["1", "ready"]), "{directory:?}\n{received}\n{}\n{}",
            String::from_utf8_lossy(&output.stdout), String::from_utf8_lossy(&output.stderr));
        let bytes = fs::read(source).unwrap();
        let records = read_scene_placements(&bytes, "scene.glb").unwrap().placements;
        let target = |id: &str| &records.iter().find(|r| r.id == id).unwrap().asset_target;
        assert_eq!(target("other"), &draft.placements[1].asset_target);
        assert!(!target("edit").is_builtin_mesh());
        let doc = GlbStructure::from_bytes(&bytes).unwrap();
        let nodes = doc.children(GlbParent::Scene(0)).unwrap();
        assert_eq!(nodes.iter().filter(|node| node.mesh.is_some()).count(), 2);
        let mut moved = false;
        for node in nodes.into_iter().filter(|node| node.mesh.is_some()) {
            let part = doc.primitive_geometry(node.index, 0).unwrap();
            let changed = part.0.iter().any(|point| (point.x + 0.125).abs() == 1.0);
            moved |= changed;
            let topology = doc.mesh_editing_data(node.mesh.unwrap(), &[part], &AtomicBool::new(false)).unwrap();
            assert!(!topology.stale && topology.faces.len() == 6);
            assert!(topology.faces.iter().all(|f| f.boundary.len() == 4));
            // Blender 只标一条共用边，GLB 须在相邻两面的实际三角角上分别记录，另一对象保持无缝。
            assert_eq!(topology.seams.len(), if changed { 2 } else { 0 });
            assert_eq!(topology.seams, doc.uv_seams(node.index).unwrap());
        }
        assert!(moved, "被修改的顶点应保留 Blender 中的坐标");
        // 目录由本次测试创建，可能同时有 Blender 自动备份和本次隔离偏好。
        fs::remove_dir_all(directory).unwrap();
    }

    #[test]
    fn file_launch_checks_frozen_identity_and_preserves_author_saves() {
        let directory = create_session_directory().unwrap();
        let glb = directory.join("model.glb");
        let blend = directory.join("model.blend");
        let bridge = directory.join("bridge.py");
        fs::write(&glb, [0u8; 32]).unwrap();
        fs::write(&blend, b"author blend").unwrap();
        fs::write(&bridge, b"owned bridge").unwrap();
        let stamp = FileEntryStamp::from_metadata(Some(&fs::metadata(&glb).unwrap()));
        assert_eq!(checked_file(&glb, stamp).unwrap(), glb.canonicalize().unwrap());
        fs::write(&glb, [0u8; 64]).unwrap();
        assert!(checked_file(&glb, stamp).unwrap_err().contains("文件已改变"));
        cleanup_file_directory(&directory);
        assert_eq!(fs::read(&blend).unwrap(), b"author blend");
        assert_eq!(fs::metadata(&glb).unwrap().len(), 64);
        assert!(!bridge.exists());
        fs::remove_file(glb).unwrap();
        fs::remove_file(blend).unwrap();
        fs::remove_dir(directory).unwrap();
    }
}
