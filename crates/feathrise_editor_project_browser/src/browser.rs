//! 文件窗口的目录与选择器扫描。路径解析、筛选、元数据和选择重绑在原 IO 槽内一次完成。

use std::{
    path::{Path, PathBuf},
    sync::{Arc, atomic::Ordering},
};
use feathrise_editor_project_browser_model::{
    DirectoryQuery, DirectorySnapshot, FolderScope,
    browser::{BrowserRequest, BrowserSnapshot, FileLocation, ScanMode},
    file_operations::{FileDirectory, FileEntry, FileSources, platform_path},
};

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

pub(super) fn directory(request: BrowserRequest) -> Result<BrowserSnapshot, String> {
    let BrowserRequest {
        location, initial_fallback, project, asset_root, worker, context, filters, selection,
        reveal, mode, refresh, cancelled, progress, mut resumed_rows,
    } = request;
    crate::scan::check_cancelled(Some(&cancelled))?;
    let path = match location {
        FileLocation::Drives => return drive_list(),
        FileLocation::Directory(path) => match initial_fallback {
            Some(fallback) => project_start_directory(&path, &fallback)?,
            None => path,
        },
    };
    let reveal = reveal.as_deref();
    if !path.is_absolute() {
        return Err("目录地址必须为绝对路径".into());
    }
    let project_picker = matches!(mode, ScanMode::ProjectPicker(_));
    let requested = if project_picker {
        // 工程选择保留联接和映射盘符，由目录工作器解析真实路径，只做一次文件系统校验。
        path.clone()
    } else {
        let metadata = std::fs::symlink_metadata(&path)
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
    if matches!(mode, ScanMode::AssetPicker | ScanMode::Textures(_)) && !assets {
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
    let browser_root = if project_picker { platform_path(&path) } else { root };
    let directory_key = if project_picker { &browser_root } else { &requested };
    let prepare = |mut snapshot: DirectorySnapshot| -> Result<BrowserSnapshot, String> {
        crate::scan::check_cancelled(Some(&cancelled))?;
        if let ScanMode::Textures(accepts) = mode {
            snapshot.entries.retain(|entry| entry.is_directory || accepts(&entry.asset_path));
        }
        // 排序后的定位和目录索引都在同一个 IO 任务生成。
        let reveal_index = reveal.map(|path| {
            snapshot.file_index(path)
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
        crate::scan::check_cancelled(Some(&cancelled))?;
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
            ScanMode::ProjectPicker(manifest_names) => FolderScope::ProjectDiscovery { manifest_names },
            _ if assets => FolderScope::Assets,
            _ => FolderScope::ProjectFiles,
        },
        asset_root: asset_root.as_deref(),
        filters: &filters,
        reveal_file: reveal,
        refresh,
        watch_folder: false,
        cancelled: Some(&cancelled),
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
