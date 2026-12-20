//! 文件整理只在本轮独占临时目录验证；核对实际字节、边界拒绝和失败保留源。

use super::*;
use std::{fs, path::{Path, PathBuf}, time::{SystemTime, UNIX_EPOCH}};

pub(super) struct Fixture { root: PathBuf, parent: PathBuf, token: String }

impl Fixture {
    pub(super) fn new() -> Self {
        Self::under(std::env::temp_dir())
    }
    pub(super) fn under(parent: PathBuf) -> Self {
        let token = format!("file-operation-{}-{}", std::process::id(), SystemTime::now().duration_since(UNIX_EPOCH).unwrap().as_nanos());
        let root = parent.join(&token);
        fs::create_dir(&root).unwrap();
        fs::write(root.join(".owner"), token.as_bytes()).unwrap();
        fs::create_dir(root.join("source")).unwrap();
        fs::create_dir(root.join("destination")).unwrap();
        Self { root, parent, token }
    }
    pub(super) fn request(&self, operation: FileOperation) -> FileOperationRequest {
        FileOperationRequest { context: 1, allowed_roots: vec![self.root.clone()], operation, references: None }
    }
    pub(super) fn path(&self, relative: &str) -> PathBuf { self.root.join(relative) }
}

impl Drop for Fixture {
    fn drop(&mut self) {
        // 递归清理前再次验证绝对路径和本轮归属，只删除本测试create_dir成功创建的目录。
        let Ok(root) = self.root.canonicalize() else { return; };
        let Ok(parent) = self.parent.canonicalize() else { return; };
        if root.parent() == Some(parent.as_path()) && fs::read(root.join(".owner")).ok().as_deref() == Some(self.token.as_bytes()) {
            let _ = fs::remove_dir_all(root);
        }
    }
}

pub(super) fn execute(request: FileOperationRequest, cancelled: bool) -> (FileOperationReceipt, Result<(), String>) {
    let shared = Shared::default();
    let job = Job { id: 1, request, cancel: Arc::new(AtomicBool::new(cancelled)) };
    let mut receipt = FileOperationReceipt::new(1, 1, job.request.operation.kind());
    let mut current = None;
    let result = filesystem::execute(&job.request, &Control { shared: &shared, job: &job }, &mut receipt, &mut current);
    receipt.cancelled = cancelled;
    receipt.error = result.as_ref().err().filter(|error| error.as_str() != CANCELLED).cloned();
    receipt.finish(&job.request.operation, current);
    (receipt, result)
}

#[test]
fn browser_reveal_and_refresh_keep_the_file_identity_used_by_copy() {
    use feathrise_editor_project_browser_model::{
        DirectoryFilters, DirectoryWorker, browser::{BrowserRequest, FileLocation, ScanMode},
    };
    let fixture = Fixture::new();
    let root = fixture.path("source");
    fs::write(root.join("a.txt"), b"other").unwrap();
    fs::write(root.join("b.png"), b"original").unwrap();
    let operations = crate::directory_operations();
    let mut worker = DirectoryWorker::default();
    worker.ensure(operations);
    let browse = |selection, reveal, cancelled| (operations.browse)(BrowserRequest {
        location: FileLocation::Directory(root.clone()), initial_fallback: None,
        project: None, asset_root: Some(root.clone()), worker: worker.clone(), context: 1,
        filters: DirectoryFilters::default(), selection, reveal,
        mode: ScanMode::Textures(|name| name.ends_with(".png")), refresh: true,
        cancelled: Arc::new(AtomicBool::new(cancelled)), progress: None, resumed_rows: None,
    });
    let first = browse(FileSources::default(), Some("b.png".into()), false).unwrap();
    assert_eq!(first.reveal_index, Some(0)); // 以过滤后的行位置定位，不能错选同目录的 a.txt。
    assert_eq!(first.files.len(), 1);
    let refreshed = browse(first.selection, None, false).unwrap();
    let (_, result) = execute(fixture.request(FileOperation::Copy {
        sources: refreshed.selection.clone(), destination: fixture.path("destination"), conflict: ConflictPolicy::Fail,
    }), false);
    result.unwrap();
    assert_eq!(fs::read(fixture.path("destination/b.png")).unwrap(), b"original");

    fs::write(root.join("b.png"), b"replacement content").unwrap();
    let changed = browse(refreshed.selection, None, false).unwrap();
    assert!(changed.selection.is_empty()); // 同名新文件不能沿用旧选择。
    assert!(browse(FileSources::default(), None, true).is_err());
}

#[test]
fn copy_move_and_conflicts_preserve_actual_file_bytes() {
    let fixture = Fixture::new();
    fs::create_dir(fixture.path("source/nested")).unwrap();
    fs::write(fixture.path("source/nested/中文.txt"), b"actual disk content").unwrap();
    let operation = |conflict| FileOperation::Copy { sources: vec![fixture.path("source/nested")].into(), destination: fixture.path("destination"), conflict };
    let (receipt, result) = execute(fixture.request(operation(ConflictPolicy::Fail)), false);
    result.unwrap();
    assert_eq!(receipt.completed.len(), 1);
    assert_eq!(fs::read(fixture.path("destination/nested/中文.txt")).unwrap(), b"actual disk content");
    assert!(fixture.path("source/nested/中文.txt").exists());
    assert!(execute(fixture.request(operation(ConflictPolicy::Fail)), false).1.is_err());
    let (receipt, result) = execute(fixture.request(operation(ConflictPolicy::Skip)), false);
    result.unwrap();
    assert_eq!(receipt.skipped.len(), 1);
    execute(fixture.request(operation(ConflictPolicy::KeepBoth)), false).1.unwrap();
    assert_eq!(fs::read(fixture.path("destination/nested (2)/中文.txt")).unwrap(), b"actual disk content");
    execute(fixture.request(FileOperation::Move { sources: vec![fixture.path("source/nested")].into(), destination: fixture.path("destination"), conflict: ConflictPolicy::KeepBoth }), false).1.unwrap();
    assert!(!fixture.path("source/nested").exists());
    assert_eq!(fs::read(fixture.path("destination/nested (3)/中文.txt")).unwrap(), b"actual disk content");
}

#[cfg(any(windows, target_os = "linux", target_os = "android", target_os = "macos", target_os = "ios"))]
#[test]
fn copy_preserves_contents_beyond_legacy_folder_depth_limit() {
    let fixture = Fixture::new();
    // 规范化路径保留 Windows 扩展路径前缀，使夹具能实际创建超过旧 128 层限制的目录。
    let source = fixture.path("source").canonicalize().unwrap();
    let destination = fixture.path("destination").canonicalize().unwrap();
    let relative: PathBuf = (0..129).map(|_| "d").collect();
    fs::create_dir_all(source.join(&relative)).unwrap();
    let file = relative.join("leaf.txt");
    let bytes = b"deep folder contents";
    fs::write(source.join(&file), bytes).unwrap();

    let target = destination.join("source");
    let (receipt, result) = execute(fixture.request(FileOperation::Copy {
        sources: vec![source.clone()].into(), destination, conflict: ConflictPolicy::Fail,
    }), false);
    result.unwrap();

    assert_eq!(receipt.completed.len(), 1);
    let change = &receipt.completed[0];
    assert_eq!(change.source.as_deref(), Some(source.as_path()));
    assert_eq!(change.destination.as_deref(), Some(target.as_path()));
    assert!(change.source_retained);
    assert_eq!(fs::read(source.join(&file)).unwrap(), bytes);
    assert_eq!(fs::read(target.join(file)).unwrap(), bytes);
}

#[test]
fn create_and_rename_accept_native_unicode_filename_lengths() {
    let fixture = Fixture::new();
    // 两个文件名各 250 个 UTF-8 字节，可由 NTFS 和常见支持 255 字节名称的文件系统保存。
    let name = format!("{}.txt", "汉".repeat(82));
    let renamed = format!("{}.txt", "字".repeat(82));
    let parent = fixture.path("source").canonicalize().unwrap();
    let source = parent.join(&name);
    let target = parent.join(&renamed);

    execute(fixture.request(FileOperation::CreateFile {
        parent, name, kind: NewFileKind::Text,
    }), false).1.unwrap();
    assert_eq!(fs::read(&source).unwrap(), b"");
    fs::write(&source, b"file contents").unwrap();

    let (receipt, result) = execute(fixture.request(FileOperation::Rename {
        source: source.clone(), stamp: FileEntryStamp::Untracked, name: renamed,
    }), false);
    result.unwrap();
    assert_eq!(receipt.completed[0].destination.as_ref(), Some(&target));
    assert_eq!(fs::read(target).unwrap(), b"file contents");
    assert!(!source.exists());
}

#[test]
fn create_rename_and_parent_child_selection_use_real_paths() {
    let fixture = Fixture::new();
    execute(fixture.request(FileOperation::CreateFolder { parent: fixture.path("source"), name: "文件夹".into() }), false).1.unwrap();
    fs::write(fixture.path("source/文件夹/a.txt"), b"one copy").unwrap();
    execute(fixture.request(FileOperation::Rename { source: fixture.path("source/文件夹"), stamp: FileEntryStamp::Untracked, name: "renamed".into() }), false).1.unwrap();
    let (receipt, result) = execute(fixture.request(FileOperation::Copy { sources: vec![fixture.path("source/renamed"), fixture.path("source/renamed/a.txt")].into(), destination: fixture.path("destination"), conflict: ConflictPolicy::Fail }), false);
    result.unwrap();
    assert_eq!(receipt.completed.len(), 1, "父目录已包含的文件不能再复制一份");
    assert!(fixture.path("destination/renamed/a.txt").exists());
    assert!(!fixture.path("destination/a.txt").exists());
    assert!(execute(fixture.request(FileOperation::CreateFolder { parent: fixture.path("source"), name: "../escape".into() }), false).1.is_err());
    assert!(execute(fixture.request(FileOperation::Rename { source: fixture.path("source/renamed/a.txt"), stamp: FileEntryStamp::Untracked, name: "CON.txt".into() }), false).1.is_err());
}

#[test]
fn frozen_bulk_selection_moves_more_than_4096_files_through_the_queue() {
    use bevy::tasks::{IoTaskPool, TaskPool};
    use std::time::{Duration, Instant};

    let fixture = Fixture::new();
    let directory = fixture.path("source");
    let entries = (0..4097).map(|index| {
        let name = format!("{index:05}.txt");
        let path = directory.join(&name);
        fs::write(&path, b"fixture").unwrap();
        let stamp = FileEntryStamp::from_metadata(Some(&fs::metadata(&path).unwrap()));
        (FileEntry { path, name, directory: false, bytes: 7 }, stamp)
    });
    let directory_snapshot = Arc::new(FileDirectory::with_stamps(&directory, entries));
    let mut sources = FileSources::default();
    sources.select(&directory_snapshot, 0..directory_snapshot.len(), false);
    let later = directory.join("later.txt");
    fs::write(&later, b"added after selection").unwrap();

    IoTaskPool::get_or_init(TaskPool::new);
    let backend = service();
    let target = fixture.path("destination");
    let id = backend.enqueue(fixture.request(FileOperation::Move {
        sources: sources.clone(), destination: target.clone(), conflict: ConflictPolicy::Fail,
    })).unwrap();
    let deadline = Instant::now() + Duration::from_secs(90);
    let receipt = loop {
        if let Some(receipt) = backend.snapshot().and_then(|snapshot| {
            snapshot.completed.into_iter().find(|receipt| receipt.id == id)
        }) {
            break receipt;
        }
        assert!(Instant::now() < deadline, "后台大批移动未发布回执");
        std::thread::sleep(Duration::from_millis(10));
    };
    assert!(receipt.error.is_none(), "{:?}", receipt.error);
    assert_eq!(receipt.completed.len(), 4097);
    assert!(receipt.remaining_clipboard(&sources).unwrap().is_empty());
    assert_eq!(fs::read_dir(&target).unwrap().count(), 4097);
    assert_eq!(fs::read_dir(&directory).unwrap().count(), 1);
    assert_eq!(fs::read(later).unwrap(), b"added after selection");
    assert!(receipt.affects_directory(&directory));
    assert!(receipt.affects_directory(&target));
    assert!(!receipt.affects_directory(&fixture.root));
}

#[test]
fn independent_moves_retire_clipboard_items_across_multiple_receipts_before_paste() {
    use bevy::tasks::{IoTaskPool, TaskPool};
    use std::time::{Duration, Instant};

    let fixture = Fixture::new();
    let source = fixture.path("source");
    let dragged = fixture.path("destination");
    let copied = fixture.path("copied");
    let pasted = fixture.path("pasted");
    fs::create_dir(&copied).unwrap();
    fs::create_dir(&pasted).unwrap();
    for name in ["A.txt", "B.txt", "C.txt"] { fs::write(source.join(name), name).unwrap(); }
    let selected: FileSources = ["A.txt", "B.txt", "C.txt"].into_iter().map(|name| source.join(name)).collect::<Vec<_>>().into();
    IoTaskPool::get_or_init(TaskPool::new);
    let backend = service();
    assert!(backend.publish_clipboard(Some(FileClipboard { context: 1, generation: 7, through: 0, sources: selected })));
    let deadline = Instant::now() + Duration::from_secs(5);
    let submit = |operation: FileOperation| loop {
        match backend.enqueue(fixture.request(operation.clone())) {
            Ok(id) => break id,
            Err(error) if error == "文件任务正在更新，请重试" && Instant::now() < deadline => std::thread::yield_now(),
            Err(error) => panic!("{error}"),
        }
    };
    let clipboard_after = |through, finished| loop {
        if let Some(snapshot) = backend.snapshot()
            && snapshot.completed.iter().any(|receipt| receipt.id == finished)
            && let Some(clipboard) = snapshot.clipboard.filter(|clipboard| clipboard.through == through)
        {
            assert_eq!(clipboard.generation, 7);
            break clipboard.sources;
        }
        assert!(Instant::now() < deadline, "剪贴板未采用任务 #{finished} 后的快照");
        std::thread::sleep(Duration::from_millis(1));
    };
    let _first = submit(FileOperation::Move { sources: vec![source.join("A.txt")].into(), destination: dragged.clone(), conflict: ConflictPolicy::Fail });
    let second = submit(FileOperation::Move { sources: vec![source.join("B.txt")].into(), destination: dragged.clone(), conflict: ConflictPolicy::Fail });
    let remainder = clipboard_after(second, second);
    assert_eq!(remainder.len(), 1);
    assert_eq!(remainder.first(), Some(source.join("C.txt").as_path()));
    let copy = submit(FileOperation::Copy { sources: remainder, destination: copied.clone(), conflict: ConflictPolicy::Fail });
    let remainder = clipboard_after(second, copy);
    assert_eq!(remainder.first(), Some(source.join("C.txt").as_path()));
    let last = submit(FileOperation::Move { sources: remainder, destination: pasted.clone(), conflict: ConflictPolicy::Fail });
    assert!(clipboard_after(last, last).is_empty());
    assert_eq!(fs::read(dragged.join("A.txt")).unwrap(), b"A.txt");
    assert_eq!(fs::read(dragged.join("B.txt")).unwrap(), b"B.txt");
    assert_eq!(fs::read(copied.join("C.txt")).unwrap(), b"C.txt");
    assert_eq!(fs::read(pasted.join("C.txt")).unwrap(), b"C.txt");
    assert_eq!(fs::read_dir(source).unwrap().count(), 0);
}

#[test]
fn frozen_directory_selection_rejects_a_replaced_entry_before_any_move() {
    let fixture = Fixture::new();
    let directory = fixture.path("source");
    let target = fixture.path("destination");
    let snapshot = Arc::new(FileDirectory::with_stamps(&directory, ["a.txt", "b.txt"].map(|name| {
        let path = directory.join(name);
        fs::write(&path, b"original bytes").unwrap();
        let metadata = fs::metadata(&path).unwrap();
        (FileEntry { path, name: name.into(), directory: false, bytes: metadata.len() },
            FileEntryStamp::from_metadata(Some(&metadata)))
    })));
    let mut sources = FileSources::default();
    sources.select(&snapshot, 0..snapshot.len(), false);
    // 保留旧文件占用原文件 ID，再写入同路径的新文件，避免测试依赖 inode 回收或时间戳精度。
    fs::rename(directory.join("b.txt"), fixture.path("original-b.txt")).unwrap();
    fs::write(directory.join("b.txt"), b"replacement").unwrap();
    let (receipt, result) = execute(fixture.request(FileOperation::Move {
        sources, destination: target.clone(), conflict: ConflictPolicy::Fail,
    }), false);
    assert!(result.unwrap_err().contains("文件已变化"));
    assert!(receipt.completed.is_empty());
    assert_eq!(fs::read(directory.join("a.txt")).unwrap(), b"original bytes");
    assert_eq!(fs::read(directory.join("b.txt")).unwrap(), b"replacement");
    assert_eq!(fs::read_dir(target).unwrap().count(), 0);
}

#[test]
fn rename_rejects_a_replaced_file_after_the_input_opens() {
    let fixture = Fixture::new();
    let source = fixture.path("source/selected.txt");
    let original = fixture.path("original.txt");
    fs::write(&source, b"original file").unwrap();
    let stamp = FileEntryStamp::from_metadata(Some(&fs::metadata(&source).unwrap()));
    // 保留原对象，再在同一位置写入替代文件，确认旧弹窗不能改名新对象。
    fs::rename(&source, &original).unwrap();
    fs::write(&source, b"replacement bytes").unwrap();

    let (receipt, result) = execute(fixture.request(FileOperation::Rename {
        source: source.clone(), stamp, name: "renamed.txt".into(),
    }), false);
    assert!(result.unwrap_err().contains("文件已变化"));
    assert_eq!(receipt.failed.as_deref(), Some(source.as_path()));
    assert!(receipt.completed.is_empty());
    assert_eq!(fs::read(source).unwrap(), b"replacement bytes");
    assert_eq!(fs::read(original).unwrap(), b"original file");
    assert!(!fixture.path("source/renamed.txt").exists());
}

#[cfg(windows)]
#[test]
fn rename_accepts_scanned_directory_with_an_allocated_index() {
    use feathrise_editor_project_browser_model::{DirectoryFilters, DirectoryQuery, FolderScope};

    let fixture = Fixture::new();
    let source = fixture.path("source/selected");
    fs::create_dir(&source).unwrap();
    // NTFS 大目录按路径查询可能返回索引长度，目录枚举仍给出零长度。
    for index in 0..256 {
        fs::write(source.join(format!("file-{index:04}.txt")), []).unwrap();
    }
    let snapshot = (crate::directory_operations().create)().scan(fixture.path("source"), String::new(),
        DirectoryQuery { context: 1, scope: FolderScope::ProjectFiles, asset_root: None,
            filters: &DirectoryFilters::default(), reveal_file: None, refresh: false, watch_folder: false, cancelled: None },
    ).unwrap();
    let entry = snapshot.entries.iter().find(|entry| entry.asset_path == "selected").unwrap();
    let stamp = entry.metadata.stamp;
    assert!(matches!(stamp, FileEntryStamp::Captured(_)));

    let (_, result) = execute(fixture.request(FileOperation::Rename {
        source, stamp, name: "renamed".into(),
    }), false);
    result.unwrap();
    assert!(fixture.path("source/renamed/file-0255.txt").is_file());
}

#[test]
fn project_discovery_preserves_nested_project_paths() {
    use feathrise_editor_project_browser_model::{DirectoryFilters, DirectoryQuery, FolderScope};

    let fixture = Fixture::new();
    for file in [
        "workspaces/my-tree/game/feathrise.toml",
        "old-workspaces/old-game/editor-project.json",
        "rust-workspaces/examples/rust-game/Cargo.toml",
        "ignored/target/nested/feathrise.toml",
        "ignored/node_modules/nested/Cargo.toml",
        "manifest-name-directory/deep/feathrise.toml/README",
        "ordinary/readme.txt",
        "Cargo.toml",
    ] {
        let path = fixture.path("source").join(file);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, []).unwrap(); // 筛选只按清单文件存在性，正文留给打开流程校验。
    }
    let worker = (crate::directory_operations().create)();
    let list = |folder: &str, manifest_names| {
        worker.scan(fixture.path("source"), folder.into(), DirectoryQuery {
            context: 1, scope: FolderScope::ProjectDiscovery { manifest_names }, asset_root: None,
            filters: &DirectoryFilters::default(), reveal_file: None, refresh: false, watch_folder: false, cancelled: None,
        }).unwrap().entries.into_iter().map(|entry| entry.display_name).collect::<Vec<_>>()
    };
    let feathrise = &["feathrise.toml", "editor-project.json"];
    assert_eq!(list("", feathrise), ["old-workspaces", "workspaces"]);
    assert_eq!(list("workspaces", feathrise), ["my-tree"]);
    assert_eq!(list("workspaces/my-tree", feathrise), ["game"]);
    assert_eq!(list("workspaces/my-tree/game", feathrise), ["feathrise.toml"]);
    assert_eq!(list("", &["Cargo.toml"]), ["rust-workspaces", "Cargo.toml"]);
    // 深层目录恰好与清单同名时，可在「全部」浏览，但不能判定为工程。
    assert_eq!(list("", &[]), ["ignored", "manifest-name-directory", "old-workspaces", "ordinary", "rust-workspaces", "workspaces", "Cargo.toml"]);
    assert!(list("ignored", &[]).is_empty());
}

#[test]
fn project_discovery_can_enter_a_confirmed_row_before_siblings_finish() {
    use feathrise_editor_project_browser_model::{DirectoryFilters, DirectoryQuery, FolderScope};
    use std::sync::atomic::{AtomicBool, Ordering};

    let fixture = Fixture::new();
    for file in ["known/game/feathrise.toml", "direct/feathrise.toml",
        "pending/deep/game/feathrise.toml", "empty/notes.txt", "editor-project.json"] {
        let path = fixture.path("source").join(file);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, []).unwrap();
    }
    let worker = (crate::directory_operations().create)();
    let cancelled = AtomicBool::new(false);
    let filters = DirectoryFilters::default();
    let query = || DirectoryQuery {
        context: 1, scope: FolderScope::ProjectDiscovery { manifest_names: &["feathrise.toml", "editor-project.json"] },
        asset_root: None, filters: &filters, reveal_file: None, refresh: false,
        watch_folder: false, cancelled: Some(&cancelled),
    };
    worker.scan(fixture.path("source/known"), String::new(), query()).unwrap();
    let mut first = Vec::new();
    // 模拟点击第一批中的目录。若完整扫描先结束，就无法在回调中取消未查分支。
    let result = worker.scan_with_progress(fixture.path("source"), String::new(), query(), &mut |snapshot| {
        first = snapshot.entries.into_iter().map(|entry| entry.display_name).collect();
        cancelled.store(true, Ordering::Relaxed);
    });
    assert_eq!(first, ["direct", "known", "editor-project.json"]);
    assert!(result.is_err());

    cancelled.store(false, Ordering::Relaxed);
    let complete = worker.scan(fixture.path("source"), String::new(), query()).unwrap();
    assert_eq!(complete.entries.iter().map(|entry| entry.display_name.as_str()).collect::<Vec<_>>(),
        ["direct", "known", "pending", "editor-project.json"]);
    // 再次返回，所有直属分支均已判定，一次即能交付最终结果。
    worker.scan_with_progress(fixture.path("source"), String::new(), query(), &mut |_| {
        panic!("已判定的目录不应再次进入递归查找");
    }).unwrap();
}

#[test]
fn project_discovery_finds_shallow_siblings_before_finishing_a_deep_branch() {
    use feathrise_editor_project_browser_model::{DirectoryFilters, DirectoryQuery, FolderScope};

    let fixture = Fixture::new();
    let root = fixture.path("source/AppData");
    for folder in ["Local", "LocalLow", "Roaming", "backups", "tools"] { fs::create_dir_all(root.join(folder)).unwrap(); }
    let branches = fs::read_dir(&root).unwrap().map(|entry| entry.unwrap().path()).collect::<Vec<_>>();
    // 按本机枚举顺序让前四枝都很深，最后一枝的浅层清单不需要排在它们后面。
    for (index, branch) in branches.iter().enumerate() {
        let path = branch.join(if index + 1 == branches.len() { "project" } else { "a/b/c/d/game" });
        fs::create_dir_all(&path).unwrap();
        fs::write(path.join("feathrise.toml"), []).unwrap();
    }
    let worker = (crate::directory_operations().create)();
    let filters = DirectoryFilters::default();
    let query = DirectoryQuery {
        context: 1, scope: FolderScope::ProjectDiscovery { manifest_names: &["feathrise.toml"] },
        asset_root: None, filters: &filters, reveal_file: None, refresh: false, watch_folder: false, cancelled: None,
    };
    let mut first_match = None;
    let finished = worker.scan_with_progress(root, String::new(), query, &mut |snapshot| {
        if let Some(row) = snapshot.entries.first() { first_match.get_or_insert(row.display_name.clone()); }
    }).unwrap();
    assert_eq!(first_match.as_deref(), branches.last().unwrap().file_name().unwrap().to_str());
    assert_eq!(finished.entries.len(), branches.len());
}

#[test]
fn project_discovery_opens_a_proven_child_while_parent_is_still_scanning() {
    use feathrise_editor_project_browser_model::{DirectoryFilters, DirectoryQuery, FolderScope};
    use std::{sync::mpsc, time::Duration};

    let fixture = Fixture::new();
    let home = fixture.path("source/wcz");
    // 两枝都包含深层清单。无论文件系统用何种顺序枚举，都能在第一枝公布后暂停父查询。
    for branch in ["AppData", "other"] {
        for folder in ["Local/unmatched", "LocalLow/unmatched", "Roaming/project"] {
            fs::create_dir_all(home.join(branch).join(folder)).unwrap();
        }
        fs::write(home.join(branch).join("Roaming/project/feathrise.toml"), []).unwrap();
    }
    let filters = DirectoryFilters::default();
    let query = |refresh| DirectoryQuery {
        context: 1, scope: FolderScope::ProjectDiscovery { manifest_names: &["feathrise.toml"] },
        asset_root: None, filters: &filters, reveal_file: None, refresh, watch_folder: false, cancelled: None,
    };
    let worker = (crate::directory_operations().create)();
    let (paused, selected) = mpsc::channel();
    let (resume, paused_parent) = mpsc::channel();
    let (completed, result) = mpsc::channel();
    std::thread::scope(|threads| {
        let root = home.clone();
        let parent_worker = &worker;
        let parent = threads.spawn(move || {
            let mut gate = Some((paused, paused_parent));
            parent_worker.scan_with_progress(root, String::new(), query(false), &mut |snapshot| {
                if let Some(row) = snapshot.entries.first() && let Some((paused, release)) = gate.take() {
                    paused.send(row.display_name.clone()).unwrap();
                    release.recv().unwrap();
                }
            }).unwrap();
        });
        let selected = selected.recv_timeout(Duration::from_secs(10)).unwrap();
        let sibling = if selected == "AppData" { "other" } else { "AppData" };
        let sibling_manifest = home.join(sibling).join("Roaming/project/feathrise.toml");
        let child = home.join(&selected);
        fs::create_dir(child.join("unvisited")).unwrap();
        let child_root = home.clone();
        let stale_path = sibling_manifest.clone();
        let child_worker = &worker;
        threads.spawn(move || {
            let mut first = None;
            child_worker.scan_with_progress(child, String::new(), query(false), &mut |snapshot| {
                first.get_or_insert(snapshot.entries);
            }).unwrap();
            // 旧父查询尚未处理另一枝。F5 看到删除后，旧任务稍后即使再找到清单也不能写回。
            fs::remove_file(&stale_path).unwrap();
            let refreshed = child_worker.scan(child_root, String::new(), query(true)).unwrap();
            fs::write(stale_path, []).unwrap();
            completed.send((first, refreshed)).unwrap();
        });
        // 通道确认两次查询均在原父任务暂停时完成；超时只防回归造成测试进程死锁。
        let other_queries = result.recv_timeout(Duration::from_secs(10));
        resume.send(()).unwrap();
        parent.join().unwrap();
        let (first, refreshed) = other_queries.expect("父任务的进度回调阻塞了子目录或 F5");
        let first = first.expect("应该先交付已有证明的子目录");
        assert_eq!(first.iter().map(|row| row.display_name.as_str()).collect::<Vec<_>>(), ["Roaming"]);
        assert_eq!(refreshed.entries.len(), 1);
        assert_eq!(refreshed.entries[0].display_name, selected);
        fs::remove_file(sibling_manifest).unwrap();
        let current = worker.scan(home.clone(), String::new(), query(false)).unwrap();
        assert_eq!(current.entries.len(), 1, "旧父查询不能污染 F5 后的子树判断");
        assert_eq!(current.entries[0].display_name, selected);
    });
}

#[test]
fn project_discovery_reuses_completed_subtrees_until_a_scoped_refresh() {
    use feathrise_editor_project_browser_model::{DirectoryFilters, DirectoryQuery, FolderScope};

    let fixture = Fixture::new();
    let retired = fixture.path("source/history/retired/deep/feathrise.toml");
    let added = fixture.path("source/history/new/deep/feathrise.toml");
    let sibling = fixture.path("source/sibling/feathrise.toml");
    let rust = fixture.path("source/history/rust/deep/Cargo.toml");
    for path in [&retired, &added, &sibling, &rust] {
        fs::create_dir_all(path.parent().unwrap()).unwrap();
    }
    for path in [&retired, &sibling, &rust] {
        fs::write(path, []).unwrap();
    }
    let worker = (crate::directory_operations().create)();
    // 浮窗每次用当前目录作扫描根，仍应复用同一工作器已判定的绝对路径。
    let list = |folder: &str, manifest_names, refresh, filename: &str| {
        worker.scan(fixture.path("source").join(folder), String::new(), DirectoryQuery {
            context: 1,
            scope: FolderScope::ProjectDiscovery { manifest_names },
            asset_root: None,
            filters: &DirectoryFilters { filename: filename.to_owned(), ..Default::default() },
            reveal_file: None,
            refresh,
            watch_folder: false,
            cancelled: None,
        }).unwrap().entries.into_iter().map(|entry| entry.display_name).collect::<Vec<_>>()
    };
    let feathrise = &["feathrise.toml", "editor-project.json"];
    assert_eq!(list("history", feathrise, true, ""), ["retired"]);
    assert!(list("sibling", feathrise, false, "readme").is_empty());
    assert!(!worker.is_watching());

    // 两种外部变化作为确定性证据，避免用扫描耗时猜测是否重读了磁盘。
    fs::remove_file(&retired).unwrap();
    fs::remove_file(&sibling).unwrap();
    fs::write(&added, []).unwrap();
    assert_eq!(list("", &["Cargo.toml"], false, ""), ["history"]);
    assert_eq!(list("", &[], false, ""), ["history", "sibling"]);
    assert_eq!(list("", feathrise, false, ""), ["history", "sibling"]);
    assert_eq!(list("history", feathrise, false, ""), ["retired"]);
    assert_eq!(list("history", feathrise, true, ""), ["new"]);

    fs::remove_file(&added).unwrap();
    fs::remove_file(&rust).unwrap();
    assert_eq!(list("history", &[], true, ""), ["new", "retired", "rust"]);
    assert!(list("", &["Cargo.toml"], false, "").is_empty());
    assert_eq!(list("", feathrise, false, ""), ["sibling"]);
    assert!(list("", feathrise, true, "").is_empty());
}

#[cfg(windows)]
#[test]
fn project_discovery_refreshes_the_old_branch_when_a_directory_becomes_a_junction() {
    use feathrise_editor_project_browser_model::{DirectoryFilters, DirectoryQuery, FolderScope};

    let fixture = Fixture::new();
    let original = fixture.path("source/browse/real");
    fs::create_dir_all(original.join("game")).unwrap();
    fs::write(original.join("game/feathrise.toml"), []).unwrap();
    let worker = (crate::directory_operations().create)();
    let list = |path, refresh| {
        worker.scan(path, String::new(), DirectoryQuery {
            context: 1,
            scope: FolderScope::ProjectDiscovery { manifest_names: &["feathrise.toml"] },
            asset_root: None,
            filters: &DirectoryFilters::default(),
            reveal_file: None,
            refresh,
            watch_folder: false,
            cancelled: None,
        }).unwrap().entries.into_iter().map(|entry| entry.display_name).collect::<Vec<_>>()
    };
    assert_eq!(list(fixture.path("source"), false), ["browse"]);

    fs::rename(&original, fixture.path("old-real")).unwrap();
    make_test_junction(&original, &fixture.path("destination"));
    assert!(list(original, true).is_empty());
    assert!(list(fixture.path("source"), false).is_empty());
}

#[test]
fn failed_copy_reports_completed_failed_and_unprocessed_items() {
    let fixture = Fixture::new();
    for name in ["a.txt", "b.txt", "c.txt"] {
        fs::write(fixture.path("source").join(name), name.as_bytes()).unwrap();
    }
    let target = fixture.path("destination");
    fs::write(target.join("b.txt"), b"existing").unwrap();
    let (receipt, result) = execute(fixture.request(FileOperation::Copy {
        sources: ["a.txt", "b.txt", "c.txt"].map(|name| fixture.path("source").join(name)).to_vec().into(),
        destination: target.clone(), conflict: ConflictPolicy::Fail,
    }), false);
    assert!(result.is_err());
    assert_eq!(receipt.completed.len(), 1);
    assert_eq!(receipt.failed.as_deref().unwrap().file_name().unwrap(), "b.txt");
    assert_eq!(receipt.unprocessed, vec![fixture.path("source/c.txt")]);
    assert_eq!(fs::read(target.join("a.txt")).unwrap(), b"a.txt");
    assert_eq!(fs::read(target.join("b.txt")).unwrap(), b"existing");
    assert!(!target.join("c.txt").exists());
    assert!(receipt.affects_directory(&target));
    assert!(!receipt.affects_directory(&fixture.path("source")));
}

#[test]
fn create_files_write_empty_utf8_and_a_parser_validated_glb_scene() {
    let fixture = Fixture::new();
    for (kind, name) in [(NewFileKind::Text, "新建文本文档.txt"), (NewFileKind::Markdown, "新建Markdown.md"), (NewFileKind::Glb, "新建模型.glb")] {
        let (receipt, result) = execute(fixture.request(FileOperation::CreateFile { parent: fixture.path("source"), name: name.into(), kind }), false);
        result.unwrap();
        assert_eq!(receipt.kind, FileOperationKind::CreateFile);
        assert_eq!(receipt.completed.len(), 1);
        assert!(receipt.completed[0].source.is_none());
        assert!(!receipt.completed[0].source_retained);
        assert_eq!(receipt.completed[0].destination.as_ref(), Some(&fixture.path("source").canonicalize().unwrap().join(name)));
        let bytes = fs::read(fixture.path(&format!("source/{name}"))).unwrap();
        if kind == NewFileKind::Glb {
            // 解析实际文件并启用gltf的完整结构校验，不能只对magic或自行拼出的JSON断言。
            let glb = gltf::Gltf::from_slice(&bytes).expect("新建GLB必须可以作为独立文档打开");
            assert!(glb.blob.is_none(), "空场景不需要BIN块");
            assert_eq!(glb.scenes().count(), 1);
            assert_eq!(glb.default_scene().unwrap().index(), 0);
            assert_eq!(glb.default_scene().unwrap().nodes().count(), 0);
            assert_eq!(glb.nodes().count(), 0);
            assert_eq!(glb.meshes().count(), 0);
        } else {
            assert!(bytes.is_empty());
            assert_eq!(std::str::from_utf8(&bytes).unwrap(), "");
        }
    }
    assert_eq!(fs::read_dir(fixture.path("source")).unwrap().count(), 3, "成功后只留下正式文件，不留暂存目录");
}

#[test]
fn create_ui_layout_writes_editable_native_rust_without_overwriting_existing_code() {
    let fixture = Fixture::new();
    let request = |name: &str| fixture.request(FileOperation::CreateFile {
        parent: fixture.path("source"), name: name.into(), kind: NewFileKind::UiLayout,
    });
    let (receipt, result) = execute(request("新建界面.rs"), false);
    result.unwrap();
    let bytes = fs::read(fixture.path("source/新建界面.rs")).unwrap();
    let source = std::str::from_utf8(&bytes).unwrap();
    assert!(feathrise_ui_bsn::is_rust_ui_document(source));
    assert_eq!(feathrise_ui_bsn::UiLayout::parse_document(source).unwrap(), feathrise_ui_bsn::UiLayout::default());
    assert_eq!(receipt.completed.len(), 1);
    assert!(execute(request("新建界面.rs"), false).1.is_err());
    assert_eq!(fs::read(fixture.path("source/新建界面.rs")).unwrap(), bytes);
    assert!(execute(request("新建界面.bsn"), false).1.is_err());
    assert!(!fixture.path("source/新建界面.bsn").exists());
}

#[test]
fn new_scene_glb_uses_private_models_directory_without_replacing_an_asset() {
    let fixture = Fixture::new();
    let request = || fixture.request(FileOperation::CreateSceneGlb {
        parent: fixture.path("source"),
        name: "验收空 GLB.glb".into(),
    });
    let (receipt, result) = execute(request(), false);
    result.unwrap();
    let path = fixture.path("source/models/验收空 GLB.glb");
    assert_eq!(receipt.completed[0].destination.as_ref(), Some(&path.canonicalize().unwrap()));
    let bytes = fs::read(&path).unwrap();
    let glb = gltf::Gltf::from_slice(&bytes).unwrap();
    assert_eq!(glb.default_scene().unwrap().nodes().count(), 0);
    assert!(execute(request(), false).1.is_err());
    assert_eq!(fs::read(&path).unwrap(), bytes);
}

#[test]
fn create_files_reject_conflicts_and_invalid_names_without_changing_existing_bytes() {
    let fixture = Fixture::new();
    for (kind, name) in [(NewFileKind::Text, "existing.txt"), (NewFileKind::Markdown, "existing.md"), (NewFileKind::Glb, "existing.glb")] {
        let path = fixture.path(&format!("source/{name}"));
        fs::write(&path, b"unrelated author bytes").unwrap();
        let (receipt, result) = execute(fixture.request(FileOperation::CreateFile { parent: fixture.path("source"), name: name.into(), kind }), false);
        assert!(result.is_err(), "新建不允许覆盖同名文件");
        assert!(receipt.completed.is_empty());
        assert_eq!(fs::read(&path).unwrap(), b"unrelated author bytes");
    }
    fs::write(fixture.path("untouched.txt"), b"outside the chosen parent").unwrap();
    for name in ["../untouched.txt", "CON.txt", "name?.glb", "", "..", "trailing."] {
        let (receipt, result) = execute(fixture.request(FileOperation::CreateFile { parent: fixture.path("source"), name: name.into(), kind: NewFileKind::Text }), false);
        assert!(result.is_err(), "非法名称必须在写入前拒绝：{name}");
        assert!(receipt.completed.is_empty());
    }
    assert_eq!(fs::read(fixture.path("untouched.txt")).unwrap(), b"outside the chosen parent");
    assert_eq!(fs::read_dir(fixture.path("source")).unwrap().count(), 3, "失败不留下半文件或暂存目录");
}

#[test]
fn cancelled_or_unauthorized_file_creation_does_not_write_any_file() {
    let fixture = Fixture::new();
    for kind in [NewFileKind::Text, NewFileKind::Markdown, NewFileKind::Glb] {
        let operation = || FileOperation::CreateFile { parent: fixture.path("source"), name: "must-not-exist".into(), kind };
        let (receipt, result) = execute(fixture.request(operation()), true);
        assert!(result.is_err());
        assert!(receipt.completed.is_empty());
        let mut outside = fixture.request(operation());
        outside.allowed_roots = vec![fixture.path("destination")];
        let (receipt, result) = execute(outside, false);
        assert!(result.unwrap_err().contains("超出已打开目录"));
        assert!(receipt.completed.is_empty());
    }
    assert_eq!(fs::read_dir(fixture.path("source")).unwrap().count(), 0);
    assert_eq!(fs::read_dir(fixture.path("destination")).unwrap().count(), 0);
}

#[test]
fn self_descendant_root_outside_and_cancelled_requests_never_remove_source() {
    let fixture = Fixture::new();
    fs::write(fixture.path("source/file.txt"), b"keep me").unwrap();
    let descendant = FileOperation::Move { sources: vec![fixture.path("source")].into(), destination: fixture.path("source"), conflict: ConflictPolicy::Fail };
    assert!(execute(fixture.request(descendant), false).1.is_err());
    assert!(execute(fixture.request(FileOperation::Delete { sources: vec![fixture.root.clone()].into() }), false).1.is_err());
    let mut outside = fixture.request(FileOperation::Rename { source: fixture.path("source/file.txt"), stamp: FileEntryStamp::Untracked, name: "new.txt".into() });
    outside.allowed_roots = vec![fixture.path("destination")];
    assert!(execute(outside, false).1.is_err());
    let cancelled = fixture.request(FileOperation::Move { sources: vec![fixture.path("source/file.txt")].into(), destination: fixture.path("destination"), conflict: ConflictPolicy::Fail });
    assert!(execute(cancelled, true).1.is_err());
    assert_eq!(fs::read(fixture.path("source/file.txt")).unwrap(), b"keep me");
    assert!(!fixture.path("destination/file.txt").exists());
}

#[test]
fn old_staging_directory_is_never_removed_on_name_collision() {
    let fixture = Fixture::new();
    fs::write(fixture.path("source/file.txt"), b"copy").unwrap();
    let old_stage = fixture.path(&format!("destination/.feathrise-copy-{}-1-0-0", std::process::id()));
    fs::create_dir(&old_stage).unwrap();
    fs::write(old_stage.join("unrelated.txt"), b"preserve").unwrap();
    execute(fixture.request(FileOperation::Copy { sources: vec![fixture.path("source/file.txt")].into(), destination: fixture.path("destination"), conflict: ConflictPolicy::Fail }), false).1.unwrap();
    assert_eq!(fs::read(old_stage.join("unrelated.txt")).unwrap(), b"preserve");
}

#[test]
fn service_queue_has_backpressure_and_context_cancellation() {
    let fixture = Fixture::new();
    let backend = Backend::default();
    {
        let mut queue = backend.shared.queue.lock().unwrap();
        queue.running = true;
        for id in 0..MAX_QUEUE {
            queue.pending.push_back(Job { id: id as u64, request: fixture.request(FileOperation::CreateFolder { parent: fixture.path("source"), name: format!("folder{id}") }), cancel: Arc::new(AtomicBool::new(false)) });
        }
    }
    assert!(backend.is_busy());
    assert!(backend.enqueue(fixture.request(FileOperation::CreateFolder { parent: fixture.path("source"), name: "overflow".into() })).is_err());
    backend.cancel_context(1);
    assert!(backend.snapshot().unwrap().queued.iter().all(|job| job.cancel_requested));
    assert!(backend.enqueue(fixture.request(FileOperation::CreateFolder { parent: fixture.path("source"), name: "after-close".into() })).is_err());
    assert!(!Path::new(&fixture.path("source/overflow")).exists());
}

#[test]
fn unavailable_historical_root_does_not_block_valid_roots_or_grant_its_parent() {
    let fixture = Fixture::new();
    let missing = fixture.path("destination/no-longer-present");
    let mut request = fixture.request(FileOperation::CreateFolder { parent: fixture.path("source"), name: "valid-after-bad-address".into() });
    request.allowed_roots = vec![missing.clone(), fixture.path("source")];
    execute(request, false).1.unwrap();
    assert!(fixture.path("source/valid-after-bad-address").is_dir());

    fs::write(fixture.path("source/file.txt"), b"source stays inside valid root").unwrap();
    let mut request = fixture.request(FileOperation::Copy { sources: vec![fixture.path("source/file.txt")].into(),
        destination: fixture.path("destination"), conflict: ConflictPolicy::Fail });
    request.allowed_roots = vec![missing, fixture.path("source")];
    let (receipt, result) = execute(request, false);
    assert!(result.unwrap_err().contains("超出已打开目录"), "失效子根不能授权其父目录");
    assert!(receipt.completed.is_empty());
    assert_eq!(fs::read(fixture.path("source/file.txt")).unwrap(), b"source stays inside valid root");
    assert!(!fixture.path("destination/file.txt").exists());

    fs::write(fixture.path("destination/outside.txt"), b"outside source must stay").unwrap();
    let mut request = fixture.request(FileOperation::Move { sources: vec![fixture.path("destination/outside.txt")].into(),
        destination: fixture.path("source"), conflict: ConflictPolicy::Fail });
    request.allowed_roots = vec![fixture.path("destination/no-longer-present"), fixture.path("source")];
    assert!(execute(request, false).1.unwrap_err().contains("超出已打开目录"), "有效目标也不能授权越界源");
    assert_eq!(fs::read(fixture.path("destination/outside.txt")).unwrap(), b"outside source must stay");
    assert!(!fixture.path("source/outside.txt").exists());
}

#[test]
fn all_unavailable_or_file_roots_fail_before_any_mutation() {
    let fixture = Fixture::new();
    fs::write(fixture.path("destination/replaced-directory"), b"a file is not a directory root").unwrap();
    let mut request = fixture.request(FileOperation::CreateFolder { parent: fixture.path("source"), name: "must-not-create".into() });
    request.allowed_roots = vec![fixture.path("missing"), fixture.path("destination/replaced-directory")];
    let (receipt, result) = execute(request, false);
    assert!(result.unwrap_err().contains("均已失效或无法访问"));
    assert!(receipt.completed.is_empty());
    assert!(!fixture.path("source/must-not-create").exists());
    assert_eq!(fs::read(fixture.path("destination/replaced-directory")).unwrap(), b"a file is not a directory root");
}

#[cfg(windows)]
#[test]
fn case_only_rename_keeps_content_and_never_replaces_a_different_file() {
    let fixture = Fixture::new();
    fs::write(fixture.path("source/Case.TXT"), b"preserve case bytes").unwrap();
    execute(fixture.request(FileOperation::Rename { source: fixture.path("source/Case.TXT"), stamp: FileEntryStamp::Untracked, name: "case.txt".into() }), false).1.unwrap();
    let names = fs::read_dir(fixture.path("source")).unwrap().map(|entry| entry.unwrap().file_name()).collect::<Vec<_>>();
    assert!(names.iter().any(|name| name == "case.txt"));
    assert_eq!(fs::read(fixture.path("source/case.txt")).unwrap(), b"preserve case bytes");
    fs::write(fixture.path("source/another.txt"), b"another author").unwrap();
    assert!(execute(fixture.request(FileOperation::Rename { source: fixture.path("source/case.txt"), stamp: FileEntryStamp::Untracked, name: "another.txt".into() }), false).1.is_err());
    assert_eq!(fs::read(fixture.path("source/another.txt")).unwrap(), b"another author");
    assert_eq!(fs::read(fixture.path("source/case.txt")).unwrap(), b"preserve case bytes");
}

#[cfg(windows)]
#[test]
fn directory_junction_at_leaf_or_inside_selected_tree_is_rejected_without_touching_target() {
    let fixture = Fixture::new();
    fs::write(fixture.path("destination/author.txt"), b"junction target stays").unwrap();
    let junction = fixture.path("source/junction");
    make_test_junction(&junction, &fixture.path("destination"));
    for selected in [junction, fixture.path("source")] {
        let (_, result) = execute(fixture.request(FileOperation::Copy { sources: vec![selected].into(), destination: fixture.path("destination"), conflict: ConflictPolicy::Fail }), false);
        assert!(result.is_err(), "叶子和中间目录联接均不得作为普通目录遍历");
    }
    assert_eq!(fs::read(fixture.path("destination/author.txt")).unwrap(), b"junction target stays");
    assert!(!fixture.path("destination/source").exists());
}

#[cfg(windows)]
fn make_test_junction(junction: &Path, target: &Path) {
    use std::os::windows::process::CommandExt;
    // mklink/J仅创建本轮临时目录内的联接。它无需开发者模式，能覆盖Windows真实reparse目录行为。
    let result = std::process::Command::new("cmd").args(["/D", "/C"])
        .raw_arg(format!("mklink /J \"{}\" \"{}\"", junction.display(), target.display()))
        .creation_flags(0x0800_0000).output().unwrap();
    assert!(result.status.success(), "无法创建本轮联接夹具（{}）：{} {}", result.status, String::from_utf8_lossy(&result.stdout), String::from_utf8_lossy(&result.stderr));
}

#[cfg(windows)]
#[test]
#[ignore = "需要Windows开发者模式或符号链接创建权限；普通目录联接回归不需要该权限"]
fn file_symbolic_link_is_rejected_without_copying_its_target() {
    let fixture = Fixture::new();
    fs::write(fixture.path("destination/author.txt"), b"symbolic target stays").unwrap();
    std::os::windows::fs::symlink_file(fixture.path("destination/author.txt"), fixture.path("source/linked.txt"))
        .expect("本机须启用开发者模式或符号链接权限以创建真实文件链接夹具");
    let (_, result) = execute(fixture.request(FileOperation::Copy { sources: vec![fixture.path("source/linked.txt")].into(), destination: fixture.path("destination"), conflict: ConflictPolicy::Fail }), false);
    assert!(result.is_err());
    assert!(!fixture.path("destination/linked.txt").exists());
    assert_eq!(fs::read(fixture.path("destination/author.txt")).unwrap(), b"symbolic target stays");
}
