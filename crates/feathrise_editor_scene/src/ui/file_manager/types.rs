//! 文件窗口的浏览快照与手势；所有路径保持真实磁盘身份，不把 GLB 子资产混为文件。

use bevy::prelude::*;
use feathrise_editor_project_browser_model::file_operations::{FileDirectory, FileSources};
pub(crate) use feathrise_editor_project_browser_model::file_operations::FileEntry;
use feathrise_editor_surface_model::types::SurfaceTextureTarget;
use std::{path::{Component, Path, PathBuf}, sync::Arc};

pub(super) const FILE_ROW_SLOTS: usize = 64;
pub(super) const FILE_ROW_HEIGHT: f32 = 26.;
pub(super) const FILE_LIST_PADDING: f32 = 8.;
pub(super) const FILE_RESIZE_EDGE: f32 = 5.;
pub(super) const FILE_LIST_FRAME_HEIGHT: f32 = 36. + 38. + 34. + 26. + 2.;
// 标题、地址、工具、状态栏和边框占去正文空间，另留出末行底部间距。
pub(super) const FILE_LIST_CHROME_HEIGHT: f32 = FILE_LIST_FRAME_HEIGHT + 6.;

pub(crate) struct FileWindow {
    pub(crate) id: u64,
    pub(crate) path: PathBuf,
    pub(crate) requested_path: PathBuf,
    pub(crate) rect: Rect,
    pub(crate) restored_rect: Rect,
    pub(crate) minimized: bool,
    pub(crate) maximized: bool,
    pub(crate) entries: Arc<FileDirectory>,
    pub(crate) selection: FileSources,
    pub(crate) history: Vec<PathBuf>,
    pub(crate) history_index: usize,
    pub(crate) first: usize,
    pub(super) thumbnail_wheel: f32,
    pub(crate) loading: bool,
    pub(crate) error: Option<String>,
    pub(crate) filter: String,
    pub(crate) revision: u64,
    pub(super) picker: Option<FilePicker>,
    pub(super) scanned_revision: u64,
    pub(super) keep_scroll: bool,
    pub(super) refresh_after_scan: bool,
    pub(super) anchor: Option<usize>,
    pub(super) last_click: Option<(PathBuf, f64)>,
}

impl FileWindow {
    pub(super) fn is_picker(&self) -> bool { self.picker.is_some() }

    pub(crate) fn is_animation_picker(&self) -> bool { self.animation_picker().is_some() }

    pub(super) fn is_glb_picker(&self) -> bool { matches!(&self.picker, Some(FilePicker::Glb(_))) }

    pub(super) fn is_project_picker(&self) -> bool { matches!(&self.picker, Some(FilePicker::Project { .. })) }

    pub(crate) fn surface_texture_target(&self) -> Option<SurfaceTextureTarget> {
        match self.picker.as_ref()? {
            FilePicker::SurfaceTexture { target, .. } => Some(*target),
            _ => None,
        }
    }

    pub(crate) fn relink_missing(&self) -> Option<&str> {
        match self.picker.as_ref()? { FilePicker::Relink { missing, .. } => Some(missing), _ => None }
    }

    pub(super) fn animation_picker(&self) -> Option<&AnimationPicker> {
        match self.picker.as_ref()? { FilePicker::Animation(picker) => Some(picker), _ => None }
    }

    pub(super) fn animation_picker_mut(&mut self) -> Option<&mut AnimationPicker> {
        match self.picker.as_mut()? { FilePicker::Animation(picker) => Some(picker), _ => None }
    }

    pub(super) fn picker_asset_root(&self) -> Option<&Path> {
        Some(match self.picker.as_ref()? {
            FilePicker::Animation(picker) => &picker.target.asset_root,
            FilePicker::Glb(root) => root,
            FilePicker::Relink { root, .. } | FilePicker::SurfaceTexture { root, .. } => root,
            FilePicker::Project { .. } => return None,
        })
    }

    pub(super) fn can_browse(&self, path: &Path) -> bool {
        self.picker_asset_root().is_none_or(|root| {
            let root = crate::ui::external_files::platform_path(root);
            let path = crate::ui::external_files::platform_path(path);
            path.strip_prefix(root).is_ok_and(|relative| relative.components()
                .all(|part| matches!(part, Component::Normal(_))))
        })
    }

    pub(super) fn navigate(&mut self, path: PathBuf, history: bool) {
        if !self.can_browse(&path) { return; }
        if history {
            self.history.truncate(self.history_index + 1);
            if self.history.last() != Some(&path) { self.history.push(path.clone()); }
            if self.history.len() > 128 { self.history.remove(0); }
            self.history_index = self.history.len().saturating_sub(1);
        }
        self.requested_path = path;
        self.revision = self.revision.wrapping_add(1);
        self.loading = true;
        self.error = None;
        self.last_click = None;
        self.keep_scroll = false;
        self.refresh_after_scan = false;
        if self.is_picker() {
            // 目录或筛选更新后，旧文件和片段不能沿用到新的目录快照。
            if let Some(picker) = self.animation_picker_mut() { picker.clip = None; }
            self.selection.clear();
            self.anchor = None;
        }
        self.thumbnail_wheel = 0.;
    }

    pub(super) fn refresh(&mut self) {
        self.navigate(self.requested_path.clone(), false);
        self.keep_scroll = self.path == self.requested_path;
    }
    pub(super) fn select_picker_entry(&mut self, index: usize) {
        let Some(entry) = self.entries.get(index) else { return; };
        if self.anchor == Some(index) && self.selection.contains(&entry.path) { return; }
        self.selection.select(&self.entries, index..index + 1, false);
        self.anchor = Some(index);
        if let Some(picker) = self.animation_picker_mut() { picker.clip = None; }
    }

    pub(super) fn selected_picker_index(&self) -> Option<usize> {
        let index = self.anchor?;
        let entry = self.entries.get(index)?;
        (!self.loading && self.error.is_none() && self.selection.contains(&entry.path)).then_some(index)
    }

    pub(super) fn project_picker_path(&self) -> Option<&Path> {
        if !self.is_project_picker() || self.loading || self.error.is_some() { return None; }
        // 行选中时使用该候选。双击目录后清空行选择，可以直接确认当前目录。
        Some(self.selected_picker_index().map_or(self.path.as_path(), |index| &self.entries[index].path))
    }
    pub(super) fn visible_capacity(&self) -> usize { (((self.rect.height() - FILE_LIST_CHROME_HEIGHT).max(FILE_ROW_HEIGHT) / FILE_ROW_HEIGHT).floor() as usize).clamp(1, FILE_ROW_SLOTS) }

    pub(super) fn clamp_list_first(&self, first: usize) -> usize {
        first.min(self.entries.len().saturating_sub(self.visible_capacity()))
    }
}

/// 打开选择器时冻结工作的 GLB 标签和场景实例。确认前模型热换代也会使候选失效。
#[derive(Clone, PartialEq, Eq)]
pub(crate) struct ProjectMotionTarget {
    pub(crate) asset_root: PathBuf,
    pub(crate) path: String,
    pub(crate) generation: u64,
    pub(crate) tab: u64,
}

pub(super) struct AnimationPicker {
    pub(super) target: ProjectMotionTarget,
    pub(super) clip: Option<usize>,
}

pub(super) enum FilePicker {
    Animation(AnimationPicker),
    Glb(PathBuf),
    Relink { root: PathBuf, missing: String },
    SurfaceTexture { root: PathBuf, target: SurfaceTextureTarget },
    Project { fallback: PathBuf },
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum FileAction {
    NewWindow, Copy, Cut, Paste, Delete, NewMenu, NewFolder, NewText, NewMarkdown, NewGlb, NewCinematic, NewUiLayout, NewController, Rename,
    Back, Forward, Up, Refresh, Minimize, Maximize, Close,
    Confirm, Cancel, ChooseClip, CancelPicker, ConflictPolicy, CopyHere, MoveHere,
    ReviewReferences, PreviousReferences, NextReferences, MoveWithoutRepair,
    SelectRelinkTarget, Relink,
}

impl FileAction {
    pub(super) fn label(self, english: bool) -> &'static str {
        match (self, english) {
            (Self::NewWindow, false) => "新窗口", (Self::NewWindow, true) => "New window",
            (Self::Copy, false) => "复制", (Self::Copy, true) => "Copy",
            (Self::Cut, false) => "剪切", (Self::Cut, true) => "Cut",
            (Self::Paste, false) => "粘贴", (Self::Paste, true) => "Paste",
            (Self::Delete, false) => "删除", (Self::Delete, true) => "Delete",
            (Self::NewMenu, false) => "新建    ›", (Self::NewMenu, true) => "New    ›",
            (Self::NewFolder, false) => "新建文件夹", (Self::NewFolder, true) => "New folder",
            (Self::NewText, false) => "文本文档 (.txt)", (Self::NewText, true) => "Text document (.txt)",
            (Self::NewMarkdown, false) => "Markdown (.md)", (Self::NewMarkdown, true) => "Markdown (.md)",
            (Self::NewGlb, false) => "GLB 场景 (.glb)", (Self::NewGlb, true) => "GLB scene (.glb)",
            (Self::NewCinematic, false) => "剧情演出", (Self::NewCinematic, true) => "Cinematic",
            (Self::NewUiLayout, false) => "界面布局（.rs）", (Self::NewUiLayout, true) => "UI Layout (.rs)",
            (Self::NewController, false) => "动画状态机", (Self::NewController, true) => "Animation state machine",
            (Self::Rename, false) => "重命名", (Self::Rename, true) => "Rename",
            (Self::Back, _) => "←", (Self::Forward, _) => "→", (Self::Up, _) => "↑",
            (Self::Refresh, false) => "刷新", (Self::Refresh, true) => "Refresh",
            (Self::Minimize, _) => "—", (Self::Maximize, _) => "□", (Self::Close, _) => "×",
            (Self::Confirm, false) => "确认", (Self::Confirm, true) => "Confirm",
            (Self::Cancel, false) => "取消", (Self::Cancel, true) => "Cancel",
            (Self::ChooseClip, false) => "选择", (Self::ChooseClip, true) => "Select",
            (Self::CancelPicker, false) => "取消", (Self::CancelPicker, true) => "Cancel",
            (Self::ConflictPolicy, false) => "同名：保留两者", (Self::ConflictPolicy, true) => "Conflict: keep both",
            (Self::CopyHere, false) => "复制到这里", (Self::CopyHere, true) => "Copy here",
            (Self::MoveHere, false) => "移动到这里", (Self::MoveHere, true) => "Move here",
            (Self::ReviewReferences, false) => "更新资产引用", (Self::ReviewReferences, true) => "Update asset references",
            (Self::SelectRelinkTarget, false) => "选择替代文件", (Self::SelectRelinkTarget, true) => "Choose replacement file",
            (Self::Relink, false) => "重新关联", (Self::Relink, true) => "Relink",
            (Self::PreviousReferences, false) => "上一页", (Self::PreviousReferences, true) => "Previous",
            (Self::NextReferences, false) => "下一页", (Self::NextReferences, true) => "Next",
            (Self::MoveWithoutRepair, false) => "仅移动文件", (Self::MoveWithoutRepair, true) => "Move files only",
        }
    }

    pub(super) fn creates_entry(self) -> bool { matches!(self, Self::NewFolder | Self::NewText | Self::NewMarkdown | Self::NewGlb | Self::NewCinematic | Self::NewUiLayout | Self::NewController) }
    pub(super) fn extension(self) -> Option<&'static str> {
        match self { Self::NewText => Some("txt"), Self::NewMarkdown => Some("md"), Self::NewGlb => Some("glb"), Self::NewCinematic => Some("cinematic.json"), Self::NewUiLayout => Some("rs"), Self::NewController => Some("animation_controller.json"), _ => None }
    }
}

pub(super) struct FileContextMenu {
    pub(super) target: super::messages::FileManagerContextRequest,
    pub(super) submenu: bool,
    pub(super) initialized: bool,
    pub(super) main_rect: Rect,
    pub(super) submenu_rect: Rect,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum ExtraAction {
    CopyAbsolute, CopyRelative, Favorite, References, Blender,
    External(crate::ui::external_files::ExternalFileAction),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum FileContextAction { File(FileAction), Extra(ExtraAction) }

pub(super) struct WindowGesture {
    pub(super) window: u64,
    pub(super) origin: Vec2,
    pub(super) rect: Rect,
    pub(super) edges: u8,
}

pub(super) struct FileDrag {
    pub(super) sources: FileSources,
    pub(super) origin: Vec2,
    pub(super) position: Vec2,
    pub(super) copy: bool,
    pub(super) destination: Option<PathBuf>,
    pub(super) dragging: bool,
}

pub(super) struct NamePrompt {
    pub(super) action: FileAction,
    pub(super) directory: PathBuf,
    pub(super) sources: FileSources,
    pub(super) value: String,
    pub(super) initialized: bool,
}

impl NamePrompt {
    pub(super) fn has_input(&self) -> bool { !matches!(self.action, FileAction::Delete | FileAction::ReviewReferences) }
}
