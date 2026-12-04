//! 浮窗与固定文件栏复用真实分类、GLB 元数据缓存和目录监听；全桌面仍只有两个目录 IO 槽。

use super::{
    browser::{
        BrowserFilter, BrowserSessions,
        resources::{BrowserRows, BrowserScan, BrowserScanProgress, BrowserSession, BrowserSnapshot, ProjectPage},
    },
    resources::FileManagerState,
    types::{FILE_HISTORY_LIMIT, FileEntry, FileLocation, FilePicker, FileWindow, ProjectFileFilter},
};
use crate::ui::{asset_shortcuts::AssetVisited, external_files::platform_path};
use bevy::{
    prelude::*,
    tasks::{IoTaskPool, futures::check_ready},
};
use feathrise_editor_project_browser_model::{
    AssetTypeFilter, DirectoryFilters, DirectoryOperations, DirectoryQuery, DirectorySnapshot, DirectoryWorker, FolderScope,
    file_operations::{FileDirectory, FileSources},
};
use std::{path::{Path, PathBuf}, sync::{Arc, Mutex, atomic::{AtomicBool, Ordering}}};

#[derive(Clone, Copy, PartialEq, Eq)]
enum ScanMode {
    Files,
    AssetPicker,
    SurfaceTextures,
    ProjectPicker(ProjectFileFilter),
}

pub(super) fn start(
    mut state: ResMut<FileManagerState>,
    mut browsers: ResMut<BrowserSessions>,
    operations: Option<Res<DirectoryOperations>>,
    settings: Option<Res<feathrise_editor_core::EditorSettings>>,
    host: Option<Res<crate::workbench::WorkbenchModel>>,
) {
    let Some(operations) = operations else {
        return;
    };
    browsers.asset_root = match host.as_ref() {
        Some(host) => host.asset_root.clone(), // 宿主显式没有工程时，不能浏览编辑器自身同名资产。
        None => Some(feathrise_editor_core::workspace_asset_root()),
    };
    let stale: Vec<_> = browsers
        .sessions
        .keys()
        .copied()
        .filter(|id| !state.windows.iter().any(|window| window.id == *id))
        .collect();
    for id in stale {
        if let Some(session) = browsers.sessions.remove(&id) {
            IoTaskPool::get()
                .spawn(async move {
                    drop(session);
                })
                .detach();
        }
    }
    let view = settings.as_ref().map_or(
        feathrise_editor_core::AssetBrowserViewMode::List,
        |settings| settings.asset_browser_view_mode,
    );
    let context = state.context;
    let browsers = &mut *browsers;
    for window in &mut state.windows {
        let session = browsers
            .sessions
            .entry(window.id)
            .or_insert_with(|| {
                let mut session = BrowserSession::new(view);
                if window.is_project_picker() { session.filter = BrowserFilter::Project(ProjectFileFilter::Feathrise); }
                if window.animation_picker().is_some() { session.filter = BrowserFilter::Asset(AssetTypeFilter::Animation); }
                if window.is_glb_picker() { session.filter = BrowserFilter::Asset(AssetTypeFilter::Glb); }
                if window.surface_texture_target().is_some() {
                    session.filter = BrowserFilter::Asset(AssetTypeFilter::Image);
                    session.view = feathrise_editor_core::AssetBrowserViewMode::Thumbnails;
                }
                session
            });
        session.worker.ensure(*operations);
        let revealing = session.reveal.as_ref().is_some_and(|(revision, _)| *revision == window.revision);
        if session.worker.take_changed() && !revealing {
            window.refresh_after_scan = true;
        }
        if window.refresh_after_scan && !window.loading {
            window.refresh();
        }
        if window.is_project_picker() && window.scanned_revision != window.revision {
            if window.force_refresh {
                if session.invalidated_at != Some(window.revision) {
                    // 同一实体目录可通过联接或映射盘浏览。F5 作废本窗各入口的显示列表，
                    // 工作器仍按真实路径只重查刷新子树，其他分支的发现结果继续复用。
                    retire(std::mem::take(&mut session.project_pages));
                    for task in browsers.tasks.iter().filter(|task| task.window == window.id) {
                        task.cancelled.store(true, Ordering::Relaxed);
                    }
                    session.invalidated_at = Some(window.revision);
                }
            } else if let Some(index) = session.project_pages.iter().position(|p| p.matches(context, window, session.filter)) {
                let page = session.project_pages.remove(index).unwrap();
                if session.applied != window.revision && let Some(snapshot) = &page.snapshot {
                    let requested = window.requested.clone();
                    retire(apply(window, session, &requested, snapshot.clone(), page.complete));
                }
                if page.complete || browsers.tasks.iter().any(|scan| scan.window == window.id
                    && scan.revision == page.ticket && !scan.cancelled.load(Ordering::Relaxed)) {
                    window.scanned_revision = window.revision;
                }
                session.project_pages.push_back(page);
            }
        }
    }
    let project_root = state.project.clone();
    if state.windows.is_empty() { return; }
    // 小规格机器可能只给 IO 池一个线程，冷目录必须能让仍在递归的后台页让出这个线程。
    let slots = IoTaskPool::get().thread_num().clamp(1, 2);
    if browsers.tasks.len() >= slots && state.windows.iter().any(|window| window.revision != window.scanned_revision)
        && !browsers.tasks.iter().any(|scan| scan.cancelled.load(Ordering::Relaxed)) {
        // 槽位已满时，任一窗口的冷请求都优先于已经离开的一页。
        if let Some(background) = browsers.tasks.iter().find(|scan| {
            let Some(window) = state.active(scan.window) else { return false; };
            let Some(session) = browsers.sessions.get(&scan.window) else { return false; };
            session.project_pages.iter().any(|page| page.ticket == scan.revision && !page.matches(context, window, session.filter))
        }) { background.cancelled.store(true, Ordering::Relaxed); }
    }
    for window in state.windows.iter_mut().filter(|window| window.revision != window.scanned_revision) {
        // 工程窗允许父子两个查询各用一槽。第三个未读目录优先于后台页，旧任务实际退出前仍占原槽。
        if browsers.tasks.len() >= slots { break; }
        if !window.is_project_picker() && browsers.tasks.iter().any(|scan| scan.window == window.id) { continue; }
        let id = window.id;
        let revision = window.revision;
        let initial_fallback = match window.picker.as_ref() {
            Some(FilePicker::Project { launch_directory }) if window.scanned_revision == 0 => Some(launch_directory.clone()),
            _ => None,
        };
        window.scanned_revision = revision;
        let requested = window.requested.clone();
        let selection = window.selection.clone();
        let session = browsers.sessions.get_mut(&id).expect("已为每个窗口建立会话");
        if session.reveal.as_ref().is_some_and(|(ticket, _)| *ticket != revision) {
            session.reveal = None; // 用户已导航或修改筛选，旧定位不参与新快照。
        }
        let reveal = session.reveal.as_ref().map(|(_, path)| path.clone());
        let refresh = window.force_refresh || !window.is_project_picker();
        let worker = session.worker.clone();
        let filters = DirectoryFilters {
            kind: session.filter.asset_type(),
            filename: window.filter.clone(),
        };
        let mode = match (window.picker.as_ref(), session.filter) {
            (Some(FilePicker::Project { .. }), BrowserFilter::Project(filter)) => ScanMode::ProjectPicker(filter),
            (Some(FilePicker::SurfaceTexture { .. }), _) => ScanMode::SurfaceTextures,
            (Some(_), _) => ScanMode::AssetPicker,
            (None, _) => ScanMode::Files,
        };
        let picker_root = window.picker_asset_root().map(std::path::Path::to_path_buf);
        // 工程选择允许跨工程浏览，即使当前打开的工程刚好覆盖该目录。
        let mut resumed_rows = None;
        let (project, asset_root) = if let ScanMode::ProjectPicker(filter) = mode {
            if let Some(page) = session.project_pages.iter_mut().find(|p| p.matches(context, window, session.filter)) {
                page.ticket = revision;
                resumed_rows = page.snapshot.as_ref().map(|snapshot| Arc::clone(&snapshot.files));
            } else {
                if session.project_pages.len() == FILE_HISTORY_LIMIT { retire(session.project_pages.pop_front()); }
                session.project_pages.push_back(ProjectPage { context, location: requested.clone(), filter,
                    filename: window.filter.clone(), ticket: revision, snapshot: None, complete: false });
            }
            (None, None)
        } else {
            (project_root.clone(), picker_root.or_else(|| browsers.asset_root.clone()))
        };
        let cancelled = Arc::new(AtomicBool::new(false));
        let worker_cancelled = Arc::clone(&cancelled);
        // 工作器只保留最新的中途目录，窗口掉帧也不会积压累积快照或在后台另占扫描槽。
        let progress = if requested.directory().is_some()
            && matches!(mode, ScanMode::ProjectPicker(ProjectFileFilter::Feathrise | ProjectFileFilter::Rust))
        {
            Some(Arc::new(Mutex::new(BrowserScanProgress::default())))
        } else {
            None
        };
        let progress_out = progress.clone();
        let location = requested.clone();
        let task = IoTaskPool::get().spawn(async move {
            if worker_cancelled.load(Ordering::Relaxed) {
                return Err("目录扫描已取消".into());
            }
            match location {
                FileLocation::Directory(path) => {
                    let path = if let Some(fallback) = initial_fallback {
                        project_start_directory(&path, &fallback)?
                    } else {
                        path
                    };
                    directory(&path, project, asset_root, worker, context, filters, selection,
                        reveal.as_deref(), mode, refresh, &worker_cancelled, progress_out, resumed_rows)
                }
                FileLocation::Drives => drive_list(),
            }
        });
        browsers.tasks.push(BrowserScan { window: id, revision, context, requested, cancelled, progress, task });
    }
}

pub(super) fn poll(
    mut state: ResMut<FileManagerState>,
    mut browsers: ResMut<BrowserSessions>,
    mut visits: Option<ResMut<Messages<AssetVisited>>>,
) {
    let mut index = 0;
    let browsers = &mut *browsers;
    while index < browsers.tasks.len() {
        let scan = &mut browsers.tasks[index];
        let window = state.active(scan.window).filter(|_| scan.context == state.context);
        let session = browsers.sessions.get(&scan.window);
        let page_index = session.and_then(|session| session.project_pages.iter().position(|page|
            page.ticket == scan.revision && page.context == scan.context));
        let current = window.is_some_and(|window| {
            if let (Some(index), Some(session)) = (page_index, session) {
                session.project_pages[index].matches(state.context, window, session.filter)
                    && (!window.force_refresh || window.revision == scan.revision)
            } else { window.revision == scan.revision && window.requested == scan.requested }
        });
        // 仍属于这个浮窗的目录查询可以在后台完成，返回时直接使用同一份结果。
        if window.is_none() || (!current && page_index.is_none()) {
            scan.cancelled.store(true, Ordering::Relaxed);
        }
        let valid = !scan.cancelled.load(Ordering::Relaxed);
        let completion = check_ready(&mut scan.task);
        let mailbox = if completion.is_none() && valid { scan.progress.clone() } else { None };
        let mut progress = mailbox.as_ref().and_then(|mailbox| mailbox.try_lock().ok())
            .filter(|progress| progress.retired.is_none());
        let result = if let Some(result) = completion {
            Some((result, true))
        } else {
            progress.as_mut().and_then(|progress| progress.latest.take()).map(|snapshot| (Ok(snapshot), false))
        };
        let Some((result, finished)) = result else {
            index += 1;
            continue;
        };
        let (id, requested) = (scan.window, scan.requested.clone());
        let pending = if finished {
            browsers.tasks.swap_remove(index).progress
        } else {
            index += 1;
            None
        };
        if !valid {
            retire((result, pending));
            continue;
        }
        let mut session = browsers.sessions.get_mut(&id);
        let mut previous_page = None;
        if let (Some(session), Some(i)) = (session.as_deref_mut(), page_index) {
            match &result {
                Ok(snapshot) => {
                    let page = &mut session.project_pages[i];
                    page.complete = finished;
                    if finished && let Some(root) = &snapshot.root {
                        // 起始地址失效时只缓存实际打开的父目录，之后手输原地址仍会重新校验。
                        page.location = FileLocation::Directory(root.clone());
                    }
                    previous_page = page.snapshot.replace(snapshot.clone());
                }
                Err(_) => retire(session.project_pages.remove(i)), // 再次进入失败目录时允许重试。
            }
        }
        if !current {
            if let Some(progress) = &mut progress { progress.retired = Some((None, previous_page)); }
            else { retire((previous_page, pending)); }
            continue; // 此结果已由自己的目录页持有，前台地址与行不变。
        }
        let focused = state.focused == Some(id);
        let visible = !state.suspended;
        let window = state.active_mut(id).unwrap();
        let picker = window.is_picker();
        window.scanned_revision = window.revision;
        match result {
            Ok(snapshot) => {
                let Some(session) = session else { retire((snapshot, pending)); continue; };
                session.reveal = None;
                // 只记录真正进入并成功采用的资产子目录，目录刷新与单文件定位不会生成重复目录访问。
                if visible && !picker && !window.minimized && (session.applied == 0 || window.location != requested)
                    && snapshot.reveal_index.is_none()
                    && let (Some(path), Some(visits)) = (&snapshot.asset_folder, visits.as_mut())
                {
                    visits.write(AssetVisited { path: path.clone(), is_directory: true });
                }
                if focused && !window.minimized && let Some(index) = snapshot.reveal_index {
                    browsers.revealed = Some((id, window.revision, index));
                }
                let old = apply(window, session, &requested, snapshot, finished);
                if let Some(progress) = &mut progress {
                    progress.retired = Some((Some(old), previous_page));
                } else {
                    retire((old, previous_page, pending));
                }
                if !picker && let FileLocation::Directory(path) = requested { state.allow_directory(path); }
            }
            Err(error) => {
                if let Some(session) = session { session.reveal = None; }
                // 读取错误属于当前目录请求，保留此前已经采用的目录及选择。
                window.error = Some(error);
                window.loading = false;
                window.force_refresh = false;
                window.partial = false;
                if let Some(pending) = pending { retire(pending); }
            }
        }
    }
}

/// 内存中的目录页和刚读到的目录走同一份投影，更新发生在本帧呈现行之前。
fn apply(window: &mut FileWindow, session: &mut BrowserSession, requested: &FileLocation,
    snapshot: BrowserSnapshot, finished: bool) -> BrowserRows {
    if window.is_project_picker() && let Some(root) = &snapshot.root {
        let directory = FileLocation::Directory(platform_path(root));
        if finished { window.requested.clone_from(&directory); }
        window.history[window.history_index].clone_from(&directory);
        window.location = directory;
    } else {
        window.location = requested.clone();
    }
    let restored = |index| window.entries.get(index).and_then(|entry: &FileEntry| snapshot.files.index_of(&entry.path));
    let (first, anchor) = if let Some(index) = snapshot.reveal_index {
        (index, Some(index))
    } else if window.keep_scroll || window.partial {
        let first = if (window.partial || !finished) && window.first == 0 { 0 }
            else { restored(window.first).unwrap_or(window.first.min(snapshot.files.len().saturating_sub(1))) };
        (first, window.anchor.and_then(restored))
    } else { (0, None) };
    window.selection = if window.partial {
        // 后续批次按实际路径重绑用户刚选中的工程行。
        let mut selection = FileSources::default();
        if let Some(index) = window.selection.first().and_then(|path| snapshot.files.index_of(path)) {
            selection.select(&snapshot.files, index..index + 1, false);
        }
        selection
    } else { snapshot.selection };
    window.first = first;
    window.anchor = anchor;
    window.error = None;
    window.loading = !finished;
    window.partial = !finished;
    if finished { window.force_refresh = false; }
    session.root = snapshot.root;
    session.assets = snapshot.assets;
    session.applied = window.revision;
    (std::mem::replace(&mut window.entries, snapshot.files), std::mem::replace(&mut session.entries, snapshot.entries),
        std::mem::replace(&mut session.animations, snapshot.animations))
}

fn retire(data: impl Send + 'static) {
    IoTaskPool::get().spawn(async move { drop(data); }).detach();
}

fn project_start_directory(initial: &Path, fallback: &Path) -> Result<PathBuf, String> {
    [initial, fallback, Path::new(".")].into_iter()
        .filter(|path| !path.as_os_str().is_empty())
        .filter_map(|path| std::path::absolute(path).ok())
        .find_map(|path| path.ancestors().find(|directory| directory.is_dir()).map(Path::to_path_buf))
        .ok_or_else(|| "找不到可浏览的起始目录".into())
}

#[cfg(windows)]
fn drive_list() -> Result<BrowserSnapshot, String> {
    // 只读取系统盘符位图，不逐盘访问介质或网络。进入某个盘符时才发起真实目录读取。
    let mask = unsafe { windows_sys::Win32::Storage::FileSystem::GetLogicalDrives() };
    if mask == 0 {
        return Err(format!("无法读取磁盘列表：{}", std::io::Error::last_os_error()));
    }
    let entries = (b'A'..=b'Z').enumerate()
        .filter(|(index, _)| mask & (1 << *index) != 0)
        .map(|(_, letter)| {
            let name = format!("{}:\\", char::from(letter));
            FileEntry { path: PathBuf::from(&name), name, directory: true, bytes: 0 }
        }).collect();
    Ok(BrowserSnapshot {
        root: None,
        assets: false,
        asset_folder: None,
        files: Arc::new(FileDirectory::new(Path::new(""), entries)),
        entries: Default::default(),
        animations: Default::default(),
        selection: Default::default(),
        reveal_index: None,
    })
}

#[cfg(not(windows))]
fn drive_list() -> Result<BrowserSnapshot, String> {
    Err("当前系统没有 Windows 盘符列表".into())
}

fn directory(
    path: &PathBuf,
    project: Option<PathBuf>,
    asset_root: Option<PathBuf>,
    worker: DirectoryWorker,
    context: u64,
    filters: DirectoryFilters,
    selection: FileSources,
    reveal: Option<&str>,
    mode: ScanMode,
    refresh: bool,
    cancelled: &AtomicBool,
    progress: Option<Arc<Mutex<BrowserScanProgress>>>,
    mut resumed_rows: Option<Arc<FileDirectory>>,
) -> Result<BrowserSnapshot, String> {
    if !path.is_absolute() {
        return Err("目录地址必须为绝对路径".into());
    }
    let project_picker = matches!(mode, ScanMode::ProjectPicker(_));
    let requested = if project_picker {
        // 工程选择保留联接和映射盘符，由目录工作器解析真实路径，只做一次文件系统校验。
        path.clone()
    } else {
        let metadata = std::fs::symlink_metadata(path)
            .map_err(|error| format!("无法打开 {}：{error}", path.display()))?;
        if metadata.file_type().is_symlink() {
            return Err("请直接打开真实目录，文件窗口不跟随目录符号链接".into());
        }
        path.canonicalize().map_err(|error| error.to_string())?
    };
    let asset_root = asset_root.and_then(|root| root.canonicalize().ok());
    let project = project.and_then(|root| root.canonicalize().ok());
    let assets = asset_root
        .as_ref()
        .is_some_and(|root| requested.starts_with(root));
    if matches!(mode, ScanMode::AssetPicker | ScanMode::SurfaceTextures) && !assets {
        return Err("请选择当前工程资产目录内的文件".into());
    }
    if reveal.is_some() && !assets {
        return Err("定位目标所在目录不属于当前工程资产根".into());
    }
    let root = if assets {
        asset_root.clone().unwrap()
    } else {
        project
            .filter(|root| requested.starts_with(root))
            .unwrap_or_else(|| requested.clone())
    };
    let folder = requested
        .strip_prefix(&root)
        .map_err(|error| error.to_string())?
        .to_string_lossy()
        .replace('\\', "/");
    let scan_root = if project_picker { path.clone() } else { root.clone() };
    // 中途与最终目录共用投影，工程窗始终保留实际导航时的联接和映射盘符。
    let browser_root = if project_picker { platform_path(path) } else { root };
    let directory_key = if project_picker { &browser_root } else { &requested };
    let prepare = |mut snapshot: DirectorySnapshot| -> Result<BrowserSnapshot, String> {
        if mode == ScanMode::SurfaceTextures {
            // 地表作者派生器只接受可解码的纹理，其他格式继续保留目录导航。
            snapshot.entries.retain(|entry| entry.is_directory
                || feathrise_editor_surface_model::types::is_surface_texture_path(Path::new(&entry.asset_path)));
        }
        // 排序后的定位和目录索引都在同一个 IO 任务生成。
        let reveal_index = reveal.map(|path| {
            snapshot.entries.iter().position(|entry| !entry.is_directory && entry.asset_path == path)
                .ok_or_else(|| format!("资产定位失败：找不到 assets/{path}"))
        }).transpose()?;
        let files = Arc::new(FileDirectory::with_stamps(directory_key, snapshot.entries.iter().map(|entry| {
            (FileEntry {
                path: platform_path(&browser_root.join(&entry.asset_path)),
                name: entry.display_name.clone(),
                directory: entry.is_directory,
                bytes: entry.metadata.bytes,
            }, entry.metadata.stamp)
        })));
        let selection = if let Some(index) = reveal_index {
            let mut selected = FileSources::default();
            selected.select(&files, index..index + 1, false);
            selected
        } else {
            selection.rebind(files.clone())
        };
        Ok(BrowserSnapshot {
            root: Some(browser_root.clone()),
            assets,
            asset_folder: (assets && !folder.is_empty()).then(|| folder.clone()),
            files,
            entries: snapshot.entries.into(),
            animations: snapshot.animations,
            selection,
            reveal_index,
        })
    };
    let query = DirectoryQuery {
        context,
        scope: match mode {
            ScanMode::ProjectPicker(filter) => FolderScope::ProjectDiscovery { manifest_names: filter.manifest_names() },
            _ if assets => FolderScope::Assets,
            _ => FolderScope::ProjectFiles,
        },
        asset_root: asset_root.as_deref(),
        filters: &filters,
        reveal_file: reveal,
        refresh,
        watch_folder: false,
        cancelled: Some(cancelled),
    };
    let snapshot = if let Some(progress) = progress {
        worker.scan_with_progress(scan_root, folder.clone(), query, &mut |snapshot| {
            if cancelled.load(Ordering::Relaxed) || resumed_rows.as_ref().is_some_and(|rows| rows.len() > snapshot.entries.len()) { return; }
            let Ok(snapshot) = prepare(snapshot) else { return; };
            // 恢复查找时遍历次序可能不同。新批次覆盖已显示路径后才接替旧页，此后同一轮的行只增不减。
            if resumed_rows.as_ref().is_some_and(|rows| rows.iter().any(|row| snapshot.files.index_of(&row.path).is_none())) { return; }
            resumed_rows = None;
            // 只在交换所有权时持锁，释放大型快照始终在后台锁外执行。
            let (retired, previous) = {
                let mut progress = progress.lock().unwrap();
                (progress.retired.take(), progress.latest.replace(snapshot))
            };
            drop((retired, previous));
        })
    } else {
        worker.scan(scan_root, folder.clone(), query)
    }?;
    prepare(snapshot)
}
