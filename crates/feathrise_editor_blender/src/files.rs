//! Blender 进程的收件与发布。标准 GLB 是唯一模型数据，所有文件操作都在 IO 任务中执行。

use bevy::tasks::{IoTaskPool, Task};
#[path = "author_mesh.rs"]
mod author_mesh;
use feathrise_editor_file_access::blender::{Finished, DirectBridge, DirectPoll, Export, LaunchGate, MeshExport, PlacementBridge, PublishedMesh, SourceVersion};
use feathrise_editor_assets::{
    blender_export::{self, EXPORTER_FILENAME},
    glb_metadata::{open_glb, ordinary},
};
use feathrise_editor_project_browser_model::file_operations::FileEntryStamp;
use feathrise_scene_content::{
    ScenePlacementRecord,
    authoring_io::{bytes_hash, file_hash, safe_content_path},
};
use std::{
    fs::{self, File, OpenOptions},
    io::{self, Read, Seek, SeekFrom, Write},
    path::{Path, PathBuf},
    process::{Child, Command, ExitStatus, Stdio},
    sync::Arc,
    time::{SystemTime, UNIX_EPOCH},
};

const BRIDGE: &str = include_str!("网格编辑会话.py");
const BRIDGE_MODULES: &[(&str, &str)] = &[
    ("glb_fields.json", feathrise_editor_assets::glb_metadata::GLB_FIELDS_JSON),
    ("附加字段往返.py", include_str!("附加字段往返.py")),
    ("作者网格往返.py", include_str!("作者网格往返.py")),
    ("面角来源.py", include_str!("面角来源.py")),
    ("作者权重往返.py", include_str!("作者权重往返.py")),
    ("作者骨架往返.py", include_str!("作者骨架往返.py")),
    ("原件保护.py", include_str!("原件保护.py")),
    ("多边面往返.py", include_str!("多边面往返.py")),
    ("骨架动作往返.py", include_str!("骨架动作往返.py")),
];
const VERSION: &str = "save.version";
const INTERRUPTED: &str = ".save.interrupted";
const RECOVERY: &str = "中断恢复.txt";
const RESULT: &str = "model.glb";
const GLB_FORMAT_MAX_BYTES: u64 = u32::MAX as u64; // GLB 文件头以 32 位无符号整数记录文件总长度。

pub(super) struct BlenderProcess {
    bridge: Bridge,
    root: PathBuf,
    folder: String,
    revision: u64,
    digest: String,
}

struct Bridge {
    child: Child,
    directory: PathBuf,
    handoff: Option<Arc<LaunchGate>>,
    author: author_mesh::Exchange,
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
        // 只在现有 IO 轮询中处理。外链摆放在初始交接前也会走一次实际导出。
        if status.is_none() && self.directory.join(author_mesh::REQUEST).exists() {
            self.author.respond(&self.directory, &mut self.child)?;
        }
        let Some(gate) = &self.handoff else { return Ok(BridgeStatus::Running(status)); };
        if status.is_some() {
            if gate.choice() != Some(false) && gate.failed().is_none() {
                let log = log_tail(&self.directory);
                gate.fail(if log.is_empty() { "Blender 在草稿交接完成前已退出".into() } else { log });
            }
            return Ok(BridgeStatus::Closed(gate.failed().cloned().map_or(Ok(()), Err)));
        }
        if gate.failed().is_some() || gate.choice() == Some(false) {
            // EOF 会结束仍在导入或等候交接的专属进程；后续轮询确认退出后才释放文件租约。
            drop(self.child.stdin.take());
        } else if gate.choice() == Some(true) {
            let result = self.child.stdin.as_mut().ok_or_else(|| "缺少 Blender 交接管道".to_owned())
                .and_then(|input| input.write_all(b"1").map_err(|error| format!("无法交接 Blender 工作副本（{error}）")));
            match result {
                Ok(()) => { self.handoff = None; return Ok(BridgeStatus::Running(None)); }
                Err(error) => gate.fail(error),
            }
        } else if !gate.ready() {
            match read_receipt(&self.directory) {
                Ok(receipt) if parse_receipt(&receipt).is_ok_and(|r| r.revision == 0 && r.state == "ready" && !r.baseline.is_empty()) => {
                    gate.imported();
                }
                Ok(_) => gate.fail("Blender 工作副本的初始回执无效".into()),
                Err(error) if error.kind() == io::ErrorKind::NotFound => {}
                Err(error) => gate.fail(format!("无法读取 Blender 工作副本回执（{error}）")),
            }
        }
        Ok(BridgeStatus::Holding)
    }
}

fn source_digest(version: &SourceVersion, path: &Path) -> Result<String, String> {
    let actual = file_hash(path)?;
    match version {
        SourceVersion::Hash(expected) | SourceVersion::StampedHash(_, expected)
            if &actual != expected => return Err(changed(path)),
        SourceVersion::Saved(bytes) if actual != bytes_hash(bytes) => return Err(changed(path)),
        SourceVersion::Stamp(stamp) | SourceVersion::StampedHash(stamp, _) => { checked_file(path, *stamp)?; }
        _ => {}
    }
    Ok(actual)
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
        let launch = input_glb(&root, record).and_then(|input| {
            let expected = source_digest(source_version, &input)?;
            launch_bridge(&executable, &directory, &input, &[], Some(&expected), handoff)
        });
        match launch {
            Ok(bridge) => Ok(Self { bridge, root, folder, revision: 0, digest: String::new() }),
            Err(error) => {
                cleanup_directory(&directory);
                Err(error)
            }
        }
    }
}

impl BlenderProcess {
    fn poll(&mut self) -> (bool, Result<Export, String>) {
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

    fn publish_model(&self, result: MeshExport) -> Result<PublishedMesh, String> {
        let destination = safe_content_path(&self.root, &result.relative)?;
        let tag = self.directory().file_name().ok_or("Blender 会话目录名称无效")?.to_string_lossy();
        // 主线程先将新路径纳入当前 Blender 许可。发布和 Bevy 回填都持有同一租约。
        publish_model(&destination, &tag, &result.digest, &result.bytes)?;
        Ok(PublishedMesh { relative: result.relative, digest: result.digest })
    }

}

impl PlacementBridge for BlenderProcess {
    fn probe(mut self: Box<Self>, ticket: Option<u64>) -> Task<Finished> {
        IoTaskPool::get().spawn(async move {
            let (ended, result) = self.poll();
            Finished::MeshPolled(self, ended, result, ticket)
        })
    }

    fn publish(self: Box<Self>, result: MeshExport, ended: bool) -> Task<Finished> {
        IoTaskPool::get().spawn(async move {
            let result = self.publish_model(result);
            Finished::MeshPublished(self, ended, result)
        })
    }

    fn cleanup(self: Box<Self>) -> Task<Finished> {
        IoTaskPool::get().spawn(async move {
            cleanup_directory(self.directory());
            Finished::Cleaned
        })
    }

    fn directory(&self) -> &Path {
        &self.bridge.directory
    }

    fn adopted(&mut self, result: PublishedMesh) {
        // 下一次相同导出只有在当前字节已经回填之后才可跳过。
        self.digest = result.digest;
    }
}

impl BlenderProcess {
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
        if state == "writing" || state == "publishing" && !exited {
            return if exited { Err(interrupted(detail)) } else { Ok(Export::Writing) };
        }
        if state == "error" && (revision > self.revision || exited) {
            self.revision = revision;
            return Err(detail.unwrap_or("Blender 导出失败").to_owned());
        }
        if revision <= self.revision {
            return Ok(Export::Idle);
        }
        if !matches!(state, "ready" | "publishing") {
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
        read.map_err(|error| format!("无法读取本次 model.glb，请保留 model.blend 并核对最后一次保存（{error}）"))?;
        if bytes.len() as u64 > GLB_FORMAT_MAX_BYTES || !bytes.starts_with(b"glTF") {
            return Err("Blender 回传文件超出 GLB 格式长度范围或缺少 GLB 文件头".into());
        }
        let digest = bytes_hash(&bytes);
        // 可能在原子替换之前或之后被强退。只认这一次预写摘要，不沿用上一次的 model.glb。
        if detail != Some(digest.as_str()) {
            return Err("单件 GLB 与本次回执不符，已停止回填。请保留 model.blend 并核对最后一次保存".into());
        }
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
    reported_error: u64,
}

impl MainSceneProcess {
    pub fn start_file(source: &Path, version: &SourceVersion, saved_executable: Option<&Path>, handoff: Option<Arc<LaunchGate>>) -> Result<Self, String> {
        let executable = blender_executable(saved_executable)?;
        let source = source.canonicalize().map_err(|error| format!("无法打开 GLB（{error}）"))?;
        open_glb(&source, GLB_FORMAT_MAX_BYTES)?;
        let initial = source_digest(version, &source)?;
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
        let expected = source_digest(version, &source)?;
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
            Ok(bridge) => Ok(Self { bridge, source, initial, file_window, reported_error: 0 }),
            Err(error) => {
                cleanup_directory(&directory);
                Err(error)
            }
        }
    }

    fn final_export(&self, status: ExitStatus) -> Result<Option<String>, String> {
        let receipt = read_receipt(self.directory()).map_err(|error| {
            if error.kind() == io::ErrorKind::NotFound { self.failure() } else { error.to_string() }
        })?;
        if let Some(digest) = confirmed_export(&self.source, &self.initial, &receipt)? {
            return Ok(Some(digest));
        }
        if !status.success() { return Err(self.failure()); }
        Ok(None)
    }

    fn failure(&self) -> String {
        let log = log_tail(self.directory());
        let reason = if log.is_empty() { "Blender 异常退出" } else { &log };
        format!("{reason}。请保留工作副本并按中断恢复.txt 核对源 GLB")
    }
}

impl MainSceneProcess {
    fn poll(&mut self, closing: bool) -> Result<DirectPoll, String> {
        match self.bridge.poll()? {
            BridgeStatus::Holding => return Ok(DirectPoll::Pending),
            BridgeStatus::Closed(result) => return Ok(DirectPoll::Exited(result.map(|()| None))),
            BridgeStatus::Running(Some(status)) => return Ok(DirectPoll::Exited(self.final_export(status))),
            BridgeStatus::Running(None) => {}
        }
        // 工程关闭仍允许空闲会话继续打开。原地保存一旦发生，就等待最后回执和刷新。
        if let Ok(receipt) = read_receipt(self.directory())
            && let Ok(saved) = parse_receipt(&receipt)
        {
            if saved.state == "error" && saved.revision > self.reported_error {
                self.reported_error = saved.revision;
                return Err(saved.detail.unwrap_or("Blender 导出失败，请保留工作副本并再次保存").into());
            }
            if closing && saved.revision == 0 && saved.state == "ready" && saved.baseline == self.initial {
                return Ok(DirectPoll::Idle);
            }
        }
        Ok(DirectPoll::Pending)
    }

    fn cleanup_files(&self) {
        if self.file_window { cleanup_file_directory(self.directory()); }
        else { cleanup_directory(self.directory()); }
    }
}

impl DirectBridge for MainSceneProcess {
    fn probe(mut self: Box<Self>, ticket: Option<u64>) -> Task<Finished> {
        IoTaskPool::get().spawn(async move {
            let result = self.poll(ticket.is_some());
            Finished::DirectPolled(self, result, ticket)
        })
    }

    fn directory(&self) -> &Path {
        &self.bridge.directory
    }

    fn cleanup(self: Box<Self>) -> Task<Finished> {
        IoTaskPool::get().spawn(async move {
            self.cleanup_files();
            Finished::Cleaned
        })
    }

    #[cfg(feature = "validation")]
    fn stop_validation_file(mut self: Box<Self>) -> Result<u32, String> {
        // 只终止该会话持有的子进程；验收夹具与用户已有 Blender 无关。
        let id = self.bridge.child.id();
        self.bridge.child.kill().map_err(|error| format!("无法结束验收 Blender 子进程 {id}：{error}"))?;
        self.bridge.child.wait().map_err(|error| format!("无法回收验收 Blender 子进程 {id}：{error}"))?;
        self.cleanup_files();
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
    for name in ["bridge.py", EXPORTER_FILENAME, VERSION, RECOVERY, ".save.version.tmp", "stdout.log", "stderr.log"]
        .into_iter().chain(BRIDGE_MODULES.iter().map(|(name, _)| *name)).chain(author_mesh::FILES)
    {
        let _ = fs::remove_file(directory.join(name));
    }
    let _ = fs::remove_dir(directory);
}

fn blender_executable(saved_executable: Option<&Path>) -> Result<PathBuf, String> {
    feathrise_editor_file_access::find_blender_executable(saved_executable)?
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

/// 即使编辑器也被强退，作者仍能辨认本次打开的是哪一版。绝对路径仅存在于临时会话中。
fn recovery_note(directory: &Path, source: &Path, initial: &str, mode: Option<&str>) -> Result<(), String> {
    let scope = match mode {
        Some("asset_file") => "独立模型。工作副本在你选定的 .blend 路径。另存其他名称不会更新原件。",
        Some("main_scene") => "主场景。工作副本为 model.blend。保存目标是下方源 GLB。",
        _ => "外链单件。工作副本为 model.blend。回传文件是本目录的 model.glb。请另行核对场景引用是否已保存，切勿覆盖原模型。",
    };
    let note = format!("Feathrise 建模会话中断恢复\n{scope}\n源 GLB  {source}\n打开时的 SHA-256  {initial}\n
请先保留本目录、工作副本和现有 GLB。工作副本未保存成功时请勿关闭 Blender。
save.version 前两行记录保存序号和状态。序号 0 只代表导入完成。若存在 .save.interrupted，请勿采用旧回执。
非零序号的 ready 或 publishing 第四行是本次候选的 SHA-256，请与保存目标的实际摘要核对。
只有摘要一致才能确认目标包含该候选。writing、error、回执缺失或摘要不符时，请保留两份文件并检查错误信息。
原会话仍在且源文件没有冲突时，可解除文件占用、释放空间或修正编辑后在原窗口再次保存。
会话已结束或源版本冲突时，请从 Feathrise 重新打开核对过的 GLB，参考工作副本重做未回传修改。
旧 .blend 不能恢复会话身份。请勿直接在原件同名位置另存或导出，以免覆盖附加数据。\n",
        source = source.display(),
    );
    OpenOptions::new().write(true).create_new(true).open(directory.join(RECOVERY))
        .and_then(|mut file| file.write_all(note.as_bytes()).and_then(|()| file.sync_all()))
        .map_err(|e| format!("无法写入 Blender 会话恢复说明，请检查临时目录空间和权限（{e}）"))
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
    let digest = placement_digest.or_else(|| extra.last().copied()).ok_or("缺少 Blender 来源版本")?;
    recovery_note(directory, input, digest, extra.first().copied())?;
    command.env("FEATHRISE_BLENDER_AUTHOR_MESH", "1").stdin(Stdio::piped());
    if handoff.is_some() {
        command.env("FEATHRISE_BLENDER_AUTHOR_HANDOFF", "1");
    } else {
        command.env_remove("FEATHRISE_BLENDER_AUTHOR_HANDOFF");
    }
    if let Some(digest) = placement_digest { command.env("FEATHRISE_BLENDER_PLACEMENT_SHA256", digest); }
    else { command.env_remove("FEATHRISE_BLENDER_PLACEMENT_SHA256"); }
    let author = author_mesh::Exchange::new(input, digest);
    let child = command.spawn().map_err(|error| format!("无法启动 Blender（{error}）"))?;
    Ok(Bridge { child, directory: directory.to_owned(), handoff, author })
}

fn prepare_bridge(directory: &Path) -> Result<(PathBuf, PathBuf), String> {
    let exporter = blender_export::prepare(directory, std::env::var_os("FEATHRISE_BLENDER_TOOLS_DIR"))?;
    let script = directory.join("bridge.py");
    fs::write(&script, BRIDGE).map_err(|error| error.to_string())?;
    for &(name, module) in BRIDGE_MODULES {
        let path = directory.join(name);
        fs::write(&path, module).map_err(|error| error.to_string())?;
        if name == "原件保护.py" {
            // 用与 SDK 相同的 Bevy 转换生成精确查找表，避免跨语言 pow 的末位差异误认作者颜色。
            let channels: Vec<_> = (0..=255).map(|i| {
                f64::from(bevy::color::Color::srgb_u8(i, 0, 0).to_linear().red)
            }).collect();
            let mut file = OpenOptions::new().append(true).open(path).map_err(|error| error.to_string())?;
            writeln!(file, "\nSRGB = {{v: i for i, v in enumerate({channels:?})}}")
                .map_err(|error| error.to_string())?;
        }
    }
    Ok((script, exporter))
}

fn input_glb(root: &Path, record: &ScenePlacementRecord) -> Result<PathBuf, String> {
    if !record.asset_target.is_scene0()
        || !Path::new(&record.asset_path).extension().is_some_and(|value| value.eq_ignore_ascii_case("glb"))
    {
        return Err("单件编辑需要引用完整 GLB 模型".into());
    }
    let path = safe_content_path(root, &record.asset_path)?;
    open_glb(&path, GLB_FORMAT_MAX_BYTES)?;
    Ok(path)
}

fn read_receipt(directory: &Path) -> io::Result<String> {
    if directory.join(INTERRUPTED).try_exists()? {
        return Err(io::Error::other("保存回执写入失败，请检查空间、目录权限并保留工作副本重试"));
    }
    // 长中文错误和路径也须完整解码，避免截断 UTF-8 后只留下解析异常。
    fs::read_to_string(directory.join(VERSION))
}

fn interrupted(blend: Option<&str>) -> String {
    format!("Blender 保存中断，未确认 GLB 更新。请核对并保留工作副本 {}", blend.unwrap_or("model.blend"))
}

fn confirmed_export(source: &Path, opened: &str, receipt: &str) -> Result<Option<String>, String> {
    let Receipt { revision, state, baseline, detail } = parse_receipt(receipt)?;
    if baseline != opened { return Err("Blender 保存回执与打开的版本不一致".into()); }
    let expected = match state {
        "ready" if revision == 0 => baseline,
        "ready" | "publishing" if revision > 0 => detail.ok_or("Blender 保存回执缺少出件摘要")?,
        "error" => return Err(detail.unwrap_or("Blender 导出失败，请保留工作副本并重试").into()),
        "writing" => return Err(interrupted(detail)),
        _ => return Err("Blender 保存回执状态无效".into()),
    };
    // publishing 只在进程已退出时采用。回执落盘与 GLB 替换之间被强退，必须保留旧文件。
    if state == "publishing" && file_hash(source)? != expected {
        return Err("Blender 在发布期间退出，目标与本次候选不符。请保留工作副本并核对源 GLB".into());
    }
    if state == "ready" { check_digest(source, expected)?; }
    Ok((expected != opened).then(|| expected.to_owned()))
}

struct Receipt<'a> {
    revision: u64,
    state: &'a str,
    baseline: &'a str,
    detail: Option<&'a str>,
}

fn parse_receipt(receipt: &str) -> Result<Receipt<'_>, String> {
    let mut lines = receipt.lines();
    let saved = Receipt {
        revision: lines.next().and_then(|value| value.parse().ok()).ok_or("Blender 保存版本无效")?,
        state: lines.next().ok_or("Blender 保存回执不完整")?,
        baseline: lines.next().ok_or("Blender 保存回执缺少初始摘要")?,
        detail: lines.next(),
    };
    let digest = |value: &str| value.len() == 64 && value.bytes().all(|b| b.is_ascii_hexdigit());
    if !digest(saved.baseline) || (matches!(saved.state, "ready" | "publishing") && saved.revision > 0
        && !saved.detail.is_some_and(digest))
    {
        return Err("Blender 保存回执的摘要不完整，请保留工作副本并重新保存".into());
    }
    Ok(saved)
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
    // Blender 已保存作者编辑但回传被拒绝，清理桥接脚本时留下最后的工作副本供恢复。
    let ready = read_receipt(directory).is_ok_and(|receipt| {
        parse_receipt(&receipt).is_ok_and(|r| r.state == "ready")
    });
    // 连失败标记都无法写入时，晚于旧回执的工作副本仍须保留。
    let modified = |name: &str| fs::metadata(directory.join(name)).and_then(|m| m.modified()).ok();
    let keep_blend = !ready || modified("model.blend") > modified(VERSION);
    let keep_note = keep_blend && directory.join(RECOVERY).is_file()
        && ["model.blend", "model.blend1", "quit.blend"].iter().any(|name| directory.join(name).is_file());
    let Ok(entries) = fs::read_dir(directory) else { return; };
    for entry in entries.flatten() {
        let file_name = entry.file_name();
        let name = file_name.to_string_lossy();
        if keep_blend && name == "model.blend" { continue; }
        if keep_note && matches!(name.as_ref(), RECOVERY | VERSION | RESULT) { continue; }
        let backup = name.strip_prefix("model.blend")
            .is_some_and(|suffix| !suffix.is_empty() && suffix.bytes().all(|byte| byte.is_ascii_digit()));
        if keep_blend && (backup || name == "quit.blend") { continue; }
        let exporter_stage = name.strip_prefix(".model.").and_then(|value| value.strip_suffix(".exporting.glb"))
            .is_some_and(|pid| !pid.is_empty() && pid.bytes().all(|byte| byte.is_ascii_digit()));
        if backup || exporter_stage || author_mesh::FILES.contains(&name.as_ref())
            || BRIDGE_MODULES.iter().any(|(file, _)| *file == &*name)
            || matches!(name.as_ref(), "model.blend" | RESULT | RECOVERY | "input.glb"
            | "bridge.py" | EXPORTER_FILENAME | VERSION | ".save.version.tmp" | "stdout.log" | "stderr.log" | "quit.blend")
        {
            let _ = fs::remove_file(entry.path());
        }
    }
    // Blender 中主动另存的其他文件不属于自动清理范围。
    let _ = fs::remove_dir(directory);
}

#[cfg(test)]
#[path = "metadata_tests.rs"]
mod metadata_tests;

#[cfg(test)]
#[path = "recovery_tests.rs"]
mod recovery_tests;

#[cfg(test)]
#[path = "author_mesh_tests.rs"]
mod author_mesh_tests;

#[cfg(test)]
#[path = "author_weight_tests.rs"]
mod author_weight_tests;

#[cfg(test)]
mod file_tests {
    use super::*;
    use feathrise_scene_content::ScenePlacementsAsset;
    use feathrise_scene_glb::write_scene_placements_glb;
    use feathrise_editor_project_browser_model::file_operations::FileEntryStamp;

    // 后台 Blender 打开 SDK 真实主场景，修改其中一个立方体。两端都读回，不能仅检查 Python 自己生成的摘要。
    #[test]
    #[ignore = "需要 FEATHRISE_VALIDATION_REAL_BLENDER 指向本机 Blender"]
    fn blender_polygon_main_scene_roundtrip() {
        use feathrise_editor_animation_model::data::{GlbParent, GlbStructure};
        use feathrise_scene_content::SceneId;
        use feathrise_scene_glb::read_scene_placements;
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
                "editor":{"name":"同名立方体"},
                "asset_target":{"kind":"cuboid","size_mm":[size,2000,2000],
                    "color_srgb":[164,132,88],"roughness_milli":850,"collision":true}
            })).unwrap());
        }
        let bytes = write_scene_placements_glb(&draft, "scene.glb", None).unwrap();
        let bytes = feathrise_scene_glb::sync_scene_glb_names(&bytes, "SCENE-polygon", "同名摆放验收").unwrap().unwrap();
        fs::write(&source, &bytes).unwrap();
        let probe = r#"import bpy
objects = {o.get("feathrise_id"): o for o in bpy.context.scene.objects if o.type == "MESH"}
assert set(objects) == {"edit", "other"}
for obj in objects.values():
    assert (len(obj.data.vertices), len(obj.data.edges), len(obj.data.polygons)) == (8, 12, 6)
objects["other"].location.x = 3.5
assert "FINISHED" in bpy.ops.wm.save_mainfile()
mesh = objects["edit"].data
mesh.vertices[0].co.x -= 0.125
mesh.edges[0].use_seam = True
mesh.update()
assert "FINISHED" in bpy.ops.wm.save_mainfile()
"#;
        let run = |probe: &str, digest: String| Command::new(&executable)
            .env("BLENDER_USER_RESOURCES", directory.join("blender-user"))
            .env("PYTHONIOENCODING", "utf-8")
            .args(["--background", "--factory-startup", "--disable-autoexec", "--python-exit-code", "1", "--python"])
            .arg(&bridge).args(["--python-expr", probe, "--"]).arg(&directory).arg(&source).arg(&exporter)
            .args(["main_scene", draft.scene_id.as_str()]).arg(digest).output().unwrap();
        let original = GlbStructure::from_bytes(&bytes).unwrap();
        let reopen = r#"import bpy
objects = {o.get("feathrise_id"): o for o in bpy.context.scene.objects if o.type == "MESH"}
assert objects["edit"].get("feathrise_builtin_source") and 'feathrise_builtin' not in objects["edit"]
assert objects["other"].get("feathrise_builtin") and objects["other"].location.x == 3.5
assert "FINISHED" in bpy.ops.wm.save_mainfile()
"#;
        // 两个内置对象初始共享材质。改名、标准基础色和粗糙度在 SDK 重开后仍应可参数化。
        let shading = r#"import bpy
model = next(o for o in bpy.context.scene.objects if o.get("feathrise_id") == "edit")
mat = model.material_slots[0].material
mat.name = "新材质"
shader = next(n for n in mat.node_tree.nodes if n.type == "BSDF_PRINCIPLED")
shader.inputs["Roughness"].default_value = 0.375
shader.inputs["Base Color"].default_value = (0.3515326976776123, 0.3515326976776123, 0.3515326976776123, 1.0)
assert "FINISHED" in bpy.ops.wm.save_mainfile()
"#;
        let output = run(shading, file_hash(&source).unwrap());
        let receipt = read_receipt(&directory).unwrap();
        assert!(output.status.success() && receipt.lines().nth(1) == Some("ready"), "{receipt}\n{}",
            String::from_utf8_lossy(&output.stderr));
        let shaded = fs::read(&source).unwrap();
        let parsed = read_scene_placements(&shaded, "scene.glb").unwrap();
        let shaded_doc = GlbStructure::from_bytes(&shaded).unwrap();
        assert_eq!(shaded_doc.json()["meshes"], original.json()["meshes"]);
        let materials = shaded_doc.json()["materials"].as_array().unwrap();
        assert_eq!(materials.len(), 1, "所有引用都改了同一共享材质，不应追加副本");
        assert_eq!(materials[0]["name"], "新材质");
        assert_eq!(parsed.placements.len(), 2);
        for item in &parsed.placements {
            let target = serde_json::to_value(&item.asset_target).unwrap();
            assert!(item.asset_target.is_builtin_mesh());
            assert_eq!(target["roughness_milli"], 375);
            assert_eq!(target["color_srgb"], serde_json::json!([160,160,160]));
        }
        // 还原本测试独占的起始副本，独立验证后续几何转换。
        fs::write(&source, &bytes).unwrap();
        for (script, revision) in [(probe, "2"), (reopen, "1")] {
            let output = run(script, file_hash(&source).unwrap());
            let received = read_receipt(&directory).unwrap_or_default();
            assert!(output.status.success() && received.lines().take(2).eq([revision, "ready"]), "{directory:?}\n{received}\n{}\n{}",
                String::from_utf8_lossy(&output.stdout), String::from_utf8_lossy(&output.stderr));
        }
        let bytes = fs::read(&source).unwrap();
        let mut scene = read_scene_placements(&bytes, "scene.glb").unwrap();
        assert!(scene.placements.iter().all(|p| p.editor.name == "同名立方体"));
        assert_eq!(GlbStructure::from_bytes(&bytes).unwrap().json()["scenes"][0]["name"], "同名摆放验收");
        let target = |id: &str| &scene.placements.iter().find(|r| r.id == id).unwrap().asset_target;
        assert_eq!(target("other"), &draft.placements[1].asset_target);
        assert!(!target("edit").is_builtin_mesh());
        let doc = GlbStructure::from_bytes(&bytes).unwrap();
        assert!(doc.trusted_geometry(0).unwrap());
        let nodes = doc.children(GlbParent::Scene(0)).unwrap();
        assert_eq!(nodes.iter().filter(|node| node.mesh.is_some()).count(), 2);
        let mut moved = false;
        for node in nodes.into_iter().filter(|node| node.mesh.is_some()) {
            let part = doc.primitive_geometry(node.index, 0).unwrap();
            let changed = part.0.iter().any(|point| (point.x + 0.125).abs() == 1.0);
            moved |= changed;
            let extras = &doc.json()["nodes"][node.index]["extras"];
            if changed {
                assert!(extras.get("feathrise_builtin").is_none() && extras.get("feathrise_builtin_mesh").is_none());
                assert_eq!(extras["feathrise_builtin_source"], original.json()["nodes"][1]["extras"]["feathrise_builtin"]);
            } else {
                assert_eq!(extras["feathrise_builtin"], original.json()["nodes"][2]["extras"]["feathrise_builtin"]);
                assert_eq!(extras["feathrise_builtin_mesh"], node.mesh.unwrap());
            }
            // 未编辑对象保留精确的标准三角面。与正式入口一样，仅在进入表面编辑时从创建配方还原四边面。
            let mut surface = doc.clone();
            if !changed {
                let mesh = node.mesh.unwrap();
                assert_eq!(doc.json()["meshes"][mesh], original.json()["meshes"][mesh]);
                assert!(doc.json()["meshes"][mesh]["primitives"][0]["attributes"]["TEXCOORD_0"].is_number());
                surface.prepare_surface(node.index).unwrap();
            }
            let topology = surface.mesh_editing_data(node.mesh.unwrap(), &[part], &AtomicBool::new(false)).unwrap();
            assert!(!topology.stale && topology.faces.len() == 6);
            assert!(topology.faces.iter().all(|f| f.boundary.len() == 4));
            // Blender 只标一条共用边，GLB 须在相邻两面的实际三角角上分别记录，另一对象保持无缝。
            assert_eq!(topology.seams.len(), if changed { 2 } else { 0 });
            assert_eq!(topology.seams, doc.uv_seams(node.index).unwrap());
        }
        assert!(moved, "被修改的顶点应保留 Blender 中的坐标");
        // 再走一次编辑器场景保存，防止重开时能读到来源参数，下一次写节点却把它抹掉。
        let changed = scene.placements.iter_mut().find(|p| p.id == "edit").unwrap();
        changed.translation[1] += 1.0;
        Arc::make_mut(&mut changed.editor).name = "重开后改名".into();
        let saved = feathrise_scene_glb::replace_scene_author_placements(&bytes, "scene.glb", &scene).unwrap().unwrap();
        assert_eq!(read_scene_placements(&saved, "scene.glb").unwrap().placements, scene.placements);
        let again = GlbStructure::from_bytes(&saved).unwrap();
        assert!(again.trusted_geometry(0).unwrap());
        let edited = again.json()["nodes"].as_array().unwrap().iter()
            .find(|node| node["extras"]["feathrise_id"] == "edit").unwrap();
        assert_eq!(edited["extras"]["feathrise_builtin_source"], original.json()["nodes"][1]["extras"]["feathrise_builtin"]);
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
        let digest = file_hash(&glb).unwrap();
        assert_eq!(source_digest(&SourceVersion::StampedHash(stamp, digest.clone()), &glb).unwrap(), digest);
        // 从 GLB 树启动时没有目录戳，仍须阻止同路径上的主场景换代。
        let tree = SourceVersion::StampedHash(FileEntryStamp::Untracked, digest);
        fs::write(&glb, [0u8; 64]).unwrap();
        assert!(source_digest(&tree, &glb).unwrap_err().contains("已被其他程序修改"));
        let manager = SourceVersion::StampedHash(stamp, file_hash(&glb).unwrap());
        assert!(source_digest(&manager, &glb).unwrap_err().contains("文件已改变"));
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
