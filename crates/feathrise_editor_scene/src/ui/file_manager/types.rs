//! 文件窗口的浏览快照与手势；所有路径保持真实磁盘身份，不把 GLB 子资产混为文件。

use bevy::prelude::*;
use feathrise_editor_project_browser_model::{is_windows_drive_root, matches_file_name};
use feathrise_editor_project_browser_model::file_operations::{FileDirectory, FileSources};
pub(crate) use feathrise_editor_project_browser_model::file_operations::FileEntry;
use feathrise_editor_surface_model::types::SurfaceTextureTarget;
use std::{borrow::Cow, path::{Component, Path, PathBuf}, sync::Arc};

pub(super) const FILE_ROW_SLOTS: usize = 64;
pub(super) const FILE_HISTORY_LIMIT: usize = 128;
pub(super) const FILE_ROW_HEIGHT: f32 = 26.;
pub(super) const FILE_LIST_PADDING: f32 = 8.;
pub(super) const FILE_RESIZE_EDGE: f32 = 5.;
pub(super) const FILE_LIST_FRAME_HEIGHT: f32 = 36. + 38. + 34. + 26. + 2.;
// 标题、地址、工具、状态栏和边框占去正文空间，另留出末行底部间距。
pub(super) const FILE_LIST_CHROME_HEIGHT: f32 = FILE_LIST_FRAME_HEIGHT + 6.;

/// 磁盘列表是导航位置，和真实路径一起进历史，但不能被解释成文件系统目录。
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) enum FileLocation {
    Directory(PathBuf),
    Drives,
}

impl FileLocation {
    pub(super) fn directory(&self) -> Option<&Path> {
        match self {
            Self::Directory(path) => Some(path),
            Self::Drives => None,
        }
    }

    pub(super) fn title(&self, english: bool) -> Cow<'_, str> {
        match self {
            Self::Directory(path) => path.file_name().unwrap_or(path.as_os_str()).to_string_lossy(),
            Self::Drives => Cow::Borrowed(if english { "This PC" } else { "此电脑" }),
        }
    }

    pub(super) fn address(&self, english: bool) -> String {
        self.directory().map_or_else(|| self.title(english).into_owned(), |path| {
            crate::ui::external_files::platform_path(path).to_string_lossy().into_owned()
        })
    }
}

pub(crate) struct FileWindow {
    pub(crate) id: u64,
    pub(super) location: FileLocation,
    pub(super) requested: FileLocation,
    pub(crate) rect: Rect,
    pub(crate) restored_rect: Rect,
    pub(crate) minimized: bool,
    pub(crate) maximized: bool,
    pub(crate) entries: Arc<FileDirectory>,
    pub(crate) selection: FileSources,
    pub(super) history: Vec<FileLocation>,
    pub(crate) history_index: usize,
    pub(crate) first: usize,
    pub(super) wheel_row_remainder: f32,
    pub(crate) loading: bool,
    pub(super) partial: bool, // 当前请求已有确定的工程行，搜索尚未结束。
    pub(crate) error: Option<String>,
    pub(crate) filter: String,
    pub(crate) revision: u64,
    pub(super) picker: Option<FilePicker>,
    pub(super) scanned_revision: u64,
    pub(super) keep_scroll: bool,
    pub(super) force_refresh: bool,
    pub(super) refresh_after_scan: bool,
    pub(super) anchor: Option<usize>,
    pub(super) last_click: Option<crate::ui::file_activation::FileActivationClick<(usize, u64)>>,
}

impl FileWindow {
    pub(crate) fn directory(&self) -> Option<&Path> { self.location.directory() }

    pub(super) fn display_location(&self) -> &FileLocation {
        // 首访也立即切换地址；目录内容和确认操作只绑定已采用的对应结果。
        if self.is_project_picker() && !self.rows_ready() { &self.requested } else { &self.location }
    }

    #[cfg(feature = "validation")]
    pub(crate) fn requested_directory(&self) -> Option<&Path> { self.requested.directory() }

    pub(super) fn is_picker(&self) -> bool { self.picker.is_some() }

    pub(crate) fn is_animation_picker(&self) -> bool { self.animation_picker().is_some() }

    pub(super) fn is_glb_picker(&self) -> bool { matches!(&self.picker, Some(FilePicker::Glb(_))) }

    pub(super) fn is_project_picker(&self) -> bool { matches!(&self.picker, Some(FilePicker::Project { .. })) }

    pub(super) fn texture_target(&self) -> Option<&TextureTarget> {
        match self.picker.as_ref()? { FilePicker::Texture { target, .. } => Some(target), _ => None }
    }

    pub(crate) fn surface_texture_target(&self) -> Option<SurfaceTextureTarget> {
        match self.texture_target()? { TextureTarget::Surface(target) => Some(*target), _ => None }
    }

    pub(crate) fn is_image_picker(&self) -> bool {
        self.texture_target().is_some_and(|target| target.kind() == TextureKind::Surface)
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
            FilePicker::Relink { root, .. } | FilePicker::Texture { root, .. } => root,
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
        self.navigate_to(FileLocation::Directory(path), history);
    }

    fn parent_directory(&self) -> Option<&Path> {
        self.display_location().directory()?.parent().filter(|path| self.can_browse(path))
    }

    fn parent_is_drive_list(&self) -> bool {
        self.is_project_picker() && self.display_location().directory().is_some_and(is_windows_drive_root)
    }

    pub(super) fn can_navigate_up(&self) -> bool {
        self.parent_directory().is_some() || self.parent_is_drive_list()
    }

    pub(super) fn navigate_up(&mut self) {
        // 路径切换尚未返回首批结果时，也能撤回到目标的父目录或盘符页。
        if let Some(parent) = self.parent_directory() {
            self.navigate(parent.to_path_buf(), true);
        } else if self.parent_is_drive_list() {
            self.navigate_to(FileLocation::Drives, true);
        }
    }

    pub(super) fn navigate_to(&mut self, location: FileLocation, history: bool) {
        match &location {
            FileLocation::Directory(path) if self.can_browse(path) => {}
            FileLocation::Drives if cfg!(windows) && self.is_project_picker() => {}
            _ => return,
        }
        if history {
            self.history.truncate(self.history_index + 1);
            if self.history.last() != Some(&location) { self.history.push(location.clone()); }
            if self.history.len() > FILE_HISTORY_LIMIT { self.history.remove(0); }
            self.history_index = self.history.len().saturating_sub(1);
        }
        // 同一目录的筛选输入可以合并待刷新的请求，切换目录则不带走刷新。
        self.force_refresh &= self.requested == location;
        self.requested = location;
        self.revision = self.revision.wrapping_add(1);
        self.loading = true;
        self.partial = false;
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
        self.wheel_row_remainder = 0.;
    }

    pub(super) fn rescan(&mut self) {
        // 首批结果可能纠正了起始目录，此时显式刷新或换筛选要沿用已展示的路径。
        let location = if self.partial { &self.location } else { &self.requested };
        self.navigate_to(location.clone(), false);
        self.keep_scroll = self.location == self.requested;
    }

    pub(super) fn refresh(&mut self) {
        self.rescan();
        self.force_refresh = true;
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
        (self.rows_ready() && self.error.is_none() && self.selection.contains(&entry.path)).then_some(index)
    }

    pub(super) fn rows_ready(&self) -> bool { !self.loading || self.partial }

    pub(super) fn project_picker_path(&self) -> Option<&Path> {
        if !self.is_project_picker() || !self.rows_ready() || self.error.is_some() { return None; }
        let directory = self.directory();
        let Some(index) = self.selected_picker_index() else { return directory; };
        let entry = &self.entries[index];
        if entry.directory || ProjectFileFilter::Feathrise.matches(&entry.name) {
            return Some(&entry.path);
        }
        // Cargo 清单只定位工程根，正式打开仍校验该目录中的 Feathrise 清单。
        if ProjectFileFilter::Rust.matches(&entry.name) { directory } else { None }
    }

    pub(super) fn project_address(&self, value: &str) -> Option<PathBuf> {
        let Some(FilePicker::Project { launch_directory }) = &self.picker else { return None; };
        let value = value.trim();
        if value.is_empty() { return None; }
        // 作者进程的当前目录可能已经切到工程根，相对输入沿用最初的编辑器启动目录。
        std::path::absolute(launch_directory.join(value)).ok()
    }
    pub(super) fn visible_capacity(&self) -> usize { (((self.rect.height() - FILE_LIST_CHROME_HEIGHT).max(FILE_ROW_HEIGHT) / FILE_ROW_HEIGHT).floor() as usize).clamp(1, FILE_ROW_SLOTS) }

    pub(super) fn clamp_list_first(&self, first: usize) -> usize {
        first.min(self.entries.len().saturating_sub(self.visible_capacity()))
    }

    pub(super) fn scroll_rows(&mut self, rows: f32, columns: usize, last_row: usize) {
        // 列表与缩略图都只移动整行。保留分数步幅，抵达边界时丢弃向外的余量。
        let delta = self.wheel_row_remainder + rows;
        if !delta.is_finite() { return; }
        let row = (self.first / columns).saturating_add_signed(delta as isize).min(last_row);
        self.first = row * columns;
        self.wheel_row_remainder = if (row == 0 && delta < 0.) || (row == last_row && delta > 0.) {
            0.
        } else {
            delta.fract()
        };
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum ProjectFileFilter {
    Feathrise,
    Rust,
    All,
}

impl ProjectFileFilter {
    pub(super) fn manifest_names(self) -> &'static [&'static str] {
        match self {
            Self::Feathrise => &feathrise_project::DESCRIPTOR_FILE_NAMES,
            Self::Rust => &["Cargo.toml"],
            Self::All => &[],
        }
    }

    pub(super) fn matches(self, filename: &str) -> bool {
        self == Self::All || matches_file_name(filename, self.manifest_names())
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

/// 选择窗冻结作者目标。浏览目录、固定栏选中项和确认时的活动页都不能改派结果。
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum SkyboxTarget { Scene(feathrise_scene_content::SceneId), Profile(String) }

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum TextureTarget { Surface(SurfaceTextureTarget), Mesh(u64), Skybox(SkyboxTarget) }

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum TextureKind { Surface, Skybox }

impl TextureTarget {
    pub(super) fn kind(&self) -> TextureKind {
        match self { Self::Surface(_) | Self::Mesh(_) => TextureKind::Surface, Self::Skybox(_) => TextureKind::Skybox }
    }
}

impl TextureKind {
    /// 后台目录和确认按钮用相同的文件规则，派生 IBL 不能成为新的主路径。
    pub(super) fn accepts(self, path: &str) -> bool {
        match self {
            Self::Surface => feathrise_editor_surface_model::types::is_surface_texture_path(Path::new(path)),
            Self::Skybox => {
                let path = path.to_ascii_lowercase();
                path.ends_with(".ktx2") && !path.ends_with("_diffuse.ktx2")
                    && !path.ends_with("_specular.ktx2") && !path.contains("..")
            }
        }
    }
}

pub(super) enum FilePicker {
    Animation(AnimationPicker),
    Glb(PathBuf),
    Relink { root: PathBuf, missing: String },
    Texture { root: PathBuf, target: TextureTarget },
    Project { launch_directory: PathBuf },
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
            (Self::Back, _) => "←", (Self::Forward, _) => "→", (Self::Up, _) => crate::ui::asset_icons::PARENT_DIRECTORY_GLYPH,
            (Self::Refresh, false) => "刷新", (Self::Refresh, true) => "Refresh",
            (Self::Minimize, _) => "—", (Self::Close, _) => "×",
            (Self::Maximize, false) => "最大化 / 还原", (Self::Maximize, true) => "Maximize / Restore",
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
