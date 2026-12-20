//! 固定文件栏与浮窗共享的浏览请求、目录页和可恢复的扫描进度。

use std::{
    borrow::Cow,
    path::{Path, PathBuf},
    sync::{Arc, Mutex, atomic::AtomicBool},
};

use crate::{
    DirectoryAnimations, DirectoryFilters, DirectoryWorker, EditorAssetEntry,
    file_operations::{FileDirectory, FileSources, platform_path},
};

/// 磁盘列表是导航位置，和真实路径一起进历史，但不能被解释成文件系统目录。
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum FileLocation {
    Directory(PathBuf),
    Drives,
}

impl FileLocation {
    pub fn directory(&self) -> Option<&Path> {
        match self {
            Self::Directory(path) => Some(path),
            Self::Drives => None,
        }
    }

    pub fn title(&self, english: bool) -> Cow<'_, str> {
        match self {
            Self::Directory(path) => path.file_name().unwrap_or(path.as_os_str()).to_string_lossy(),
            Self::Drives => Cow::Borrowed(if english { "This PC" } else { "此电脑" }),
        }
    }

    pub fn address(&self, english: bool) -> String {
        self.directory().map_or_else(|| self.title(english).into_owned(), |path| {
            platform_path(path).to_string_lossy().into_owned()
        })
    }
}

/// 调用方给出正式资产规则或工程清单名，后台无需读取窗口、工作台或目标文档。
#[derive(Clone, Copy)]
pub enum ScanMode {
    Files,
    AssetPicker,
    Textures(fn(&str) -> bool),
    ProjectPicker(&'static [&'static str]),
}

/// 窗口只冻结一次请求。缓存、取消和中途结果跟随原任务，切页不会重新解释工作目录。
pub struct BrowserRequest {
    pub location: FileLocation,
    pub initial_fallback: Option<PathBuf>,
    pub project: Option<PathBuf>,
    pub asset_root: Option<PathBuf>,
    pub worker: DirectoryWorker,
    pub context: u64,
    pub filters: DirectoryFilters,
    pub selection: FileSources,
    pub reveal: Option<String>,
    pub mode: ScanMode,
    pub refresh: bool,
    pub cancelled: Arc<AtomicBool>,
    pub progress: Option<Arc<Mutex<BrowserScanProgress>>>,
    pub resumed_rows: Option<Arc<FileDirectory>>,
}

/// 一次只保留最新待发快照和一个换出的目录。换出的数据由原工作器释放。
#[derive(Default)]
pub struct BrowserScanProgress {
    pub latest: Option<BrowserSnapshot>,
    pub retired: Option<(Option<BrowserRows>, Option<BrowserSnapshot>)>,
}

pub type BrowserRows = (Arc<FileDirectory>,
    Arc<[EditorAssetEntry]>, DirectoryAnimations);

#[derive(Clone)] // 工程页的两份行索引共享 Arc，动画表为空，切换目录无需遍历文件行。
pub struct BrowserSnapshot {
    pub root: Option<PathBuf>,
    pub assets: bool,
    pub asset_folder: Option<String>,
    pub files: Arc<FileDirectory>,
    pub entries: Arc<[EditorAssetEntry]>,
    pub animations: DirectoryAnimations,
    pub selection: FileSources,
    pub reveal_index: Option<usize>,
}
