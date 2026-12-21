//! 文件窗状态的边界回归；真实按钮、后台文件和 GPU 由显式 validation 场景验证。

use feathrise_editor_project_browser_model::browser::{BrowserScanProgress, BrowserSnapshot};
use super::{browser::{BrowserSessions, resources::BrowserScan}, resources::{FileManagerState, clamp_rect}, types::{FileDrag, FileEntry, FileLocation}};
use bevy::prelude::*;
use feathrise_editor_project_browser_model::file_operations::FileDirectory;
use std::{path::{Path, PathBuf}, sync::{Arc, Mutex, atomic::{AtomicBool, Ordering}}};

#[test]
fn external_file_press_keeps_original_browser_click_until_drag_threshold() {
    let mut state = FileManagerState::default();
    state.drag = Some(FileDrag { sources: vec![PathBuf::from("C:/fixture/a.txt")].into(), origin: Vec2::ZERO, position: Vec2::ZERO, copy: false, destination: None, dragging: false });
    assert!(!state.owns_mouse(), "固定文件行普通点击继续交给原预览和目录导航");
    state.drag.as_mut().unwrap().dragging = true;
    assert!(state.owns_mouse(), "越过阈值后直到释放都归文件拖放");
    state.drag = None;
    state.release_guard = true;
    assert!(state.owns_mouse(), "拖放松手帧不能对场景重复放置");
}

#[test]
fn directory_history_and_selection_are_independent_per_window() {
    let mut state = FileManagerState::default();
    state.open(PathBuf::from("C:/fixture/source"));
    state.open(PathBuf::from("C:/fixture/target"));
    state.windows[0].selection = vec![PathBuf::from("C:/fixture/source/a.txt")].into();
    state.windows[0].navigate(PathBuf::from("C:/fixture/source/nested"), true);
    assert_eq!(state.windows[0].history_index, 1);
    assert_eq!(state.windows[1].history_index, 0);
    assert!(state.windows[1].selection.is_empty());
    let second = state.windows[1].id;
    state.raise(state.windows[0].id);
    assert_eq!(state.windows[0].id, second, "前后顺序改变不能重置另一个窗口路径");
    assert_eq!(state.windows[0].location.directory(), Some(Path::new("C:/fixture/target")));
}

#[test]
fn reopen_surface_texture_picker_restores_the_same_window_and_slot() {
    use feathrise_editor_surface_model::types::{OpenSurfaceTexturePicker, SurfaceTextureField, SurfaceTextureTarget};

    let mut state = FileManagerState::default();
    state.asset_root = Some(PathBuf::from("C:/fixture/assets"));
    let request = OpenSurfaceTexturePicker {
        target: SurfaceTextureTarget { tab: 7, field: SurfaceTextureField::Normal },
        current_path: Some("textures/normal.png".into()),
    };
    state.open_surface_texture_picker(&request);
    let id = state.focused.expect("选择图片应激活对应文件窗");
    state.minimize(|window| window.id == id);
    state.open_surface_texture_picker(&request);

    assert_eq!(state.windows.len(), 1);
    assert_eq!(state.focused, Some(id));
    let window = &state.windows[0];
    assert!(!window.minimized);
    assert_eq!(window.surface_texture_target(), Some(request.target));
    assert_eq!(window.location.directory(), Some(Path::new("C:/fixture/assets/textures")));
}

#[test]
fn resized_desktop_keeps_full_normal_window_inside_current_bounds() {
    let bounds = Rect::from_corners(Vec2::new(4., 88.), Vec2::new(796., 544.));
    let previous = Rect::from_corners(Vec2::new(1000., 700.), Vec2::new(1900., 1300.));
    let restored = clamp_rect(previous, bounds);
    assert_eq!(restored, bounds);
    let tiny = Rect::from_corners(Vec2::new(0., 44.), Vec2::new(250., 180.));
    let restored = clamp_rect(previous, tiny);
    assert_eq!(restored, tiny, "主窗口缩小后标题栏仍留在可操作区域");
}

#[test]
fn late_directory_result_cannot_replace_new_navigation_or_revive_closed_window() {
    use super::browser::resources::BrowserSession;
    use bevy::tasks::IoTaskPool;
    use feathrise_editor_core::AssetBrowserViewMode;

    let mut app = App::new();
    app.add_plugins(MinimalPlugins).init_resource::<FileManagerState>().init_resource::<BrowserSessions>().add_systems(Update, super::scan::poll);
    let cancelled = Arc::new(AtomicBool::new(false));
    let (release_io, waiting_io) = std::sync::mpsc::channel();
    let progress = Arc::new(Mutex::new(BrowserScanProgress::default()));
    {
        let mut state = app.world_mut().resource_mut::<FileManagerState>();
        state.open(PathBuf::from("C:/fixture/old"));
        let id = state.windows[0].id;
        let requested = state.windows[0].location.clone();
        let context = state.context;
        drop(state);
        let mut browsers = app.world_mut().resource_mut::<BrowserSessions>();
        browsers.sessions.insert(id, BrowserSession::new(AssetBrowserViewMode::List));
        browsers.tasks.push(BrowserScan {
            window: id, revision: 1, context, requested, cancelled: Arc::clone(&cancelled),
            progress: Some(progress.clone()),
            task: IoTaskPool::get().spawn(async move {
                // 模拟取消后仍需等待磁盘调用返回，返回的旧快照必须丢弃。
                waiting_io.recv().map_err(|error| error.to_string())?;
                Ok(BrowserSnapshot { root: Some(PathBuf::from("C:/fixture")), assets: false, asset_folder: None,
                    files: Arc::new(FileDirectory::new(Path::new("C:/fixture/old"), vec![FileEntry { path: PathBuf::from("C:/fixture/old/stale.txt"), name: "stale.txt".into(), directory: false, bytes: 1 }])),
                    entries: Default::default(), animations: Default::default(), selection: Default::default(), reveal_index: None })
            }),
        });
    }
    app.update();
    assert!(!cancelled.load(Ordering::Relaxed), "当前请求仍可继续扫描");
    app.world_mut().resource_mut::<FileManagerState>().windows[0].navigate(PathBuf::from("C:/fixture/new"), true);
    progress.lock().unwrap().latest = Some(BrowserSnapshot { root: Some(PathBuf::from("C:/fixture/old")),
        assets: false, asset_folder: None, files: Default::default(), entries: Default::default(),
        animations: Default::default(), selection: Default::default(), reveal_index: None });
    app.update();
    assert!(cancelled.load(Ordering::Relaxed), "导航换代必须通知正在扫描的工作器");
    assert!(!app.world().resource::<FileManagerState>().windows[0].rows_ready(), "换代后旧中途快照也不能启用列表");
    assert_eq!(app.world().resource::<BrowserSessions>().tasks.len(), 1, "等待磁盘调用返回时仍占用原槽");
    release_io.send(()).unwrap();
    drain_scans(&mut app);
    let window = &app.world().resource::<FileManagerState>().windows[0];
    assert!(window.entries.is_empty() && window.loading && window.error.is_none());
    assert_eq!(window.requested.directory(), Some(Path::new("C:/fixture/new")));
    let closed_cancelled = Arc::new(AtomicBool::new(false));
    {
        let mut state = app.world_mut().resource_mut::<FileManagerState>();
        let id = state.windows[0].id;
        let context = state.context;
        let requested = state.windows[0].requested.clone();
        state.windows.clear();
        drop(state);
        app.world_mut().resource_mut::<BrowserSessions>().tasks.push(BrowserScan {
            window: id, revision: 2, context, requested, cancelled: Arc::clone(&closed_cancelled),
            progress: None,
            task: IoTaskPool::get().spawn(async {
                Ok(BrowserSnapshot { root: Some(PathBuf::from("C:/fixture")), assets: false, asset_folder: None,
                    files: Default::default(), entries: Default::default(), animations: Default::default(), selection: Default::default(), reveal_index: None })
            }),
        });
    }
    drain_scans(&mut app);
    assert!(closed_cancelled.load(Ordering::Relaxed), "关闭浏览窗使该窗的扫描失效");
    assert!(app.world().resource::<FileManagerState>().windows.is_empty(), "关闭浏览窗后迟到扫描不能重新创建窗口");
}

#[test]
fn related_refresh_adopts_the_latest_scroll_and_shift_anchor() {
    use super::browser::resources::BrowserSession;
    use bevy::tasks::IoTaskPool;
    use feathrise_editor_core::AssetBrowserViewMode;

    let path = PathBuf::from("C:/fixture/scroll");
    let rows = |names: &[&str]| Arc::new(FileDirectory::new(&path, names.iter().map(|name| FileEntry {
        path: path.join(name), name: (*name).to_owned(), directory: false, bytes: 0,
    }).collect()));
    let mut app = App::new();
    app.add_plugins(MinimalPlugins).init_resource::<FileManagerState>().init_resource::<BrowserSessions>()
        .add_systems(Update, super::scan::poll);
    let (id, revision, context) = {
        let mut state = app.world_mut().resource_mut::<FileManagerState>();
        state.open(path.clone());
        let context = state.context;
        let window = &mut state.windows[0];
        window.entries = rows(&["a.txt", "b.txt", "c.txt", "d.txt"]);
        window.anchor = Some(1);
        window.refresh();
        assert!(window.loading);
        window.first = 2; // 模拟扫描尚未采用时继续滚动旧快照。
        (window.id, window.revision, context)
    };
    let files = rows(&["00.txt", "a.txt", "b.txt", "c.txt", "d.txt"]);
    {
        let mut browsers = app.world_mut().resource_mut::<BrowserSessions>();
        browsers.sessions.insert(id, BrowserSession::new(AssetBrowserViewMode::List));
        browsers.tasks.push(BrowserScan {
            window: id, revision, context, requested: FileLocation::Directory(path.clone()),
            cancelled: Arc::default(), progress: None,
            task: IoTaskPool::get().spawn(async move {
                Ok(BrowserSnapshot { root: Some(path), assets: false, asset_folder: None,
                    files, entries: Default::default(), animations: Default::default(),
                    selection: Default::default(), reveal_index: None })
            }),
        });
    }
    drain_scans(&mut app);
    let window = &app.world().resource::<FileManagerState>().windows[0];
    assert_eq!(window.entries[window.first].name, "c.txt");
    assert_eq!(window.entries[window.anchor.unwrap()].name, "b.txt");
}

#[test]
fn partial_project_rows_are_interactive_and_keep_path_selection_when_final_scan_arrives() {
    use super::{browser::resources::BrowserSession, resources::ProjectPathPicker};
    use bevy::{ecs::system::SystemState, tasks::IoTaskPool};
    use feathrise_editor_core::AssetBrowserViewMode;

    let requested_path = PathBuf::from("C:/fixture/link/missing");
    let path = PathBuf::from("C:/fixture/link");
    let snapshot = |names: &[&str]| BrowserSnapshot {
        root: Some(path.clone()), assets: false, asset_folder: None,
        files: Arc::new(FileDirectory::new(&path, names.iter().map(|name| FileEntry {
            path: path.join(name), name: (*name).to_owned(), directory: true, bytes: 0,
        }).collect())),
        entries: Default::default(), animations: Default::default(),
        selection: Default::default(), reveal_index: None,
    };
    let mut app = App::new();
    app.add_plugins(MinimalPlugins).init_resource::<FileManagerState>().init_resource::<BrowserSessions>()
        .add_systems(Update, super::scan::poll);
    let mut picker = SystemState::<ProjectPathPicker>::new(app.world_mut());
    picker.get_mut(app.world_mut()).unwrap().open(requested_path.clone(), path.clone());
    let state = app.world().resource::<FileManagerState>();
    let id = state.windows[0].id;
    let context = state.context;
    let progress = Arc::new(Mutex::new(BrowserScanProgress::default()));
    let (final_out, final_result) = std::sync::mpsc::channel();
    let mut browsers = app.world_mut().resource_mut::<BrowserSessions>();
    browsers.sessions.insert(id, BrowserSession::new(AssetBrowserViewMode::List));
    browsers.tasks.push(BrowserScan {
        window: id, revision: 1, context, requested: FileLocation::Directory(requested_path.clone()),
        cancelled: Arc::default(), progress: Some(progress.clone()),
        task: IoTaskPool::get().spawn(async move { final_result.recv().map_err(|error| error.to_string()) }),
    });

    // 只采用最新中途快照。可选导航行与加载状态同时存在，纠正地址也不让扫描请求换代。
    progress.lock().unwrap().latest = Some(snapshot(&["b"]));
    progress.lock().unwrap().latest = Some(snapshot(&["b", "c", "d"]));
    app.update();
    {
        let mut state = app.world_mut().resource_mut::<FileManagerState>();
        let window = &mut state.windows[0];
        assert!(window.loading && window.rows_ready());
        assert_eq!(window.directory(), Some(path.as_path()));
        assert_eq!(window.history[window.history_index].directory(), Some(path.as_path()));
        assert_eq!(window.requested.directory(), Some(requested_path.as_path()));
        assert_eq!(window.entries.len(), 3);
        window.select_picker_entry(1);
        assert_eq!(window.project_picker_path(), Some(path.join("c").as_path()));
    }
    {
        let mut progress = progress.lock().unwrap();
        assert!(progress.retired.take().is_some());
        progress.latest = Some(snapshot(&["a", "b", "c", "d"]));
    }
    app.update();
    {
        let mut state = app.world_mut().resource_mut::<FileManagerState>();
        let window = &mut state.windows[0];
        assert!(window.loading && window.rows_ready());
        assert_eq!((window.first, window.anchor), (0, Some(2)), "顶部跟随新行，已选项沿用路径");
        window.first = 3;
    }

    final_out.send(snapshot(&["0", "a", "b", "c", "d"])).unwrap_or_else(|_| panic!("最终结果槽丢失"));
    drain_scans(&mut app);
    let window = &app.world().resource::<FileManagerState>().windows[0];
    assert!(!window.loading && !window.partial);
    assert_eq!(window.requested.directory(), Some(path.as_path()));
    assert_eq!((window.first, window.anchor), (4, Some(3)));
    assert_eq!(window.project_picker_path(), Some(path.join("c").as_path()));
}

#[test]
fn project_picker_reuses_finished_and_inflight_directories_until_explicit_refresh() {
    use super::{browser::BrowserFilter, resources::ProjectPathPicker, types::ProjectFileFilter};
    use bevy::ecs::system::SystemState;
    use feathrise_editor_project_browser_model::{DirectoryBackend, DirectoryOperations, DirectoryQuery,
        DirectorySnapshot, EditorAssetEntry, FolderScope};
    use std::sync::{OnceLock, mpsc};

    // 通过正式工作器入口记录每一次读取。仅本测试使用该工厂；磁盘阻塞由通道释放，测试提前退出也会唤醒工作器。
    type Preview = &'static [&'static str];
    #[derive(Default)]
    struct DirectoryProbe {
        reads: Mutex<Vec<(PathBuf, &'static [&'static str], bool)>>,
        pause_next: Mutex<Option<mpsc::Receiver<Option<Preview>>>>,
        next_preview: Mutex<Option<Preview>>,
        published: std::sync::atomic::AtomicU64,
    }
    impl DirectoryBackend for DirectoryProbe {
        fn take_changed(&self) -> bool { false }
        fn is_watching(&self) -> bool { false }
        fn request_refresh(&self) {}
        fn clear(&self) {}
        fn scan(&self, root: PathBuf, folder: String, query: DirectoryQuery<'_>) -> Result<DirectorySnapshot, String> {
            self.scan_with_progress(root, folder, query, &mut |_| {})
        }
        fn scan_with_progress(&self, root: PathBuf, folder: String, query: DirectoryQuery<'_>,
            publish: &mut dyn FnMut(DirectorySnapshot)) -> Result<DirectorySnapshot, String>
        {
            let FolderScope::ProjectDiscovery { manifest_names } = query.scope else { return Err("丢失工程筛选".into()); };
            let path = root.join(folder);
            let number = {
                let mut reads = self.reads.lock().unwrap();
                reads.push((path.clone(), manifest_names, query.refresh));
                reads.len() as u64
            };
            let rows: &[&str] = if !path.ends_with("AppData") { &["AppData"] }
                else if manifest_names == ProjectFileFilter::Rust.manifest_names() { &["Cargo.toml"] } else { &["Local", "Roaming"] };
            let snapshot = |names: &[&str]| DirectorySnapshot {
                entries: names.iter().map(|&name| EditorAssetEntry {
                    asset_path: name.into(), display_name: name.into(), is_directory: name != "Cargo.toml",
                    kind: feathrise_scene_content::SceneAssetKind::Unsupported,
                    metadata: feathrise_editor_project_browser_model::FileEntryMetadata { bytes: number, ..default() },
                }).collect(),
                ..default()
            };
            // 行中携带读取序号，可直接查出旧回执覆盖、不同筛选串用或悄悄发起的同目录重读。
            let gate = self.pause_next.lock().unwrap().take();
            if let Some(gate) = gate {
                let mut preview = self.next_preview.lock().unwrap().take().or(Some(&rows[..1]));
                while let Some(names) = preview {
                    publish(snapshot(names));
                    self.published.store(number, Ordering::Release);
                    preview = gate.recv().map_err(|error| error.to_string())?;
                }
            }
            Ok(snapshot(rows))
        }
    }
    static PROBE: OnceLock<Arc<DirectoryProbe>> = OnceLock::new();
    let probe = PROBE.get_or_init(Default::default);
    let pause_read = || {
        let (release, gate) = mpsc::channel();
        *probe.pause_next.lock().unwrap() = Some(gate);
        release
    };
    let mut app = project_navigation_app(DirectoryOperations {
        create: || PROBE.get().unwrap().clone(),
        ..feathrise_editor_project_browser::directory_operations()
    });
    let parent = crate::ui::external_files::platform_path(&std::env::temp_dir());
    let child = parent.join("AppData");
    let mut picker = SystemState::<ProjectPathPicker>::new(app.world_mut());
    picker.get_mut(app.world_mut()).unwrap().open(parent.clone(), parent.clone());
    let id = app.world().resource::<FileManagerState>().windows[0].id;
    let enter = |app: &mut App| {
        let mut files = app.world_mut().resource_mut::<FileManagerState>();
        let window = files.active_mut(id).unwrap();
        let index = window.entries.index_of(&child).unwrap();
        window.select_picker_entry(index);
        assert_eq!(window.project_picker_path(), Some(child.as_path()));
        window.navigate(child.clone(), true);
        app.update();
    };
    let up = |app: &mut App| {
        app.world_mut().resource_mut::<FileManagerState>().active_mut(id).unwrap().navigate_up();
        app.update();
    };
    let filter = |app: &mut App, filter| {
        app.world_mut().resource_mut::<BrowserSessions>().sessions.get_mut(&id).unwrap().filter = BrowserFilter::Project(filter);
        app.world_mut().resource_mut::<FileManagerState>().active_mut(id).unwrap().rescan();
        app.update();
    };
    let refresh = |app: &mut App| {
        app.world_mut().resource_mut::<FileManagerState>().active_mut(id).unwrap().refresh();
        app.update();
    };
    let visible = |app: &App, path: &Path, names: &[&str], number, complete| {
        let window = app.world().resource::<FileManagerState>().active(id).unwrap();
        assert_eq!(window.directory(), Some(path));
        assert!(window.rows_ready() && window.error.is_none());
        assert_eq!(!window.loading, complete);
        assert_eq!(window.entries.iter().map(|row| row.name.as_str()).collect::<Vec<_>>(), names);
        assert!(window.entries.iter().all(|row| row.bytes == number));
    };

    // 单线程工作池先读完父级以便子级开始；双线程池额外覆盖两个目录均在查找时的来回切换。
    let parent_release = (bevy::tasks::IoTaskPool::get().thread_num() >= 2).then(pause_read);
    app.update();
    if parent_release.is_some() {
        drive_until(&mut app, |app| app.world().resource::<FileManagerState>().active(id).unwrap().partial);
    } else {
        drain_scans(&mut app);
    }
    let child_release = pause_read();
    enter(&mut app);
    if let Some(release) = parent_release {
        up(&mut app);
        visible(&app, &parent, &["AppData"], 1, false);
        enter(&mut app);
        release.send(None).unwrap();
    }
    // 父目录的扫描保持到真实回执，子目录即使先在工作池排队也只发起一次读取。
    drive_until(&mut app, |app| {
        let window = app.world().resource::<FileManagerState>().active(id).unwrap();
        window.directory() == Some(child.as_path()) && window.partial && window.entries.first().is_some_and(|row| row.name == "Local")
    });
    up(&mut app);
    drive_until(&mut app, |app| !app.world().resource::<FileManagerState>().active(id).unwrap().loading);
    visible(&app, &parent, &["AppData"], 1, true);
    enter(&mut app);
    visible(&app, &child, &["Local"], 2, false);
    child_release.send(None).unwrap();
    drain_scans(&mut app);
    visible(&app, &child, &["Local", "Roaming"], 2, true);

    // 完整父子列表往返后仍在导航当帧可用，且没有后台重读。切换档位再切回也走同一导航入口。
    up(&mut app);
    visible(&app, &parent, &["AppData"], 1, true);
    enter(&mut app);
    visible(&app, &child, &["Local", "Roaming"], 2, true);
    assert!(app.world().resource::<BrowserSessions>().tasks.is_empty());
    filter(&mut app, ProjectFileFilter::Rust);
    drain_scans(&mut app);
    visible(&app, &child, &["Cargo.toml"], 3, true);
    filter(&mut app, ProjectFileFilter::Feathrise);
    visible(&app, &child, &["Local", "Roaming"], 2, true);

    // F5 之后父目录、子目录和其他档位重新读取，旧行即使同名也不可作为新结果复活。
    up(&mut app);
    refresh(&mut app);
    drain_scans(&mut app);
    visible(&app, &parent, &["AppData"], 4, true);
    enter(&mut app);
    drain_scans(&mut app);
    visible(&app, &child, &["Local", "Roaming"], 5, true);
    filter(&mut app, ProjectFileFilter::Rust);
    drain_scans(&mut app);
    visible(&app, &child, &["Cargo.toml"], 6, true);

    // 离开查找中的父级后，在子级按 F5。随后抵达的父级旧结果也不可进入导航缓存。
    filter(&mut app, ProjectFileFilter::Feathrise);
    up(&mut app);
    let stale_parent = pause_read();
    filter(&mut app, ProjectFileFilter::Rust);
    drive_until(&mut app, |app| app.world().resource::<FileManagerState>().active(id).unwrap().partial);
    visible(&app, &parent, &["AppData"], 7, false);
    enter(&mut app);
    visible(&app, &child, &["Cargo.toml"], 6, true);
    refresh(&mut app);
    stale_parent.send(None).unwrap();
    drain_scans(&mut app);
    visible(&app, &child, &["Cargo.toml"], 8, true);
    up(&mut app);
    drain_scans(&mut app);
    visible(&app, &parent, &["AppData"], 9, true);
    let project = ProjectFileFilter::Feathrise.manifest_names();
    let rust = ProjectFileFilter::Rust.manifest_names();
    assert_eq!(*probe.reads.lock().unwrap(), [
        (parent.clone(), project, false), (child.clone(), project, false), (child.clone(), rust, false),
        (parent.clone(), project, true), (child.clone(), project, false), (child.clone(), rust, false),
        (parent.clone(), rust, false), (child.clone(), rust, true), (parent.clone(), rust, false),
    ]);

    // 父级已显示 AppData 时把它抢占；恢复后的首批恰有同样多的行，却只含 Other。
    // 单槽进入子级即抢占，双槽再进入一个冷目录以触发同一条调度路径。
    let previous = pause_read();
    refresh(&mut app);
    drive_until(&mut app, |app| app.world().resource::<FileManagerState>().active(id).unwrap().partial);
    let extra = (bevy::tasks::IoTaskPool::get().thread_num() >= 2).then(pause_read);
    enter(&mut app);
    if let Some(extra) = extra {
        drive_until(&mut app, |app| app.world().resource::<FileManagerState>().active(id).unwrap().partial);
        app.world_mut().resource_mut::<FileManagerState>().active_mut(id).unwrap().navigate(parent.join("Sibling"), true);
        app.update();
        extra.send(None).unwrap();
    }
    assert!(app.world().resource::<BrowserSessions>().tasks.iter().any(|scan|
        scan.requested.directory() == Some(parent.as_path()) && scan.cancelled.load(Ordering::Relaxed)));
    previous.send(None).unwrap();
    drain_scans(&mut app);
    let resumed_read = probe.reads.lock().unwrap().len() as u64 + 1;
    *probe.next_preview.lock().unwrap() = Some(&["Other"]);
    let resume = pause_read();
    app.world_mut().resource_mut::<FileManagerState>().active_mut(id).unwrap().navigate(parent.clone(), true);
    app.update();
    visible(&app, &parent, &["AppData"], 10, false);
    app.world_mut().resource_mut::<FileManagerState>().active_mut(id).unwrap().select_picker_entry(0);
    drive_until(&mut app, |_| probe.published.load(Ordering::Acquire) == resumed_read);
    app.update();
    visible(&app, &parent, &["AppData"], 10, false);
    assert_eq!(app.world().resource::<FileManagerState>().active(id).unwrap().project_picker_path(), Some(child.as_path()));
    resume.send(Some(&["AppData", "Other"])).unwrap();
    drive_until(&mut app, |app| app.world().resource::<FileManagerState>().active(id).unwrap().entries.len() == 2);
    visible(&app, &parent, &["AppData", "Other"], resumed_read, false);
    resume.send(None).unwrap();
    drain_scans(&mut app);
    visible(&app, &parent, &["AppData"], resumed_read, true);
}

#[cfg(windows)]
#[test]
#[ignore = "手动只读验证当前 Windows 用户目录和 AppData 的实际导航"]
fn windows_user_profile_and_appdata_reuse_the_displayed_lists() {
    use super::{browser::{BrowserFilter, resources::BrowserSession}, resources::ProjectPathPicker, types::ProjectFileFilter};
    use bevy::ecs::system::SystemState;
    use feathrise_editor_core::AssetBrowserViewMode;
    use std::time::Instant;

    // 仅在真实磁盘读取或取消始终不返回时结束测试；回访是否即时以导航当帧的列表和任务断言为准。
    const DISK_WAIT_SECONDS: u64 = 60;
    let idle = |app: &App| app.world().resource::<BrowserSessions>().tasks.is_empty();
    let profile = PathBuf::from(std::env::var_os("USERPROFILE").expect("本机验证需要 USERPROFILE"));
    let app_data = profile.join("AppData");
    assert!(profile.is_absolute() && app_data.is_dir());
    let mut app = project_navigation_app(feathrise_editor_project_browser::directory_operations());
    let mut picker = SystemState::<ProjectPathPicker>::new(app.world_mut());
    picker.get_mut(app.world_mut()).unwrap().open(profile.clone(), profile.clone());
    let id = app.world().resource::<FileManagerState>().windows[0].id;
    // 直接在“全部”档开始。该档只枚举直属目录项，验证仅浏览目录，不改动真实文件。
    let mut session = BrowserSession::new(AssetBrowserViewMode::List);
    session.filter = BrowserFilter::Project(ProjectFileFilter::All);
    app.world_mut().resource_mut::<BrowserSessions>().sessions.insert(id, session);
    let enter = |app: &mut App| {
        let mut files = app.world_mut().resource_mut::<FileManagerState>();
        let window = files.active_mut(id).unwrap();
        window.select_picker_entry(window.entries.index_of(&app_data).expect("用户目录应显示 AppData"));
        assert_eq!(window.project_picker_path(), Some(app_data.as_path()));
        window.navigate(app_data.clone(), true);
        app.update();
    };
    let rows = |app: &App, expected: &Path| {
        let window = app.world().resource::<FileManagerState>().active(id).unwrap();
        assert!(window.rows_ready() && !window.loading && window.error.is_none(),
            "目录 {} 未完成，loading={}，错误 {:?}", expected.display(), window.loading, window.error);
        assert_eq!(window.directory(), Some(expected));
        assert!(app.world().resource::<BrowserSessions>().tasks.is_empty(), "完整目录又创建了扫描任务");
        Arc::clone(&window.entries)
    };
    app.update();
    drive_for(&mut app, DISK_WAIT_SECONDS, idle);
    let profile_rows = rows(&app, &profile);
    enter(&mut app);
    drive_for(&mut app, DISK_WAIT_SECONDS, idle);
    let app_data_rows = rows(&app, &app_data);
    assert!(app_data_rows.index_of(&app_data.join("Local")).is_some());

    let back = Instant::now();
    app.world_mut().resource_mut::<FileManagerState>().active_mut(id).unwrap().navigate_up();
    app.update();
    assert!(Arc::ptr_eq(&profile_rows, &rows(&app, &profile)));
    let back = back.elapsed();
    let reentry = Instant::now();
    enter(&mut app);
    assert!(Arc::ptr_eq(&app_data_rows, &rows(&app, &app_data)));
    eprintln!("USERPROFILE 和 AppData 往返各复用一份原列表，新增扫描任务 0；单次 ECS 更新耗时 {:?}、{:?}", back, reentry.elapsed());

    // “工程”档只等首批已确认结果，即使首批为空也可通过地址往返；关闭浮窗后终止剩余查找。
    app.world_mut().resource_mut::<BrowserSessions>().sessions.get_mut(&id).unwrap().filter =
        BrowserFilter::Project(ProjectFileFilter::Feathrise);
    app.world_mut().resource_mut::<FileManagerState>().active_mut(id).unwrap().rescan();
    let ready = |app: &App, path: &Path| {
        let window = app.world().resource::<FileManagerState>().active(id).unwrap();
        window.rows_ready() && window.error.is_none() && window.directory() == Some(path)
    };
    drive_for(&mut app, DISK_WAIT_SECONDS, |app| ready(app, &app_data));
    app.world_mut().resource_mut::<FileManagerState>().active_mut(id).unwrap().navigate_up();
    drive_for(&mut app, DISK_WAIT_SECONDS, |app| ready(app, &profile));
    let last_cold = app.world().resource::<FileManagerState>().active(id).unwrap().revision;
    let slots = bevy::tasks::IoTaskPool::get().thread_num().clamp(1, 2);
    for path in [&app_data, &profile, &app_data] {
        let mut files = app.world_mut().resource_mut::<FileManagerState>();
        let window = files.active_mut(id).unwrap();
        if path == &profile {
            window.navigate_up();
        } else if let Some(index) = window.entries.index_of(path) {
            window.select_picker_entry(index);
            window.navigate(window.project_picker_path().unwrap().to_owned(), true);
        } else {
            let path = window.project_address(path.to_str().unwrap()).unwrap();
            window.navigate(path, true);
        }
        app.update();
        assert!(ready(&app, path), "严格筛选回访应当帧恢复已查询的目录");
        if slots == 2 {
            assert!(app.world().resource::<BrowserSessions>().tasks.iter().all(|scan| scan.revision <= last_cold),
                "严格筛选回访启动了另一个目录读取");
        }
    }
    picker.get_mut(app.world_mut()).unwrap().close();
    drive_for(&mut app, DISK_WAIT_SECONDS, idle);
    eprintln!("工程档首批结果可用后往返三次均当帧恢复，扫描槽数 {slots}，关闭后剩余读取已结束");
}

#[test]
fn failed_directory_does_not_enter_file_operation_roots() {
    use bevy::tasks::IoTaskPool;
    let mut app = App::new();
    app.add_plugins(MinimalPlugins).init_resource::<FileManagerState>().init_resource::<BrowserSessions>().add_systems(Update, super::scan::poll);
    {
        let mut state = app.world_mut().resource_mut::<FileManagerState>();
        state.allow_directory(PathBuf::from("C:/fixture"));
        state.open(PathBuf::from("D:/missing-directory"));
        let id = state.windows[0].id;
        let context = state.context;
        drop(state);
        app.world_mut().resource_mut::<BrowserSessions>().tasks.push(BrowserScan {
            window: id, revision: 1, context,
            requested: FileLocation::Directory(PathBuf::from("D:/missing-directory")),
            cancelled: Arc::default(), progress: None,
            task: IoTaskPool::get().spawn(async { Err("目录不存在".into()) }),
        });
    }
    drain_scans(&mut app);
    let state = app.world().resource::<FileManagerState>();
    assert_eq!(state.allowed_roots, vec![PathBuf::from("C:/fixture")]);
    assert_eq!(state.windows[0].error.as_deref(), Some("目录不存在"));
}

#[test]
fn empty_floating_window_selection_cannot_borrow_fixed_sidebar_file() {
    use super::{messages::{FileManagerCommand, OpenFileWindow}, resources::FixedFileSelection, types::FileAction};
    let mut app = App::new();
    app.init_resource::<FileManagerState>().init_resource::<super::FileWriteReservations>().init_resource::<bevy::input_focus::InputFocus>()
        .insert_resource(FixedFileSelection { directory: PathBuf::from("C:/fixture/left"), selected: vec![PathBuf::from("C:/fixture/left/keep.txt")].into(), ..default() })
        .add_message::<OpenFileWindow>().add_message::<super::messages::OpenAnimationPicker>()
        .add_message::<feathrise_editor_surface_model::types::OpenSurfaceTexturePicker>()
        .add_message::<FileManagerCommand>().add_systems(Update, super::operations::control);
    for action in [FileAction::Copy, FileAction::Cut, FileAction::Delete, FileAction::Rename] {
        app.world_mut().resource_mut::<Messages<FileManagerCommand>>().write(FileManagerCommand { action,
            path: Some(PathBuf::from("C:/fixture/right")), sources: default() });
        app.update();
        let state = app.world().resource::<FileManagerState>();
        assert!(state.clipboard.is_empty(), "右窗空选择不能剪切或复制左侧路径");
        assert!(state.prompt.is_none(), "右窗空选择不能为左侧文件生成删除或重命名确认");
    }
}

#[test]
fn ime_commit_guard_blocks_file_keyboard_actions_only_for_guarded_frame() {
    use super::{messages::{ExtraRequest, FileManagerCommand, FileManagerContextRequest, FileManagerExternalDrag, OpenManagedFile, PickedProjectPath}, resources::FixedFileSelection, types::{FileAction, NamePrompt}};
    let mut app = App::new();
    app.init_resource::<FileManagerState>().init_resource::<FixedFileSelection>()
        .init_resource::<bevy::input_focus::InputFocus>().init_resource::<crate::resources::EditorTextInputGuard>()
        .init_resource::<ButtonInput<KeyCode>>().init_resource::<ButtonInput<MouseButton>>().init_resource::<Time<Real>>()
        .insert_resource(crate::resources::SceneEditorState { open: true, ..default() })
        .add_message::<FileManagerCommand>().add_message::<FileManagerExternalDrag>().add_message::<OpenManagedFile>()
        .add_message::<PickedProjectPath>()
        .add_message::<FileManagerContextRequest>().add_message::<ExtraRequest>()
        .add_message::<bevy::input::mouse::MouseWheel>();
    feathrise_editor_file_manager::input::install(&mut app);
    super::input::install(&mut app);
    app.world_mut().spawn((Window { focused: true, ..default() }, bevy::window::PrimaryWindow));
    app.world_mut().resource_mut::<FileManagerState>().prompt = Some(NamePrompt { action: FileAction::NewFolder,
        directory: PathBuf::from("C:/fixture"), sources: default(), value: "中文目录".into(), initialized: true });
    for (key, action) in [(KeyCode::Enter, FileAction::Confirm), (KeyCode::Escape, FileAction::Cancel)] {
        app.world_mut().resource_mut::<crate::resources::EditorTextInputGuard>().block_shortcuts = true;
        app.world_mut().resource_mut::<ButtonInput<KeyCode>>().press(key);
        app.update();
        assert!(app.world_mut().resource_mut::<Messages<FileManagerCommand>>().drain().next().is_none(), "IME提交末帧不得确认或取消名称对话框");
        app.world_mut().resource_mut::<ButtonInput<KeyCode>>().reset_all();
        app.world_mut().resource_mut::<crate::resources::EditorTextInputGuard>().block_shortcuts = false;
        app.world_mut().resource_mut::<ButtonInput<KeyCode>>().press(key);
        app.update();
        let actions: Vec<_> = app.world_mut().resource_mut::<Messages<FileManagerCommand>>().drain().map(|request| request.action).collect();
        assert_eq!(actions, vec![action], "普通非IME键盘仍通过原命令入口");
        app.world_mut().resource_mut::<ButtonInput<KeyCode>>().reset_all();
    }
    {
        let mut state = app.world_mut().resource_mut::<FileManagerState>();
        state.prompt = None;
        state.open(PathBuf::from("C:/fixture"));
        state.windows[0].loading = false; // 单独检验 IME 门；加载中的动作由目录身份门另行拒绝。
    }
    for blocked in [true, false] {
        app.world_mut().resource_mut::<crate::resources::EditorTextInputGuard>().block_shortcuts = blocked;
        let mut keys = app.world_mut().resource_mut::<ButtonInput<KeyCode>>();
        keys.press(KeyCode::ControlLeft); keys.press(KeyCode::KeyN);
        drop(keys);
        app.update();
        let actions: Vec<_> = app.world_mut().resource_mut::<Messages<FileManagerCommand>>().drain().map(|request| request.action).collect();
        assert_eq!(actions, if blocked { vec![] } else { vec![FileAction::NewWindow] });
        app.world_mut().resource_mut::<ButtonInput<KeyCode>>().reset_all();
    }
}

#[test]
fn context_target_preserves_selected_group_and_blank_uses_current_directory() {
    let mut state = FileManagerState::default();
    let directory = PathBuf::from("C:/fixture/window");
    state.open(directory.clone());
    let window = &mut state.windows[0];
    let folder = directory.join("子目录");
    let file = directory.join("notes.txt");
    window.entries = Arc::new(FileDirectory::new(&directory, vec![
        FileEntry { path: folder.clone(), name: "子目录".into(), directory: true, bytes: 0 },
        FileEntry { path: file, name: "notes.txt".into(), directory: false, bytes: 0 },
    ]));
    window.selection.select(&window.entries, 0..2, false);
    let multiple = super::context_menu::target_for_window(window, Some(0), Vec2::new(800., 600.)).unwrap();
    assert_eq!(multiple.sources.len(), 2, "右键多选组内的目录不能把整理范围缩成一项");
    assert_eq!(multiple.open_directory, directory);
    window.selection.clear();
    let single = super::context_menu::target_for_window(window, Some(0), Vec2::ZERO).unwrap();
    assert_eq!(single.open_directory, folder, "单目录的新窗口入口冻结所点目录");
    assert_eq!(single.directory, directory, "粘贴和新建目标仍为当前窗口目录");
    let blank = super::context_menu::target_for_window(window, None, Vec2::ZERO).unwrap();
    assert!(blank.sources.is_empty());
    assert!(window.selection.is_empty());
    assert_eq!(blank.open_directory, directory);
    assert_eq!(single.sources.first(), Some(folder.as_path()), "后续空白点击不能改写已经冻结的菜单来源");
    assert_eq!(multiple.sources.len(), 2);
}

#[test]
fn closing_context_menu_consumes_press_and_same_frame_file_shortcut() {
    use super::{messages::*, resources::FixedFileSelection};
    let mut app = App::new();
    app.init_resource::<FileManagerState>().init_resource::<FixedFileSelection>()
        .init_resource::<bevy::input_focus::InputFocus>()
        .init_resource::<ButtonInput<KeyCode>>().init_resource::<ButtonInput<MouseButton>>().init_resource::<Time<Real>>()
        .insert_resource(crate::resources::SceneEditorState { open: true, ..default() })
        .add_message::<FileManagerCommand>().add_message::<FileManagerExternalDrag>().add_message::<OpenManagedFile>()
        .add_message::<PickedProjectPath>()
        .add_message::<FileManagerContextRequest>().add_message::<ExtraRequest>()
        .add_message::<bevy::input::mouse::MouseWheel>();
    feathrise_editor_file_manager::input::install(&mut app);
    super::input::install(&mut app);
    app.world_mut().spawn((Window { focused: true, ..default() }, bevy::window::PrimaryWindow));
    {
        let mut state = app.world_mut().resource_mut::<FileManagerState>();
        state.open(PathBuf::from("C:/fixture"));
        super::context_menu::open(&mut state, FileManagerContextRequest { position: Vec2::new(500., 400.),
            directory: PathBuf::from("C:/fixture"), sources: default(), open_directory: PathBuf::from("C:/fixture"), is_directory: Some(true) });
    }
    app.world_mut().resource_mut::<ButtonInput<MouseButton>>().press(MouseButton::Left);
    {
        let mut keys = app.world_mut().resource_mut::<ButtonInput<KeyCode>>();
        keys.press(KeyCode::ControlLeft); keys.press(KeyCode::KeyN);
    }
    app.update();
    let state = app.world().resource::<FileManagerState>();
    assert!(!state.context_menu_open());
    assert!(state.owns_mouse(), "关闭菜单的按压和后续释放仍需公共鼠标门保护");
    assert!(state.owns_keyboard(), "同帧Esc或快捷键也不能传给底层作者界面");
    assert_eq!(state.windows.len(), 1);
    assert!(app.world().resource::<Messages<FileManagerCommand>>().is_empty(), "关闭菜单同帧不得继续派发背景窗口快捷键");
}

#[test]
fn floating_list_wheel_scroll_accumulates_fractional_rows_in_both_directions() {
    let mut state = FileManagerState::default();
    state.open(PathBuf::from("C:/fixture/floating"));
    let window = &mut state.windows[0];
    window.first = 12;
    // 50% 下列表的单档步幅为 1.5 行，双向各滚两档应回到同一条目。
    for (delta, first) in [(1.5, 13), (1.5, 15), (-1.5, 14), (-1.5, 12)] {
        window.scroll_rows(delta, 1, 32);
        assert_eq!(window.first, first);
    }
    window.scroll_rows(-13.5, 1, 32);
    assert_eq!(window.first, 0);
    window.scroll_rows(1.5, 1, 32);
    assert_eq!(window.first, 1, "到顶时应清空反方向的分数余量");
}

#[test]
fn foreground_popup_blocks_file_rows_and_drop_but_window_gesture_finishes() {
    use super::{components::{FileList, FileRow, FileTitleBar, FileWindowRoot}, messages::*, resources::FixedFileSelection};
    use crate::{ui::status_bar::StatusPopup, workbench::WorkbenchFloatingPanel};
    use bevy::{input::{mouse::{MouseScrollUnit, MouseWheel}, touch::TouchPhase}, ui::RelativeCursorPosition, window::PrimaryWindow};
    use feathrise_editor_ui::{EditorButtonClick, UiInteraction};

    let mut app = App::new();
    app.init_resource::<FileManagerState>()
        .insert_resource(FixedFileSelection { directory: PathBuf::from("C:/fixture/fixed"), hovered: true, ..default() })
        .init_resource::<bevy::input_focus::InputFocus>()
        .init_resource::<ButtonInput<KeyCode>>().init_resource::<ButtonInput<MouseButton>>().init_resource::<Time<Real>>()
        .insert_resource(crate::resources::SceneEditorState { open: true, ..default() })
        .add_message::<FileManagerCommand>().add_message::<FileManagerExternalDrag>().add_message::<OpenManagedFile>()
        .add_message::<PickedProjectPath>()
        .add_message::<FileManagerContextRequest>().add_message::<ExtraRequest>().add_message::<MouseWheel>();
    feathrise_editor_file_manager::input::install(&mut app);
    super::input::install(&mut app);
    let point = Vec2::new(200., 300.);
    let mut native_window = Window { focused: true, ..default() };
    native_window.set_physical_cursor_position(Some(point.as_dvec2()));
    let native_window = app.world_mut().spawn((native_window, PrimaryWindow)).id();
    let directory = PathBuf::from("C:/fixture/floating");
    let first_file = directory.join("0.txt");
    let (id, revision, old_rect) = {
        let mut state = app.world_mut().resource_mut::<FileManagerState>();
        state.open(directory.clone());
        let window = &mut state.windows[0];
        window.loading = false;
        window.entries = Arc::new(FileDirectory::new(&directory, (0..32).map(|i| {
            let name = format!("{i}.txt");
            FileEntry { path: directory.join(&name), name, directory: false, bytes: 0 }
        }).collect()));
        (window.id, window.revision, window.rect)
    };
    // 覆层和下层行都具有真实布局可产生的几何悬停，只能让前景浮层接收此次输入。
    let hovered = RelativeCursorPosition { cursor_over: true, ..default() };
    let size = ComputedNode { size: Vec2::splat(300.), ..default() };
    app.world_mut().spawn((FileWindowRoot { id }, WorkbenchFloatingPanel, GlobalZIndex(423), size, InheritedVisibility::VISIBLE, hovered));
    let popup = app.world_mut().spawn((StatusPopup, GlobalZIndex(425), size, InheritedVisibility::VISIBLE, hovered)).id();
    let list = app.world_mut().spawn((FileList { window: id, projected_y: 0. }, ScrollPosition::default(), hovered)).id();
    let row = app.world_mut().spawn((FileRow { window: id, slot: 0, index: Some(0), path: Some(first_file.clone()), revision },
        hovered, UiInteraction::None, EditorButtonClick::default())).id();

    for button in [MouseButton::Right, MouseButton::Left] {
        let mut mouse = app.world_mut().resource_mut::<ButtonInput<MouseButton>>();
        mouse.reset_all();
        mouse.press(button);
        drop(mouse);
        app.world_mut().write_message(MouseWheel { unit: MouseScrollUnit::Line, x: 0., y: -1., window: native_window, phase: TouchPhase::Moved });
        app.update();
        let state = app.world().resource::<FileManagerState>();
        assert!(state.windows[0].selection.is_empty());
        assert_eq!(state.windows[0].first, 0);
        assert!(state.menu.is_none() && state.drag.is_none() && !state.owns_mouse());
    }
    // 拖到详情时取消上一帧的有效落点，也不能回退到固定栏的旧悬停快照。
    app.world_mut().resource_mut::<FileManagerState>().drag = Some(FileDrag {
        sources: vec![first_file].into(), origin: point - Vec2::X * 20., position: point, copy: false,
        destination: Some(directory), dragging: true,
    });
    {
        let mut mouse = app.world_mut().resource_mut::<ButtonInput<MouseButton>>();
        mouse.clear();
        mouse.release(MouseButton::Left);
    }
    app.update();
    assert!(app.world().resource::<Messages<FileManagerCommand>>().is_empty());
    assert!(app.world().resource::<FileManagerState>().owns_mouse(), "取消放下的释放帧仍受保护");

    app.world_mut().get_mut::<RelativeCursorPosition>(popup).unwrap().cursor_over = false;
    app.world_mut().get_mut::<RelativeCursorPosition>(row).unwrap().cursor_over = false;
    app.world_mut().spawn((FileTitleBar { window: id }, hovered));
    let title_point = old_rect.min + Vec2::new(36., 12.);
    app.world_mut().get_mut::<Window>(native_window).unwrap().set_physical_cursor_position(Some(title_point.as_dvec2()));
    {
        let mut mouse = app.world_mut().resource_mut::<ButtonInput<MouseButton>>();
        mouse.clear();
        mouse.press(MouseButton::Left);
    }
    app.update();
    assert!(app.world().resource::<FileManagerState>().gesture.is_some());

    app.world_mut().get_mut::<RelativeCursorPosition>(popup).unwrap().cursor_over = true;
    let delta = Vec2::new(40., 20.);
    app.world_mut().get_mut::<Window>(native_window).unwrap().set_physical_cursor_position(Some((title_point + delta).as_dvec2()));
    {
        let mut mouse = app.world_mut().resource_mut::<ButtonInput<MouseButton>>();
        mouse.clear();
        mouse.release(MouseButton::Left);
    }
    app.update();
    let state = app.world().resource::<FileManagerState>();
    assert_eq!(state.windows[0].rect.min, old_rect.min + delta);
    assert!(state.gesture.is_none() && state.owns_mouse(), "已捕获的手势在覆层上仍采用最终位置并保护释放帧");
    app.world_mut().resource_mut::<ButtonInput<MouseButton>>().clear();
    app.update();
    assert!(!app.world().resource::<FileManagerState>().owns_mouse(), "静默帧归还鼠标所有权");

    // 滑块触底的输入先于可见池重绑，上一行的点击脉冲不能选中文件。
    app.world_mut().get_mut::<RelativeCursorPosition>(popup).unwrap().cursor_over = false;
    app.world_mut().get_mut::<RelativeCursorPosition>(row).unwrap().cursor_over = true;
    app.world_mut().get_mut::<ScrollPosition>(list).unwrap().y = 100_000.;
    *app.world_mut().get_mut::<EditorButtonClick>(row).unwrap() = EditorButtonClick::triggered();
    app.update();
    let window = &app.world().resource::<FileManagerState>().windows[0];
    assert_eq!(window.first + window.visible_capacity(), window.entries.len());
    assert!(window.selection.is_empty(), "滑块移动帧拒绝旧池槽的释放");
}

#[test]
fn confirmed_directory_delete_rechecks_a_draft_added_behind_the_cursor() {
    use super::{messages::{FileManagerCommand, OpenAnimationPicker, OpenFileWindow}, resources::FixedFileSelection, types::FileAction};
    use feathrise_editor_animation_model::{data::tests::test_document, resources::{AnimationEditorState, Session}};
    use feathrise_editor_project_browser_model::file_operations::{FileOperationBackend, FileOperationRequest, FileOperationService, FileOperationSnapshot, FileSources};

    #[derive(Default)]
    struct RecordedRequests(Mutex<Vec<FileOperationRequest>>);
    impl FileOperationBackend for RecordedRequests {
        fn enqueue(&self, request: FileOperationRequest) -> Result<u64, String> {
            self.0.lock().unwrap().push(request);
            Ok(1)
        }
        fn snapshot(&self) -> Option<FileOperationSnapshot> { None }
        fn cancel(&self, _: u64) -> bool { false }
        fn cancel_context(&self, _: u64) {}
        fn is_busy(&self) -> bool { false }
    }

    let root = PathBuf::from("C:/fixture/assets");
    let selection = root.join("Early");
    let path = selection.join("edited.glb");
    let rows = Arc::new(FileDirectory::new(&root, vec![
        FileEntry { path: selection, name: "Early".into(), directory: true, bytes: 0 },
    ]));
    let mut sources = FileSources::default();
    sources.select(&rows, 0..1, false);
    let mut animation = AnimationEditorState::default();
    animation.sessions.insert(path.clone(), Session::new(test_document()));
    for index in 0..33 {
        let mut session = Session::new(test_document());
        session.saved_cursor = None;
        animation.sessions.insert(root.join(format!("Later/{index:02}.glb")), session);
    }
    let records = Arc::new(RecordedRequests::default());
    let mut app = App::new();
    app.init_resource::<FileManagerState>().init_resource::<super::FileWriteReservations>()
        .init_resource::<FixedFileSelection>().init_resource::<bevy::input_focus::InputFocus>()
        .insert_resource(animation).insert_resource(FileOperationService(records.clone()))
        .add_message::<FileManagerCommand>().add_message::<OpenFileWindow>().add_message::<OpenAnimationPicker>()
        .add_message::<feathrise_editor_surface_model::types::OpenSurfaceTexturePicker>()
        .add_systems(Update, super::operations::control);
    let send = |app: &mut App, action, sources| {
        app.world_mut().resource_mut::<Messages<FileManagerCommand>>().write(FileManagerCommand {
            action, path: Some(root.clone()), sources,
        });
        app.update();
    };
    send(&mut app, FileAction::Delete, sources.clone());
    send(&mut app, FileAction::Confirm, default());
    assert!(app.world().resource::<FileManagerState>().preflight.is_some());
    app.world_mut().resource_mut::<AnimationEditorState>().sessions.get_mut(&path).unwrap().saved_cursor = None;
    app.update();
    let state = app.world().resource::<FileManagerState>();
    assert!(state.preflight.is_none());
    assert!(state.notice.contains("未保存动画"));
    assert!(records.0.lock().unwrap().is_empty());
    assert!(app.world().resource::<super::FileWriteReservations>().is_empty());

    // 同一选区清脏后，原命令最终只提交一次。取消盘点可直接开始新确认。
    app.world_mut().resource_mut::<AnimationEditorState>().sessions.get_mut(&path).unwrap().saved_cursor = Some(0);
    send(&mut app, FileAction::Delete, sources.clone());
    send(&mut app, FileAction::Confirm, default());
    send(&mut app, FileAction::Cancel, default());
    assert!(records.0.lock().unwrap().is_empty());
    send(&mut app, FileAction::Delete, sources);
    send(&mut app, FileAction::Confirm, default());
    app.update();
    app.update();
    let recorded = records.0.lock().unwrap();
    let [request] = recorded.as_slice() else { panic!("原删除事务应恰好收到一次请求") };
    assert!(matches!(&request.operation, feathrise_editor_project_browser_model::file_operations::FileOperation::Delete { sources }
        if sources.overlaps(&path)));
}

#[test]
fn new_file_wrong_extension_keeps_name_prompt_for_correction() {
    use super::{messages::{FileManagerCommand, OpenFileWindow}, resources::FixedFileSelection, types::{FileAction, NamePrompt}};
    let mut app = App::new();
    app.init_resource::<FileManagerState>().init_resource::<super::FileWriteReservations>()
        .init_resource::<FixedFileSelection>().init_resource::<bevy::input_focus::InputFocus>()
        .add_message::<FileManagerCommand>().add_message::<OpenFileWindow>()
        .add_message::<super::messages::OpenAnimationPicker>()
        .add_message::<feathrise_editor_surface_model::types::OpenSurfaceTexturePicker>()
        .add_systems(Update, super::operations::control);
    app.world_mut().resource_mut::<FileManagerState>().prompt = Some(NamePrompt { action: FileAction::NewGlb,
        directory: PathBuf::from("C:/fixture"), sources: default(), value: "我的场景.txt".into(), initialized: true });
    app.world_mut().resource_mut::<Messages<FileManagerCommand>>().write(FileManagerCommand { action: FileAction::Confirm, path: None, sources: default() });
    app.update();
    let state = app.world().resource::<FileManagerState>();
    assert_eq!(state.prompt.as_ref().unwrap().value, "我的场景.txt");
    assert!(state.notice.contains(".glb"));
    assert!(super::operations::creation_extension_matches(FileAction::NewGlb, "我的场景.GLB"));
    assert!(super::operations::creation_extension_matches(FileAction::NewMarkdown, "说明.md"));
    assert!(super::operations::creation_extension_matches(FileAction::NewText, "笔记.txt"));
    assert!(!super::operations::creation_extension_matches(FileAction::NewText, "笔记.md"));
}

#[test]
fn animation_picker_confines_navigation_and_clears_stale_candidates() {
    use super::{messages::OpenAnimationPicker, types::ProjectMotionTarget};
    let mut app = App::new();
    app.add_plugins(MinimalPlugins);
    let root = PathBuf::from("C:/fixture/assets");
    let mut state = FileManagerState::default();
    state.open(PathBuf::from("C:/fixture/source"));
    let ordinary = state.windows[0].id;
    let target = ProjectMotionTarget { asset_root: root.clone(), path: "hero.glb".into(), generation: 7, tab: 3 };
    let mut request = OpenAnimationPicker { context: 1, directory: root.clone(), target: target.clone() };
    state.open_animation_picker(&request);
    assert_eq!(state.windows.len(), 1, "退役工程的开窗意图不能进入当前桌面");
    request.context = state.context;
    state.open_animation_picker(&request);
    let id = state.focused.unwrap();
    let picker = state.active_mut(id).unwrap();
    picker.entries = Arc::new(FileDirectory::new(&root, vec![
        FileEntry { path: root.join("motions.glb"), name: "motions.glb".into(), directory: false, bytes: 108 },
    ]));
    picker.loading = false;
    picker.select_picker_entry(0);
    picker.animation_picker_mut().unwrap().clip = Some(1);
    let revision = picker.revision;
    picker.navigate(root.join("../source"), true);
    assert_eq!(picker.revision, revision, "选择窗地址不能越出当前资产根");
    picker.refresh();
    assert!(picker.selection.is_empty());
    assert!(picker.animation_picker().unwrap().clip.is_none(), "目录换代后不能确认旧行片段");
    assert!(state.active(ordinary).unwrap().selection.is_empty());
    state.active_mut(id).unwrap().minimized = true;
    state.open_animation_picker(&request);
    assert_eq!(state.windows.len(), 2, "重复打开同一目标复用选择窗");
    assert!(!state.active(id).unwrap().minimized);
    let mut stale = target.clone();
    stale.generation += 1;
    state.finish_animation_picker(&stale);
    assert!(state.active(id).is_some(), "其他模型代次的回执不能关闭本次选择窗");
    state.close_stale_animation_picker(|current| current == &stale);
    assert!(state.active(id).is_none());
    assert!(state.active(ordinary).is_some());
}

fn project_navigation_app(operations: feathrise_editor_project_browser_model::DirectoryOperations) -> App {
    use bevy::tasks::{IoTaskPool, TaskPoolBuilder};
    // 分别以 --exact 运行时可指定单工作器。Bevy 任务池为进程共享，其他用例初始化后不能替换。
    if std::env::var("FEATHRISE_TEST_SINGLE_IO").as_deref() == Ok("1") {
        let io = IoTaskPool::get_or_init(|| TaskPoolBuilder::new().num_threads(1).build());
        assert_eq!(io.thread_num(), 1, "单工作器导航回归应在独立测试进程执行");
    }
    let mut app = App::new();
    app.add_plugins(MinimalPlugins).init_resource::<FileManagerState>().init_resource::<BrowserSessions>()
        .insert_resource(operations).add_systems(Update, (super::scan::poll, super::scan::start).chain());
    app
}

fn drain_scans(app: &mut App) {
    drive_until(app, |app| app.world().resource::<BrowserSessions>().tasks.is_empty());
}

fn drive_until(app: &mut App, ready: impl Fn(&App) -> bool) {
    drive_for(app, 2, ready);
}

fn drive_for(app: &mut App, timeout_seconds: u64, ready: impl Fn(&App) -> bool) {
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(timeout_seconds);
    while !ready(app) && std::time::Instant::now() < deadline {
        app.update();
        std::thread::yield_now();
    }
    assert!(ready(app), "等待测试后台任务或目录行超时");
}

#[test]
fn file_window_enter_respects_scene_modal_and_routes_one_frozen_path() {
    use super::{FixedFileSelection, OpenManagedFile};
    use crate::resources::SceneEditorState;
    let mut app = App::new();
    app.init_resource::<FileManagerState>().init_resource::<FixedFileSelection>()
        .init_resource::<bevy::input_focus::InputFocus>().init_resource::<ButtonInput<KeyCode>>()
        .init_resource::<ButtonInput<MouseButton>>().init_resource::<Time<Real>>()
        .insert_resource(SceneEditorState { open: true, new_scene_dialog_open: true, ..default() })
        .add_message::<bevy::input::mouse::MouseWheel>();
    feathrise_editor_file_manager::input::install(&mut app);
    super::input::install(&mut app);
    app.world_mut().spawn((Window { focused: true, ..default() }, bevy::window::PrimaryWindow));
    let folder = PathBuf::from("C:/fixture");
    let path = folder.join("目录.md");
    let id = {
        let mut files = app.world_mut().resource_mut::<FileManagerState>();
        files.open(folder.clone());
        let window = &mut files.windows[0];
        window.entries = Arc::new(FileDirectory::new(&folder, vec![FileEntry {
            path: path.clone(), name: "目录.md".into(), directory: false, bytes: 0,
        }]));
        window.loading = false;
        window.selection = vec![path.clone()].into();
        window.anchor = Some(0);
        window.id
    };
    app.world_mut().resource_mut::<ButtonInput<KeyCode>>().press(KeyCode::Enter);
    app.update();
    assert!(app.world().resource::<Messages<OpenManagedFile>>().is_empty());
    app.world_mut().resource_mut::<ButtonInput<KeyCode>>().reset_all();
    app.world_mut().resource_mut::<SceneEditorState>().new_scene_dialog_open = false;
    app.update();
    assert!(app.world().resource::<Messages<OpenManagedFile>>().is_empty(), "归还焦点不能重放旧按键");
    app.world_mut().resource_mut::<FileManagerState>().raise(id);
    app.world_mut().resource_mut::<ButtonInput<KeyCode>>().press(KeyCode::Enter);
    app.update();
    let requests: Vec<_> = app.world_mut().resource_mut::<Messages<OpenManagedFile>>().drain().map(|entry| entry.path).collect();
    assert_eq!(requests, vec![path]);
}
