//! 桌面文件会话；浏览窗可关闭，文件任务及进程内剪贴板由独立服务持续持有。

use super::types::*;
use feathrise_editor_ui::localization::EditorLocale;
use super::messages::{CancelFileTask, OpenAnimationPicker};
use feathrise_editor_surface_model::types::OpenSurfaceTexturePicker;
use bevy::prelude::*;
use feathrise_editor_project_browser_model::file_operations::{ConflictPolicy, FileOperationProgress, FileOperationReceipt, FileOperationService, FileOperationSnapshot, FileSources};
use std::{path::PathBuf, sync::Arc};
use std::collections::VecDeque;
use feathrise_editor_animation_model::resources::AnimationDraftScan;
use feathrise_editor_project_browser_model::file_operations::{FileOperation, ReferencePreview, ReferenceUpdate};

/// 操作预检跨帧扫描草稿。窗口关闭也不能丢失提交前已冻结的引用与文件身份。
pub struct FilePreflight {
    pub operation: FileOperation,
    pub references: Option<ReferenceUpdate>,
    pub sources: Option<FileSources>,
    pub scan: AnimationDraftScan,
}

impl FilePreflight {
    pub fn new(operation: FileOperation, references: Option<ReferenceUpdate>) -> Self {
        let sources = match &operation {
            FileOperation::Move { sources, .. } | FileOperation::Delete { sources } => Some(sources.clone()),
            FileOperation::Rename { source, stamp, .. } => Some(FileSources::single(source.clone(), *stamp)),
            _ => None,
        };
        Self { operation, references, sources, scan: AnimationDraftScan::default() }
    }

    pub fn review(&self) -> Option<&Arc<ReferencePreview>> {
        match &self.references {
            Some(ReferenceUpdate::Confirm(review) | ReferenceUpdate::FilesOnly(review)) => Some(review),
            _ => None,
        }
    }
}

#[derive(Resource, Default)]
pub struct FixedFileSelection {
    pub directory: PathBuf,
    pub selected: FileSources,
    /// Enter 仅能开启按下时冻结且仍在同一目录快照中的单一行。
    pub row: Option<(u64, usize)>,
    pub keyboard_focused: bool,
    pub hovered: bool,
    pub hover_destination: Option<PathBuf>,
    pub asset_view: bool,
    pub asset_folder: String,
    pub loading: bool,
}

impl FixedFileSelection {
    /// 固定资产行显示真实整理选择；目录行可被右键选中，空白取消后不能仍显示旧预览高亮。
    pub fn asset_row_selected(&self, path: &str) -> Option<bool> {
        if !self.asset_view || self.directory.as_os_str().is_empty() { return None; }
        let relative = std::path::Path::new(path);
        if relative.parent() != Some(std::path::Path::new(&self.asset_folder)) { return None; }
        let name = relative.file_name()?;
        Some(self.selected.contains(&self.directory.join(name)))
    }
}

#[derive(Resource)]
pub struct FileManagerState {
    pub windows: Vec<FileWindow>,
    pub focused: Option<u64>,
    pub notice: String,
    pub bounds: Rect,
    pub movement_bounds: Rect,
    pub next_id: u64,
    pub context: u64,
    pub source_context: Option<u64>,
    pub project: Option<PathBuf>,
    pub asset_root: Option<PathBuf>,
    pub reference_reviews: VecDeque<Arc<ReferencePreview>>,
    pub reference_page: usize,
    pub allowed_roots: Vec<PathBuf>,
    pub clipboard: FileSources,
    pub clipboard_generation: u64,
    pub clipboard_through: u64,
    pub publish_clipboard: bool,
    pub pending_paste: Option<(PathBuf, ConflictPolicy)>,
    pub preflight: Option<FilePreflight>,
    pub cut: bool,
    pub gesture: Option<WindowGesture>,
    pub drag: Option<FileDrag>,
    pub prompt: Option<NamePrompt>,
    pub menu: Option<FileContextMenu>,
    pub hovered: bool,
    pub release_guard: bool,
    pub conflict: ConflictPolicy,
    pub snapshot: Option<FileOperationSnapshot>,
    pub operation_revision: u64,
    pub last_receipt: u64,
    pub suspended: bool,
    pub scene_blocked: bool,
}

impl Default for FileManagerState {
    fn default() -> Self {
        Self { windows: vec![], focused: None, notice: String::new(), bounds: Rect::from_corners(Vec2::new(8., 88.), Vec2::new(1200., 740.)), movement_bounds: Rect::from_corners(Vec2::new(8., 88.), Vec2::new(1200., 740.)), next_id: 1,
            context: 0, source_context: None, project: None, asset_root: None, reference_reviews: default(), reference_page: 0, allowed_roots: vec![], clipboard: default(), cut: false, clipboard_generation: 0, clipboard_through: 0,
            publish_clipboard: false, pending_paste: None, preflight: None, gesture: None,
            drag: None, prompt: None, menu: None, hovered: false, release_guard: false, conflict: ConflictPolicy::KeepBoth,
            snapshot: None, operation_revision: 0, last_receipt: 0, suspended: false, scene_blocked: true }
    }
}

impl FileManagerState {
    pub fn project_picker_id(&self) -> Option<u64> {
        self.windows.iter().find(|window| window.is_project_picker()).map(|window| window.id)
    }

    pub fn work_pending(world: &World) -> bool {
        // 粘贴已经受理，正在等待前次文件移动的回执。工程需保留到它提交并真正结束。
        world.get_resource::<Self>().is_some_and(|state| state.pending_paste.is_some() || state.preflight.is_some())
            || world.get_resource::<feathrise_editor_file_access::FileWriteReservations>().is_some_and(|writes| !writes.is_empty())
            || world.get_resource::<FileOperationService>().is_some_and(FileOperationService::is_busy)
    }

    pub fn service_context(&self) -> u64 { self.context }
    pub fn receipts(&self) -> impl DoubleEndedIterator<Item = &FileOperationReceipt> {
        self.snapshot.as_ref().map_or(&[][..], |snapshot| snapshot.completed.as_slice())
            .iter().filter(|receipt| receipt.context == self.context).map(Arc::as_ref)
    }
    #[cfg(any(test, feature = "test-support"))]
    pub fn set_snapshot_for_tests(&mut self, snapshot: FileOperationSnapshot) {
        self.snapshot = Some(snapshot);
    }

    pub fn active_task(&self) -> Option<&FileOperationProgress> {
        self.snapshot.as_ref()?.active.as_ref().filter(|task| task.context == self.context)
    }
    pub fn cancellable_task(&self) -> Option<CancelFileTask> {
        self.active_task().filter(|task| !task.cancel_requested)
            .map(|task| CancelFileTask { context: task.context, id: task.id })
    }
    pub fn blocks_status_details(&self) -> bool { self.prompt.is_some() || self.menu.is_some() }
    #[cfg(any(test, feature = "validation", feature = "test-support"))]
    pub fn context_menu_open(&self) -> bool { self.menu.is_some() }
    pub fn owns_mouse(&self) -> bool { self.hovered || self.gesture.is_some() || self.drag.as_ref().is_some_and(|drag| drag.dragging) || self.prompt.is_some() || self.menu.is_some() || self.release_guard }
    pub fn owns_keyboard(&self) -> bool { self.focused.is_some() || self.prompt.is_some() || self.menu.is_some() || self.release_guard }
    pub fn active(&self, id: u64) -> Option<&FileWindow> { self.windows.iter().find(|window| window.id == id) }
    pub fn active_mut(&mut self, id: u64) -> Option<&mut FileWindow> { self.windows.iter_mut().find(|window| window.id == id) }
    pub fn minimize(&mut self, select: impl Fn(&FileWindow) -> bool) {
        for window in self.windows.iter_mut().filter(|window| select(window)) {
            window.minimized = true;
            if self.focused == Some(window.id) { self.focused = None; }
        }
    }
    pub fn minimize_file_windows(&mut self) {
        self.minimize(|window| !window.is_picker());
    }
    pub fn raise(&mut self, id: u64) {
        if let Some(index) = self.windows.iter().position(|window| window.id == id) {
            let mut window = self.windows.remove(index);
            window.minimized = false; // 从已有入口重新激活窗口时，同时恢复显示和键盘焦点。
            self.windows.push(window);
            self.focused = Some(id);
        }
    }
    pub fn open(&mut self, path: PathBuf) {
        if self.windows.iter().filter(|window| !window.is_picker()).count() >= 8 {
            self.notice = "最多同时打开 8 个文件窗口，请先关闭一个窗口".into();
            return;
        }
        self.open_window(path, None);
    }
    pub fn open_animation_picker(&mut self, request: &OpenAnimationPicker) {
        if request.context != self.context || self.suspended || self.prompt.is_some() || self.menu.is_some() {
            return;
        }
        if let Some(window) = self.windows.iter().find(|window| window.animation_picker().is_some()) {
            let id = window.id;
            if window.animation_picker().is_some_and(|picker| picker.target == request.target) {
                self.raise(id);
                return;
            }
            self.close(id);
        }
        let picker = FilePicker::Animation(AnimationPicker { target: request.target.clone(), clip: None });
        self.open_window(request.directory.clone(), Some(picker));
    }
    pub fn open_glb_picker(&mut self, root: PathBuf) -> Option<u64> {
        if self.suspended || self.prompt.is_some() || self.menu.is_some() { return None; }
        if let Some(id) = self.windows.iter().find(|window| window.is_glb_picker()).map(|window| window.id) {
            self.close(id);
        }
        Some(self.open_window(root.clone(), Some(FilePicker::Glb(root))))
    }
    pub fn open_surface_texture_picker(&mut self, request: &OpenSurfaceTexturePicker) {
        self.open_texture_picker(TextureTarget::Surface(request.target), request.current_path.as_deref());
    }

    pub fn open_texture_picker(&mut self, target: TextureTarget, current_path: Option<&str>) -> bool {
        use std::path::{Component, Path};

        let Some(root) = self.asset_root.clone() else { return false; };
        if self.suspended || self.prompt.is_some() || self.menu.is_some() { return false; }
        if let Some(window) = self.windows.iter().find(|window|
            window.texture_target().is_some_and(|old| old.kind() == target.kind())) {
            let id = window.id;
            if window.texture_target() == Some(&target) {
                self.raise(id);
                return true;
            }
            self.close(id);
        }
        // 替换时从原贴图所在目录打开；新槽位直接从当前工程的资产根选图。
        let directory = current_path.map(Path::new)
            .filter(|path| path.components().all(|part| matches!(part, Component::Normal(_))))
            .and_then(Path::parent).map_or_else(|| root.clone(), |folder| root.join(folder));
        self.open_window(directory, Some(FilePicker::Texture { root, target }));
        true
    }

    pub fn close_stale_skybox_picker(&mut self, current: impl Fn(&SkyboxTarget) -> bool) {
        if let Some(window) = self.windows.iter().find(|window|
            matches!(window.texture_target(), Some(TextureTarget::Skybox(target)) if !current(target))) {
            self.close(window.id);
        }
    }

    pub fn close_stale_surface_texture_picker(&mut self, tab: Option<u64>) {
        if let Some(window) = self.windows.iter().find(|window| {
            window.surface_texture_target().is_some_and(|target| Some(target.tab) != tab)
        }) {
            self.close(window.id);
        }
    }

    pub fn open_relink_picker(&mut self, missing: &std::path::Path) {
        let Some(root) = self.asset_root.clone() else { return; };
        let Some(relative) = missing.strip_prefix(&root).ok().and_then(std::path::Path::to_str) else { return; };
        if self.suspended || self.prompt.is_some() || self.menu.is_some() || relative.is_empty() { return; }
        if let Some(id) = self.windows.iter().find(|w| w.relink_missing().is_some()).map(|w| w.id) { self.close(id); }
        self.open_window(root.clone(), Some(FilePicker::Relink { root, missing: relative.replace('\\', "/") }));
    }
    pub fn glb_picker_open(&self, id: u64) -> bool {
        self.active(id).is_some_and(FileWindow::is_glb_picker)
    }
    pub fn close_glb_picker(&mut self, id: u64) {
        if self.glb_picker_open(id) {
            self.close(id);
            self.release_guard = true;
        }
    }
    fn open_window(&mut self, path: PathBuf, picker: Option<FilePicker>) -> u64 {
        let id = self.next_id;
        self.next_id = self.next_id.wrapping_add(1).max(1);
        let size = Vec2::new(690., 460.).min(self.movement_bounds.size());
        let offset = (self.windows.len() % 5) as f32 * 26.;
        let rect = clamp_rect(Rect::from_corners(self.bounds.min + Vec2::splat(offset), self.bounds.min + Vec2::splat(offset) + size), self.movement_bounds);
        let location = FileLocation::Directory(path);
        self.windows.push(FileWindow { id, location: location.clone(), requested: location.clone(), rect, restored_rect: rect,
            minimized: false, maximized: false, entries: Default::default(), selection: Default::default(), history: vec![location], history_index: 0,
            first: 0, wheel_row_remainder: 0., loading: true, partial: false, error: None, filter: String::new(), revision: 1,
            picker, scanned_revision: 0, keep_scroll: false, force_refresh: false, refresh_after_scan: false, anchor: None, last_click: None });
        self.focused = Some(id);
        id
    }
    pub fn close(&mut self, id: u64) {
        if let Some(index) = self.windows.iter().position(|window| window.id == id) {
            let window = self.windows.remove(index);
            bevy::tasks::IoTaskPool::get().spawn(async move { drop(window); }).detach();
        }
        if self.focused == Some(id) {
            self.focused = self.windows.iter().rev().find(|window| !window.minimized).map(|window| window.id);
        }
        if self.gesture.as_ref().is_some_and(|gesture| gesture.window == id) {
            self.gesture = None;
        }
    }
    pub fn close_project_picker(&mut self) {
        if let Some(id) = self.project_picker_id() {
            self.close(id);
            self.release_guard = true;
        }
    }
    pub fn finish_animation_picker(&mut self, target: &ProjectMotionTarget) {
        if let Some(id) = self.animation_picker_id(|current| current == target) {
            self.close(id);
            self.release_guard = true;
        }
    }
    pub fn close_stale_animation_picker(&mut self, valid: impl Fn(&ProjectMotionTarget) -> bool) {
        if let Some(id) = self.animation_picker_id(|current| !valid(current)) {
            self.close(id);
        }
    }
    fn animation_picker_id(&self, matches: impl Fn(&ProjectMotionTarget) -> bool) -> Option<u64> {
        self.windows.iter().find_map(|window| {
            window.animation_picker().filter(|picker| matches(&picker.target)).map(|_| window.id)
        })
    }
    pub fn allow_directory(&mut self, path: PathBuf) {
        // 只接收扫描已成功的目录。访问父级后收拢已覆盖子根，避免搬走子目录后留下过期授权。
        if self.allowed_roots.iter().any(|root| path.starts_with(root)) { return; }
        self.allowed_roots.retain(|root| !root.starts_with(&path));
        if self.allowed_roots.len() < 32 {
            self.allowed_roots.push(path);
        }
    }
}

/// 工程入口在所在工作台打开共用文件窗，确认后交回原工程打开事务。
#[derive(bevy::ecs::system::SystemParam)]
pub struct ProjectPathPicker<'w> {
    files: Option<ResMut<'w, FileManagerState>>,
}

impl ProjectPathPicker<'_> {
    pub fn is_open(&self) -> bool {
        self.files.as_ref().is_some_and(|files| files.project_picker_id().is_some())
    }

    pub fn captures_input(&self) -> bool {
        self.is_open() || self.files.as_ref().is_some_and(|files| files.release_guard)
    }

    pub fn open(&mut self, initial: PathBuf, launch_directory: PathBuf) {
        let Some(files) = self.files.as_deref_mut() else { return; };
        if let Some(id) = files.project_picker_id() {
            files.raise(id);
        } else {
            files.open_window(initial, Some(FilePicker::Project { launch_directory }));
        }
    }

    pub fn close(&mut self) {
        if let Some(files) = self.files.as_deref_mut() {
            files.close_project_picker();
        }
    }
}

pub fn clamp_rect(rect: Rect, bounds: Rect) -> Rect {
    let size = rect.size().max(Vec2::new(360., 240.)).min(bounds.size().max(Vec2::splat(1.)));
    let minimum = rect.min.max(bounds.min).min((bounds.max - size).max(bounds.min));
    Rect::from_corners(minimum, minimum + size)
}

impl FileManagerState {
    pub fn progress_text(&self, locale: EditorLocale) -> Option<String> {
        // 状态栏只读文件服务的快照。已处理字节来自后台，取消等待真实回执。
        let english = locale == EditorLocale::English;
        if let Some(task) = self.active_task() {
            let label = if task.cancel_requested {
                if english { "Cancelling file task" } else { "正在取消文件任务" }
            } else { locale.editor_label(&task.label) };
            let items = if english { "items" } else { "项" };
            return Some(format!("{label} · {} {items} · {}", task.completed, bytes_label(task.bytes)));
        }
        let queued = self.snapshot.as_ref()?.queued.iter().filter(|task| task.context == self.context).count();
        (queued != 0).then(|| {
            if english { format!("File tasks queued: {queued}") } else { format!("文件任务排队中 · {queued} 项") }
        })
    }
}

pub fn bytes_label(bytes: u64) -> String {
    if bytes >= 1024 * 1024 * 1024 { format!("{:.1} GB", bytes as f64 / (1024. * 1024. * 1024.)) }
    else if bytes >= 1024 * 1024 { format!("{:.1} MB", bytes as f64 / (1024. * 1024.)) }
    else if bytes >= 1024 { format!("{:.1} KB", bytes as f64 / 1024.) }
    else { format!("{bytes} B") }
}
