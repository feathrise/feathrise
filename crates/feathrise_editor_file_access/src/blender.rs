//! 进程只交付经核验的导出。文件占用仍由文档持有，直到场景采用回执或进程清理完毕。
use bevy::{prelude::Resource, tasks::Task};
use feathrise_editor_project_browser_model::file_operations::FileEntryStamp;
use feathrise_scene_content::ScenePlacementRecord;
use std::{path::{Path, PathBuf}, sync::{Arc, OnceLock}};

/// 进程、出件和目录都由后台任务独占。主线程只能派发和收取回执。
#[derive(Clone, Copy, Resource)]
pub struct BlenderIo(pub fn(Launch) -> Task<Finished>);

pub struct Launch {
    pub source: LaunchSource,
    pub version: SourceVersion,
    pub executable: Option<PathBuf>,
    pub handoff: Option<Arc<LaunchGate>>,
    pub lease: Arc<()>,
}

pub enum LaunchSource {
    Placement { root: PathBuf, folder: String, record: ScenePlacementRecord },
    Scene { root: PathBuf, id: String, relative: String },
    File(PathBuf),
}

pub type BlenderProcess = Box<dyn PlacementBridge>;
pub type MainSceneProcess = Box<dyn DirectBridge>;

pub enum Finished {
    Placement(BlenderProcess),
    Direct(MainSceneProcess),
    Failed(String),
    MeshPolled(BlenderProcess, bool, Result<Export, String>, Option<u64>),
    MeshPublished(BlenderProcess, bool, Result<PublishedMesh, String>),
    DirectPolled(MainSceneProcess, Result<DirectPoll, String>, Option<u64>),
    Cleaned,
}

pub trait PlacementBridge: Send + Sync {
    fn probe(self: Box<Self>, ticket: Option<u64>) -> Task<Finished>;
    fn directory(&self) -> &Path;
    fn publish(self: Box<Self>, result: MeshExport, ended: bool) -> Task<Finished>;
    fn adopted(&mut self, result: PublishedMesh);
    fn cleanup(self: Box<Self>) -> Task<Finished>;
}

pub trait DirectBridge: Send + Sync {
    fn probe(self: Box<Self>, ticket: Option<u64>) -> Task<Finished>;
    fn directory(&self) -> &Path;
    fn cleanup(self: Box<Self>) -> Task<Finished>;
    #[cfg(feature = "validation")]
    fn stop_validation_file(self: Box<Self>) -> Result<u32, String>;
}

/// 草稿交接必须等实际导入完成。只有协调器能放行，取消或离开工程会关闭本次交接。
pub struct PreparedLaunch(Arc<LaunchGate>);

#[derive(Default)]
pub struct LaunchGate {
    ready: OnceLock<()>,
    failed: OnceLock<String>,
    accept: OnceLock<bool>,
}

impl PreparedLaunch {
    pub fn new() -> (Self, Arc<LaunchGate>) {
        let gate = Arc::new(LaunchGate::default());
        (Self(gate.clone()), gate)
    }

    pub fn poll(&self) -> Option<Result<(), String>> {
        if let Some(error) = self.0.failed.get() { return Some(Err(error.clone())); }
        self.0.ready.get().map(|_| Ok(()))
    }

    pub fn accept(self) { let _ = self.0.accept.set(true); }
}

impl Drop for PreparedLaunch {
    fn drop(&mut self) { let _ = self.0.accept.set(false); }
}

impl LaunchGate {
    pub fn imported(&self) { let _ = self.ready.set(()); }
    pub fn ready(&self) -> bool { self.ready.get().is_some() }
    pub fn failed(&self) -> Option<&String> { self.failed.get() }
    pub fn choice(&self) -> Option<bool> { self.accept.get().copied() }
    pub fn fail(&self, error: String) { let _ = self.failed.set(error); }
}

pub enum Export {
    Idle,
    Writing,
    Ready(MeshExport),
}

pub struct MeshExport {
    pub relative: String,
    pub digest: String,
    pub bytes: Vec<u8>,
}

pub struct PublishedMesh {
    pub relative: String,
    pub digest: String,
}

#[derive(Clone, Default)]
pub enum SourceVersion {
    #[default]
    Current,
    Stamp(FileEntryStamp),
    // 从文件窗口或 GLB 树打开已加载的主场景时，同时保护目录条目身份与场景的磁盘基线。
    StampedHash(FileEntryStamp, String),
    Hash(String),
    // 认领编辑器真实回执。摘要在 IO 任务计算，大小随模型变化的操作不进入输入帧。
    Saved(Arc<[u8]>),
}

pub enum DirectPoll {
    Idle,
    Pending,
    Exited(Result<Option<String>, String>),
}
