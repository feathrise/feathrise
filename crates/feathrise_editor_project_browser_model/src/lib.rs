//! 资产和工程目录共用快照与后台扫描入口。每个原目录会话拥有自己的工作器。

pub mod browser;
pub mod file_operations;
mod file_selection;

use bevy::prelude::Resource;
use feathrise_scene_content::SceneAssetKind;
use file_selection::FileEntryStamp;
use std::{
    collections::HashMap,
    path::{Path, PathBuf},
    sync::Arc,
};

/// 资产目录中的一个文件或子目录。
#[derive(Clone, Debug)]
pub struct EditorAssetEntry {
    /// 相对assets根的正斜杠路径。
    pub asset_path: String,
    /// UI显示文件名。
    pub display_name: String,
    /// 目录单独标记，点击时进入而不是选作画笔。
    pub is_directory: bool,
    /// 文件可被场景编辑器消费的用途。
    pub kind: SceneAssetKind,
    /// 目录读取取得的原始事实，由大小显示和文件任务共同采用。
    pub metadata: FileEntryMetadata,
}

#[derive(Clone, Copy, Debug, Default)]
pub struct FileEntryMetadata {
    pub bytes: u64,
    pub stamp: FileEntryStamp,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum AssetTypeFilter {
    #[default]
    All,
    Asset,
    Glb,
    Model,
    Animation,
    Skeleton,
    Image,
    Audio,
    Video,
}

impl AssetTypeFilter {
    /// 左栏和独立文件窗共用同一菜单顺序及本地化键，行号不能随入口改变。
    pub const ALL: [Self; 9] = [
        Self::All, Self::Asset, Self::Glb, Self::Model, Self::Animation, Self::Skeleton,
        Self::Image, Self::Audio, Self::Video,
    ];

    pub fn label_key(self) -> &'static str {
        match self {
            Self::All => "project.filter.all",
            Self::Asset => "project.filter.assets",
            Self::Glb => "project.filter.glb",
            Self::Model => "project.filter.models",
            Self::Animation => "project.filter.animations",
            Self::Skeleton => "project.filter.skeletons",
            Self::Image => "project.filter.images",
            Self::Audio => "project.filter.audio",
            Self::Video => "project.filter.video",
        }
    }

    pub fn needs_glb_metadata(self) -> bool {
        matches!(self, Self::Model | Self::Animation | Self::Skeleton)
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct DirectoryFilters {
    pub kind: AssetTypeFilter,
    pub filename: String,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AnimationClipInfo {
    pub index: usize,
    pub label: String,
    /// 可跨 GLB 重新导出引用的唯一名称；显示出来的序号不作为工程资产身份。
    pub unique_name: Option<String>,
}

pub type DirectoryAnimations = HashMap<String, Arc<[AnimationClipInfo]>>;

#[derive(Debug, Default)]
pub struct DirectorySnapshot {
    pub entries: Vec<EditorAssetEntry>,
    pub animations: DirectoryAnimations,
}

impl DirectorySnapshot {
    pub fn is_empty(&self) -> bool {
        self.entries.is_empty() && self.animations.is_empty()
    }

    /// 固定栏与浮窗只在后台对过滤排序后的最终列表定位。目录或另一层的同名文件不能命中。
    pub fn file_index(&self, relative_path: &str) -> Option<usize> {
        self.entries.iter().position(|entry| !entry.is_directory && entry.asset_path == relative_path)
    }
}

/// 回收区只用于人工恢复，不得重新作为可摆放或可选择的正式作者资产出现。
pub fn hidden_author_directory(name: &str) -> bool {
    name == ".trash" || name.starts_with(".feathrise-copy-") // 受控回收区与本轮未发布复制内容不进入正式资产列表。
}

/// 两个浏览视图共用目录IO、路径边界、分类与排序；只由来源决定隐藏项和诊断名称。
#[derive(Clone, Copy, PartialEq, Eq, Hash)]
pub enum FolderScope {
    Assets,
    ProjectFiles,
    ProjectDiscovery {
        /// 空列表表示显示全部，否则列出本层清单和通往匹配清单的目录。
        manifest_names: &'static [&'static str],
    },
}

impl FolderScope {
    pub fn root_label(self) -> &'static str {
        match self {
            Self::Assets => "assets",
            Self::ProjectFiles => "工程",
            Self::ProjectDiscovery { .. } => "浏览目录",
        }
    }
    pub fn entry_label(self) -> &'static str {
        match self {
            Self::Assets => "资产",
            Self::ProjectFiles => "工程文件",
            Self::ProjectDiscovery { .. } => "文件",
        }
    }
}

pub fn matches_file_name(filename: &str, names: &[&str]) -> bool {
    names.iter().any(|name| if cfg!(windows) { filename.eq_ignore_ascii_case(name) } else { filename == *name })
}

pub fn is_windows_drive_root(path: &Path) -> bool {
    use std::path::{Component, Prefix};
    let mut parts = path.components();
    matches!(parts.next(), Some(Component::Prefix(prefix))
        if matches!(prefix.kind(), Prefix::Disk(_) | Prefix::VerbatimDisk(_)))
        && parts.next() == Some(Component::RootDir)
        && parts.next().is_none()
}

pub fn hidden_project_entry(name: &str) -> bool {
    // 发布暂存前缀全局保留；output只在工程根表示默认导出，不能隐藏src/output等作者目录。
    name.eq_ignore_ascii_case("target")
        || name.starts_with(".feathrise-export-")
        || name.starts_with(".feathrise-copy-")
        || name.eq_ignore_ascii_case(".git")
        || name.eq_ignore_ascii_case(".trash")
}

pub fn hidden_project_path(root: &Path, path: &Path) -> bool {
    path.strip_prefix(root).is_ok_and(|relative| {
        relative.components().enumerate().any(|(index, part)| {
            let name = part.as_os_str().to_string_lossy();
            hidden_project_entry(&name) || index == 0 && name.eq_ignore_ascii_case("output")
        })
    })
}

pub fn hidden_path(root: &Path, path: &Path, scope: FolderScope) -> bool {
    match scope {
        FolderScope::ProjectFiles => hidden_project_path(root, path),
        FolderScope::ProjectDiscovery { .. } => false,
        FolderScope::Assets => path.strip_prefix(root).is_ok_and(|relative| {
            relative
                .components()
                .any(|part| hidden_author_directory(&part.as_os_str().to_string_lossy()))
        }),
    }
}

pub struct DirectoryQuery<'a> {
    pub context: u64,
    pub scope: FolderScope,
    pub asset_root: Option<&'a Path>,
    pub filters: &'a DirectoryFilters,
    pub reveal_file: Option<&'a str>,
    /// 跟随本次请求，过期任务不能替新目录消费刷新。
    pub refresh: bool,
    /// 无需递归筛选的场景目录也可监听本层文件变化。
    pub watch_folder: bool,
    /// 后台读取在单项 IO 之间检查；换代的任务仍持有原槽直到返回。
    pub cancelled: Option<&'a std::sync::atomic::AtomicBool>,
}

/// 真正的缓存、监听和目录IO由独立工程浏览库管理。
pub trait DirectoryBackend: Send + Sync {
    fn take_changed(&self) -> bool;
    fn request_refresh(&self);
    fn is_watching(&self) -> bool;
    fn clear(&self);
    fn scan(
        &self,
        root: PathBuf,
        folder: String,
        query: DirectoryQuery<'_>,
    ) -> Result<DirectorySnapshot, String>;

    /// 工程浮窗可先操作已经确认的行。普通读取方只取完整结果，沿用同一目录扫描。
    fn scan_with_progress(
        &self, root: PathBuf, folder: String, query: DirectoryQuery<'_>,
        _publish: &mut dyn FnMut(DirectorySnapshot),
    ) -> Result<DirectorySnapshot, String> {
        self.scan(root, folder, query)
    }
}

#[derive(Resource, Clone, Copy)]
pub struct DirectoryOperations {
    pub browse: fn(browser::BrowserRequest) -> Result<browser::BrowserSnapshot, String>,
    pub create: fn() -> Arc<dyn DirectoryBackend>,
}

/// 延迟到首个正式目录任务才分配后台实现；克隆只转交同一工作器的所有权。
#[derive(Clone, Default)]
pub struct DirectoryWorker(Option<Arc<dyn DirectoryBackend>>);

impl DirectoryWorker {
    pub fn ensure(&mut self, operations: DirectoryOperations) {
        self.0.get_or_insert_with(operations.create);
    }

    pub fn take_changed(&self) -> bool {
        self.0.as_ref().is_some_and(|worker| worker.take_changed())
    }

    pub fn request_refresh(&self) {
        if let Some(worker) = &self.0 {
            worker.request_refresh();
        }
    }

    pub fn is_watching(&self) -> bool {
        self.0.as_ref().is_some_and(|worker| worker.is_watching())
    }

    pub fn clear(&self) {
        if let Some(worker) = &self.0 {
            worker.clear();
        }
    }

    pub fn scan(
        &self,
        root: PathBuf,
        folder: String,
        query: DirectoryQuery<'_>,
    ) -> Result<DirectorySnapshot, String> {
        self.0
            .as_ref()
            .ok_or("工程目录扫描工作器尚未初始化")?
            .scan(root, folder, query)
    }

    pub fn scan_with_progress(
        &self, root: PathBuf, folder: String, query: DirectoryQuery<'_>,
        publish: &mut dyn FnMut(DirectorySnapshot),
    ) -> Result<DirectorySnapshot, String> {
        self.0.as_ref().ok_or("工程目录扫描工作器尚未初始化")?
            .scan_with_progress(root, folder, query, publish)
    }
}
