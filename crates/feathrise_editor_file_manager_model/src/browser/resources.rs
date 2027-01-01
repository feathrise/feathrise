//! 每个文件窗口独立保存浏览语义；目录任务仍共享两个在途槽，不复制资产加载器。

use super::super::types::{
    FILE_LIST_CHROME_HEIGHT, FILE_LIST_PADDING, FILE_ROW_SLOTS, FileLocation, FileWindow, ProjectFileFilter,
};
use super::types::*;
use feathrise_editor_thumbnails_model::{TILE_GAP, TILE_HEIGHT};
use bevy::{prelude::*, tasks::Task};
use feathrise_editor_core::AssetBrowserViewMode;
use feathrise_editor_project_browser_model::{
    AnimationClipInfo, DirectoryAnimations, DirectoryWorker, EditorAssetEntry,
    browser::{BrowserScanProgress, BrowserSnapshot},
    file_operations::validate_relink_target,
};
use std::{
    collections::{BTreeMap, VecDeque},
    path::PathBuf,
    sync::{Arc, Mutex, atomic::AtomicBool},
};

pub struct BrowserSession {
    pub filter: BrowserFilter,
    pub view: AssetBrowserViewMode,
    pub worker: DirectoryWorker,
    pub root: Option<PathBuf>,
    pub assets: bool,
    pub entries: Arc<[EditorAssetEntry]>,
    pub animations: DirectoryAnimations,
    pub applied: u64,
    pub reveal: Option<(u64, String)>, // 收藏定位只随指定版本的目录请求发布，普通刷新不借用原文件。
    pub project_pages: VecDeque<ProjectPage>,
    pub invalidated_at: Option<u64>,
}

impl BrowserSession {
    pub fn new(view: AssetBrowserViewMode) -> Self {
        Self {
            filter: Default::default(),
            view,
            worker: Default::default(),
            root: Default::default(),
            assets: false,
            entries: Default::default(),
            animations: Default::default(),
            applied: 0,
            reveal: None,
            project_pages: VecDeque::new(),
            invalidated_at: None,
        }
    }
}

#[derive(Resource, Default)]
pub struct BrowserSessions {
    pub asset_root: Option<PathBuf>,
    pub sessions: BTreeMap<u64, BrowserSession>,
    pub tasks: Vec<BrowserScan>,
    pub revealed: Option<(u64, u64, usize)>, // 窗口、目录修订和已验证行号仅送出一次属性意图。
    pub popup: Option<BrowserPopup>,
    pub service: Option<ServiceHost>,
    /// 仅原服务当前实际挂载的前景窗口可以借用总鼠标门；普通场景输入仍被阻断。
    pub service_input: bool,
    pub service_pointer: bool,
    pub clip_intent: Option<(String, usize)>,
    pub release_window: Option<u64>, // 菜单关闭按压及最终释放帧不能再点中其后的原文件行。
}

impl BrowserSessions {
    pub fn filter(&self, id: u64) -> BrowserFilter {
        self.sessions.get(&id).map_or_else(BrowserFilter::default, |session| session.filter)
    }

    fn picker_asset<'a>(&'a self, window: &FileWindow) -> Option<(&'a BrowserSession, &'a str)> {
        let index = window.selected_picker_index()?;
        if window.entries.get(index)?.directory { return None; }
        let session = self.sessions.get(&window.id).filter(|session| session.applied == window.revision && session.assets)?;
        Some((session, &session.entries.get(index)?.asset_path))
    }

    pub fn picker_glb<'a>(&'a self, window: &FileWindow) -> Option<&'a str> {
        let (_, path) = self.picker_asset(window)?;
        (window.is_glb_picker() && std::path::Path::new(path).extension()
            .is_some_and(|extension| extension.eq_ignore_ascii_case("glb"))).then_some(path)
    }

    pub fn picker_texture<'a>(&'a self, window: &FileWindow) -> Option<&'a str> {
        let kind = window.texture_target()?.kind();
        let (_, path) = self.picker_asset(window)?;
        (kind.predicate())(path).then_some(path)
    }

    pub fn picker_replacement<'a>(&'a self, window: &FileWindow) -> Option<&'a str> {
        let missing = window.relink_missing()?;
        let (_, path) = self.picker_asset(window)?;
        // 这里只选择目录中的物理文件。井号可以属于文件名，子资产与控制器约束由引用事务核对。
        validate_relink_target(missing, path).ok().map(|_| path)
    }

    pub fn picker_clip<'a>(&'a self, window: &FileWindow) -> Option<(&'a str, &'a AnimationClipInfo)> {
        let picker = window.animation_picker()?;
        let (session, path) = self.picker_asset(window)?;
        let clips = session.animations.get(path)?;
        let slot = picker.clip.or_else(|| (clips.len() == 1).then_some(0))?;
        Some((path, clips.get(slot)?))
    }

    pub fn service_open(&self, id: u64) -> bool {
        self.service.as_ref().is_some_and(|host| host.window == id)
            || self.popup.as_ref().is_some_and(|popup| popup.window == id)
            || self.release_window == Some(id)
    }

    pub fn thumbnail_grid(&self, window: &FileWindow) -> Option<ThumbnailGrid> {
        self.sessions
            .get(&window.id)
            .filter(|session| session.view == AssetBrowserViewMode::Thumbnails)
            .map(|_| ThumbnailGrid::new(window.rect.size(), window.entries.len()))
    }

    pub fn accepts_service_input(&self) -> bool {
        self.service.is_some() && self.service_input
    }
    pub fn accepts_service_mouse(&self) -> bool {
        self.service.is_some() && self.service_pointer
    }
    pub fn shortcut_window(&self) -> Option<u64> {
        self.service.as_ref().filter(|host| !host.search()).map(|host| host.window)
    }
    pub fn search_window(&self) -> Option<u64> {
        self.service.as_ref().filter(|host| host.search()).map(|host| host.window)
    }
    pub fn shortcut_recent(&self) -> Option<bool> {
        self.service.as_ref().filter(|host| !host.search()).map(|host| host.action == BrowserAction::Recent)
    }
    pub fn asset_path(&self, window: u64, index: usize) -> Option<&str> {
        let session = self
            .sessions
            .get(&window)
            .filter(|session| session.assets)?;
        let entry = session
            .entries
            .get(index)
            .filter(|entry| !entry.is_directory)?;
        Some(&entry.asset_path)
    }
    pub fn current_service_folder(
        &self,
        state: &super::super::resources::FileManagerState,
    ) -> Option<String> {
        let id = self.search_window()?;
        let session = self.sessions.get(&id).filter(|session| session.assets)?;
        let window = state.windows.iter().find(|window| window.id == id)?;
        let path = feathrise_editor_project_browser_model::file_operations::platform_path(window.location.directory()?);
        let root = feathrise_editor_project_browser_model::file_operations::platform_path(session.root.as_deref()?);
        Some(
            path.strip_prefix(root)
                .ok()?
                .to_string_lossy()
                .replace('\\', "/"),
        )
    }

    pub fn accepts_clip(&self, path: &str, index: usize) -> bool {
        self.clip_intent
            .as_ref()
            .is_some_and(|(wanted, wanted_index)| wanted == path && *wanted_index == index)
    }

    #[cfg(feature = "validation")]
    pub fn validation_view(&self, window: u64) -> Option<AssetBrowserViewMode> {
        self.sessions.get(&window).map(|session| session.view)
    }
}

#[derive(Clone, Copy)]
pub struct ThumbnailGrid {
    pub width: f32,
    columns: usize,
    rows: usize,
}

impl ThumbnailGrid {
    const CARD_WIDTH: f32 = 136.;
    pub const ROW_PITCH: f32 = TILE_HEIGHT + TILE_GAP;

    fn new(size: Vec2, count: usize) -> Self {
        let width = (size.x - 2. * (1. + FILE_LIST_PADDING)).max(1.); // 每侧 1px 窗框及正文内边距。
        let height = (size.y - FILE_LIST_CHROME_HEIGHT).max(0.);
        let grid = Self::for_viewport(width, height);
        // 溢出时以扣除公共滑块的宽度排卡，避免最后一列被裁切。
        if count > grid.capacity() {
            Self::for_viewport((width - feathrise_editor_ui::EditorScrollArea::THICKNESS).max(1.), height)
        } else { grid }
    }

    fn for_viewport(width: f32, height: f32) -> Self {
        // 放宽窗口增加整列，剩余宽度留在右侧。整行分页也必须容纳在现有行池内。
        let columns = (((width + TILE_GAP) / (Self::CARD_WIDTH + TILE_GAP)) as usize)
            .clamp(1, FILE_ROW_SLOTS);
        let rows = (((height + TILE_GAP) / Self::ROW_PITCH) as usize)
            .clamp(1, FILE_ROW_SLOTS / columns);
        Self { width: width.min(Self::CARD_WIDTH), columns, rows }
    }

    pub fn offset(self, slot: usize) -> Vec2 {
        Vec2::new(
            FILE_LIST_PADDING + (slot % self.columns) as f32 * (self.width + TILE_GAP),
            (slot / self.columns) as f32 * Self::ROW_PITCH,
        )
    }

    pub fn capacity(self) -> usize { self.columns * self.rows }

    pub fn columns(self) -> usize { self.columns }

    fn last_row(self, entry_count: usize) -> usize {
        entry_count.div_ceil(self.columns).saturating_sub(self.rows)
    }

    pub fn clamp_first(self, entry_count: usize, first: usize) -> usize {
        // 把收藏定位和缩放后的起点对齐到整行，最后一行可以不足一整列。
        (first / self.columns).min(self.last_row(entry_count)) * self.columns
    }

    pub fn scroll(self, window: &mut FileWindow, lines: f32, pixels: f32) {
        // 100% 时一档滚一行。触控板像素按卡片行距换算后共用整行累计。
        window.scroll_rows(lines + pixels / Self::ROW_PITCH, self.columns, self.last_row(window.entries.len()));
    }
}

pub struct BrowserScan {
    pub window: u64,
    pub revision: u64,
    pub context: u64,
    pub requested: FileLocation,
    pub cancelled: Arc<AtomicBool>,
    pub progress: Option<Arc<Mutex<BrowserScanProgress>>>,
    pub task: Task<Result<BrowserSnapshot, String>>,
}

#[test]
fn relink_picker_accepts_hash_in_glb_name_and_still_rejects_wrong_file_type() {
    check_relink_picker("区#1/门 #2.glb", [true, false, false]);
    check_relink_picker("区#1/树.gltf", [true, false, true]);
}

#[cfg(test)]
fn check_relink_picker(missing: &str, expected: [bool; 3]) {
    use feathrise_editor_project_browser_model::file_operations::{FileDirectory, FileEntry};
    let root = PathBuf::from("assets");
    let mut files = crate::resources::FileManagerState::default();
    files.asset_root = Some(root.clone());
    files.open_relink_picker(&root.join(missing));
    let window = &mut files.windows[0];
    let names = ["新门 #3.GLB", "树#2.png", "树#2.GLTF"];
    window.loading = false;
    window.entries = Arc::new(FileDirectory::new(&root, names.map(|name| FileEntry {
        path: root.join(name), name: name.into(), directory: false, bytes: 1,
    }).into()));
    let mut browser = BrowserSessions::default();
    let mut session = BrowserSession::new(default());
    session.assets = true;
    session.applied = window.revision;
    session.entries = names.map(|name| EditorAssetEntry {
        asset_path: name.into(), display_name: name.into(), is_directory: false, kind: default(), metadata: default(),
    }).into();
    browser.sessions.insert(window.id, session);
    for (index, accepts) in expected.into_iter().enumerate() {
        window.anchor = Some(index);
        window.selection.select(&window.entries, index..index + 1, false);
        assert_eq!(browser.picker_replacement(window), accepts.then_some(names[index]));
    }
}

/// 目录页记住实际展示过的行和产生它们的任务。导航只切换前台页，同一查询可接回仍在运行的任务。
pub struct ProjectPage {
    pub context: u64,
    pub location: FileLocation,
    pub filter: ProjectFileFilter,
    pub filename: String,
    pub ticket: u64,
    pub snapshot: Option<BrowserSnapshot>,
    pub complete: bool,
}

impl ProjectPage {
    pub fn matches(&self, context: u64, window: &FileWindow, filter: BrowserFilter) -> bool {
        self.context == context && filter == BrowserFilter::Project(self.filter) && self.filename == window.filter
            && (self.location == window.requested || self.snapshot.as_ref().and_then(|s| s.root.as_deref())
                .is_some_and(|root| window.requested.directory() == Some(root)))
    }
}
