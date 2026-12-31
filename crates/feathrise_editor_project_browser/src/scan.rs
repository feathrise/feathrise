//! 后台受检扫描，保留类型筛选所需的目录、文件、精确定位及片段顺序。

use std::{collections::VecDeque, fs::Metadata, path::{Path, PathBuf}, sync::atomic::{AtomicBool, Ordering}, time::{Duration, Instant}};
use feathrise_editor_project_browser_model::{
    AssetTypeFilter, DirectoryFilters, DirectoryQuery, DirectorySnapshot, EditorAssetEntry,
    FileEntryMetadata, FolderScope, file_operations::FileEntryStamp, hidden_author_directory, hidden_path, hidden_project_path,
    is_windows_drive_root, matches_file_name,
};
use feathrise_scene_content::SceneAssetKind;
use super::{filter::{GlbMetadata, ResourceTypes}, watch::{ScanCache, DirectoryWorker, ScanLocation, MAX_CACHED_FOLDERS}};

/// 根据扩展名判断场景编辑器可消费用途。
fn classify(path: &Path) -> SceneAssetKind {
    let extension = path
        .extension()
        .and_then(|value| value.to_str())
        .unwrap_or_default()
        .to_ascii_lowercase();
    match extension.as_str() {
        "glb" | "gltf" => SceneAssetKind::Scene,
        "png" | "jpg" | "jpeg" | "ktx2" => SceneAssetKind::Texture,
        _ if path
            .to_str()
            .is_some_and(|path| super::document_format(path).is_some()) =>
        {
            SceneAssetKind::Data // 文本仍属于数据资产，不增加会落盘的SceneAssetKind枚举值。
        }
        "r16" | "bin" => SceneAssetKind::Data,
        _ => SceneAssetKind::Unsupported,
    }
}

/// 把系统路径转换成AssetServer使用的正斜杠相对路径。
fn asset_relative_path(root: &Path, path: &Path) -> Result<String, String> {
    let relative = path
        .strip_prefix(root)
        .map_err(|_| format!("资产路径越过assets根：{}", path.display()))?;
    Ok(relative
        .components()
        .map(|part| part.as_os_str().to_string_lossy())
        .collect::<Vec<_>>()
        .join("/"))
}

/// 现有目录任务完成全部筛选及排序，列表和缩略图采用同一个快照。
pub(super) fn scan_directory(
    source: PathBuf, current_folder: String, query: DirectoryQuery<'_>, worker: &DirectoryWorker,
    publish: Option<&mut dyn FnMut(DirectorySnapshot)>,
) -> Result<DirectorySnapshot, String> {
    check_cancelled(query.cancelled)?;
    let scope = query.scope;
    let root_label = scope.root_label();
    let entry_label = scope.entry_label();
    let root = source
        .canonicalize()
        .map_err(|error| format!("无法定位{root_label}根{}：{error}", source.display()))?;
    let folder = if current_folder.is_empty() {
        root.clone()
    } else {
        let requested = root.join(&current_folder);
        requested.canonicalize()
            .map_err(|error| format!("无法打开{entry_label}目录{}：{error}", requested.display()))?
    };
    if !folder.starts_with(&root) {
        return Err(format!("{entry_label}目录越过{root_label}根：{}", folder.display()));
    }
    if matches!(scope, FolderScope::ProjectFiles) && hidden_project_path(&root, &folder) {
        return Err("工程文件目录指向隐藏的构建/Git/回收目录".into());
    }
    let asset_root = match scope {
        FolderScope::Assets => Some(root.clone()),
        FolderScope::ProjectFiles => query.asset_root.and_then(|path| path.canonicalize().ok())
            .filter(|asset_root| asset_root.starts_with(&root)),
        FolderScope::ProjectDiscovery { .. } => None,
    };
    let refresh_alias = if query.refresh && matches!(scope, FolderScope::ProjectDiscovery { .. }) {
        // 原目录若变成联接，仍要清除它作为真实子目录时留在父层的旧判断。
        let original = if current_folder.is_empty() { source } else { source.join(&current_folder) };
        original.parent().zip(original.file_name()).and_then(|(parent, name)| {
            Some(parent.canonicalize().ok()?.join(name))
        }).filter(|alias| alias != &folder)
    } else {
        None
    };
    let watch = if matches!(scope, FolderScope::ProjectDiscovery { .. }) {
        None // 工程选择可从磁盘根发起，只按请求读取，不订阅整棵目录树。
    } else if query.filters.kind != AssetTypeFilter::All {
        Some(notify::RecursiveMode::Recursive)
    } else {
        query.watch_folder.then_some(notify::RecursiveMode::NonRecursive)
    };
    let location = ScanLocation {
        context: query.context, root: root.clone(), folder: folder.clone(), scope, asset_root: asset_root.clone(),
    };
    worker.run(location, watch, &query, refresh_alias.as_deref(), |cache| {
        let source = CheckedFolder { root: &root, asset_root: asset_root.as_deref(), scope, cancelled: query.cancelled };
        source.snapshot(&folder, query.filters, query.reveal_file, cache, publish)
    })
}

struct CheckedFolder<'a> {
    root: &'a Path,
    asset_root: Option<&'a Path>,
    scope: FolderScope,
    cancelled: Option<&'a AtomicBool>,
}

struct ScanEntry {
    path: PathBuf,
    display_name: String,
    metadata: Metadata,
    is_link: bool,
}

#[derive(Default)]
struct DirectoryLayer {
    entries: Vec<ScanEntry>,
    has_manifest: bool,
}

impl CheckedFolder<'_> {
    fn manifest_names(&self) -> &'static [&'static str] {
        match self.scope {
            FolderScope::ProjectDiscovery { manifest_names } => manifest_names,
            _ => &[],
        }
    }

    fn read(&self, folder: &Path, visible_layer: bool) -> Result<DirectoryLayer, String> {
        check_cancelled(self.cancelled)?;
        match std::fs::read_dir(folder) {
            Ok(entries) => self.read_entries(folder, visible_layer, entries),
            Err(_) if !visible_layer && matches!(self.scope, FolderScope::ProjectDiscovery { .. }) => {
                // 目录可能禁止列举，但允许按已知名称访问清单。
                Ok(DirectoryLayer {
                    has_manifest: directory_has_manifest(folder, self.manifest_names()),
                    ..Default::default()
                })
            }
            Err(error) => Err(format!("读取{}目录{}失败：{error}", self.scope.entry_label(), folder.display())),
        }
    }

    fn read_entries(&self, folder: &Path, visible_layer: bool,
        directory: impl IntoIterator<Item = std::io::Result<std::fs::DirEntry>>,
    ) -> Result<DirectoryLayer, String> {
        let scope = self.scope;
        let root = self.root;
        let root_label = scope.root_label();
        let entry_label = scope.entry_label();
        let discovery = matches!(scope, FolderScope::ProjectDiscovery { .. });
        let manifest_names = self.manifest_names();
        let system_directories = if discovery {
            discovery_system_directories(folder, std::env::consts::OS)
        } else {
            &[]
        };
        let mut layer = DirectoryLayer::default();
        let mut incomplete = false;
        for entry in directory {
            check_cancelled(self.cancelled)?;
            // 完整目录不设置产品数量上限；IO、排序与真实内存申请仍全部留在唯一后台槽。
            let entry = match entry {
                Ok(entry) => entry,
                Err(_) if discovery => {
                    incomplete = true;
                    continue;
                }
                Err(error) => return Err(format!("读取目录项失败：{error}")),
            };
            let kind = if discovery { entry.file_type().ok() } else { None };
            let file_name = entry.file_name();
            let name_bytes = file_name.as_encoded_bytes();
            let manifest = manifest_names.iter().copied()
                .find(|name| name_bytes.eq_ignore_ascii_case(name.as_bytes()));
            if let Some(manifest) = manifest
                && (!visible_layer || name_bytes != manifest.as_bytes())
                && folder.join(manifest).is_file()
            {
                // 只在枚举到候选时探测固定文件名，沿用文件系统的大小写和链接解析规则。
                if !visible_layer {
                    return Ok(DirectoryLayer { has_manifest: true, ..Default::default() });
                }
                layer.has_manifest = true;
            }
            if !visible_layer && kind.is_some_and(|kind| !kind.is_dir()) {
                continue; // 清单已在当前枚举中检查，深层只保留可递归的目录。
            }
            let display_name = file_name.to_string_lossy().into_owned();
            let matching_file = visible_layer && (manifest_names.is_empty() || matches_file_name(&display_name, manifest_names));
            // 依赖、缓存和系统目录先剪枝；不匹配的普通文件无需再读取元数据。
            if kind.is_some_and(|kind| {
                kind.is_file() && !matching_file
                    || !kind.is_file() && ignored_discovery_directory(&display_name, system_directories)
            }) {
                continue;
            }
            let path = entry.path();
            if matches!(scope, FolderScope::ProjectFiles) && hidden_project_path(&root, &path) {
                continue; // 不枚举构建产物或Git内部目录，含同名链接与worktree的.git文件。
            }
            let metadata = if visible_layer && !discovery && cfg!(windows) {
                // 文件操作与预检使用同一份路径元数据。工程选择只交回路径，可用 Windows 枚举属性。
                std::fs::symlink_metadata(&path)
            } else {
                entry.metadata()
            };
            let mut metadata = match metadata {
                Ok(metadata) => metadata,
                Err(_) if discovery => {
                    incomplete = true;
                    continue;
                }
                Err(error) if entry_vanished(&path, &error) => continue,
                Err(error) => return Err(format!("读取{}元数据失败：{error}", path.display())),
            };
            // 递归筛选不跟随重解析点，避免循环、重复目录和目录范围意外扩张。
            let is_link = is_link(&metadata);
            if is_link {
                if !visible_layer { continue; }
                if discovery {
                    // 显式选择可以进入有效链接，当前行仍交回链接原路径给宿主校验。
                    let Ok(target) = std::fs::metadata(&path) else { continue; };
                    metadata = target;
                }
            }
            // 工程选择只交回路径，宿主打开时另行校验；只读浏览磁盘时避免逐项打开受保护目录。
            if !discovery {
                let resolved = match path.canonicalize() {
                    Ok(resolved) => resolved,
                    Err(error) if entry_vanished(&path, &error) => continue,
                    Err(error) => return Err(format!("解析{}失败：{error}", path.display())),
                };
                if !resolved.starts_with(root) {
                    return Err(format!("{entry_label}目录项越过{root_label}根：{}", path.display()));
                }
                if (scope == FolderScope::ProjectFiles || !visible_layer) && hidden_path(root, &resolved, scope) {
                    continue; // 目录别名同样受原浏览范围的隐藏项规则约束。
                }
            }
            let is_directory = metadata.is_dir();
            if !is_directory && (!metadata.is_file() || discovery && !matching_file) {
                continue;
            }
            if !is_directory && manifest.is_some_and(|name| name_bytes == name.as_bytes()) {
                layer.has_manifest = true; // 本层普通文件和清单链接共用行元数据，判断与文件名输入无关。
            }
            if matches!(scope, FolderScope::Assets)
                && is_directory
                && hidden_author_directory(&display_name)
            {
                continue; // 资产浏览器不暴露已从catalog移除的场景私有文件。
            }
            layer.entries.try_reserve(1).map_err(|error| {
                format!(
                    "{entry_label}目录{}无法分配完整条目列表：{error}",
                    folder.display()
                )
            })?;
            layer.entries.push(ScanEntry {
                path,
                display_name,
                metadata,
                is_link,
            });
        }
        if incomplete && !layer.has_manifest {
            layer.has_manifest = directory_has_manifest(folder, manifest_names);
        }
        Ok(layer)
    }

    fn snapshot(
        &self,
        folder: &Path,
        filters: &DirectoryFilters,
        reveal_file: Option<&str>,
        cache: &mut ScanCache,
        mut publish: Option<&mut dyn FnMut(DirectorySnapshot)>,
    ) -> Result<DirectorySnapshot, String> {
        let mut snapshot = DirectorySnapshot::default();
        let filename = filters.filename.to_lowercase();
        let filter = filters.kind;
        let with_glb = filter.needs_glb_metadata();
        let reveal_path = reveal_file.map(|path| self.root.join(path));
        let manifest_names = self.manifest_names();
        let layer = self.read(folder, true)?;
        let mut has_manifest = layer.has_manifest;
        if has_manifest {
            cache.remember_discovery_listing(folder, true);
        }
        let mut ready = layer.entries;
        let mut pending = Vec::new();
        if !manifest_names.is_empty() {
            // 先取直属清单和已证实的路径，避免一个还要递归的大目录挡住可操作行。
            let mut confirmed = Vec::new();
            for entry in ready {
                check_cancelled(self.cancelled)?;
                if entry.metadata.is_dir() {
                    if entry.is_link {
                        if !directory_has_manifest(&entry.path, manifest_names) { continue; }
                    } else if let Some(types) = cache.folder_types(&entry.path, false) {
                        if !types.has_matching_manifest() { continue; }
                    } else if directory_has_manifest(&entry.path, manifest_names) {
                        cache.remember_folder(entry.path.clone(), false, ResourceTypes::MATCHING_MANIFEST);
                    } else {
                        pending.push(entry);
                        continue;
                    }
                }
                confirmed.push(entry);
            }
            ready = confirmed;
        }
        let mut last_preview: Option<(usize, Instant)> = None;
        let mut publish_rows = |entries: &[EditorAssetEntry]| {
            let Some(publish) = publish.as_deref_mut() else { return; };
            // 空列表先交付可导航的目录地址，第一条匹配立即可点；后续行合并发布，限制快照投影频率。
            if last_preview.is_some_and(|(count, at)| count == entries.len()
                || count > 0 && at.elapsed() < Duration::from_millis(75)) { return; }
            let mut rows = entries.to_vec();
            sort_entries(&mut rows);
            publish(DirectorySnapshot { entries: rows, ..Default::default() });
            last_preview = Some((entries.len(), Instant::now()));
        };
        let mut ready = ready.into_iter();
        let mut waiting = pending.into_iter();
        let mut searching = VecDeque::new();
        let mut buffered = 0;
        loop {
            check_cancelled(self.cancelled)?;
            let entry = if let Some(entry) = ready.next() { entry } else {
                // 每次只读一个目录并轮转。总暂存达到目录缓存预算时，先收完最近一枝，
                // 避免盘根的每个深层目录都持有一叠宽列表；预算只影响顺序，不丢弃候选。
                let next = if buffered >= MAX_CACHED_FOLDERS {
                    searching.pop_back()
                } else {
                    waiting.next().map(|entry| (SubtreeWalk::new(entry.path.clone()), entry))
                        .or_else(|| searching.pop_front())
                };
                let Some((mut walk, entry)) = next else { break; };
                buffered -= walk.retained;
                publish_rows(&snapshot.entries);
                match walk.step(self, false, cache)? {
                    Some(types) if types.has_matching_manifest() => entry,
                    Some(_) => continue,
                    None => {
                        buffered += walk.retained;
                        searching.push_back((walk, entry));
                        continue;
                    }
                }
            };
            let is_directory = entry.metadata.is_dir();
            let mut animation = None;
            if is_directory {
                if !manifest_names.is_empty() && !has_manifest && !entry.is_link {
                    // 本层联接可以显示。只有真实后代的命中可以在整层结束前作为父目录的证据。
                    has_manifest = true;
                    cache.remember_discovery_listing(folder, true);
                }
                if filter == AssetTypeFilter::Asset
                    && self.asset_root.is_none_or(|root| {
                        !entry.path.starts_with(root) && !root.starts_with(&entry.path)
                    })
                {
                    continue; // 目录与登记根没有交集，里面不会有登记资产。
                }
                if filter != AssetTypeFilter::All
                    && (entry.is_link
                        || !SubtreeWalk::new(entry.path.clone())
                            .complete(self, with_glb, cache)?
                            .matches(filter))
                {
                    continue;
                }
            } else {
                if !filename.is_empty() && !entry.display_name.to_lowercase().contains(&filename) {
                    continue;
                }
                if filter != AssetTypeFilter::All {
                    let (types, metadata) = self.file_types(&entry, with_glb, cache)?;
                    if !types.matches(filter) {
                        if reveal_path.as_ref() == Some(&entry.path) {
                            return Err("当前类型筛选隐藏了定位目标，请选择「全部」后重试".into());
                        }
                        continue;
                    }
                    if filter == AssetTypeFilter::Animation && self.scope == FolderScope::Assets {
                        animation = metadata.map(|metadata| metadata.clips);
                    }
                }
            }
            let asset_path = asset_relative_path(self.root, &entry.path)?;
            if let Some(clips) = animation {
                snapshot.animations.insert(asset_path.clone(), clips);
            }
            snapshot.entries.try_reserve(1).map_err(|error| {
                format!("目录{}无法分配完整条目列表：{error}", folder.display())
            })?;
            snapshot.entries.push(EditorAssetEntry {
                asset_path,
                display_name: entry.display_name,
                is_directory,
                metadata: FileEntryMetadata {
                    bytes: entry.metadata.len(),
                    stamp: FileEntryStamp::from_metadata(Some(&entry.metadata)),
                },
                kind: if is_directory {
                    SceneAssetKind::Unsupported
                } else {
                    classify(&entry.path)
                },
            });
        }
        sort_entries(&mut snapshot.entries);
        if !manifest_names.is_empty() && !has_manifest {
            // 只有所有分支查完，才允许给这一层记下“没有工程”。
            cache.remember_discovery_listing(folder, false);
        }
        Ok(snapshot)
    }

    fn file_types(
        &self,
        entry: &ScanEntry,
        with_glb: bool,
        cache: &mut ScanCache,
    ) -> Result<(ResourceTypes, Option<GlbMetadata>), String> {
        check_cancelled(self.cancelled)?;
        let mut types = ResourceTypes::from_path(
            &entry.path,
            self.asset_root
                .is_some_and(|root| entry.path.starts_with(root)),
        );
        let metadata = (with_glb && types.matches(AssetTypeFilter::Glb))
            .then(|| cache.glbs.read(&entry.path, &entry.metadata, self.cancelled));
        check_cancelled(self.cancelled)?;
        if let Some(metadata) = &metadata {
            types.merge(metadata.types);
        }
        Ok((types, metadata))
    }
}

/// 资产筛选和工程发现使用同一后序遍历。每一步最多枚举一个目录，跨步只保存内存中的目录项。
struct SubtreeWalk {
    next: PathBuf,
    stack: Vec<WalkFolder>,
    retained: usize,
}

struct WalkFolder {
    entries: std::vec::IntoIter<ScanEntry>,
    path: PathBuf,
    types: ResourceTypes,
    retained: usize,
}

impl SubtreeWalk {
    fn new(next: PathBuf) -> Self { Self { next, stack: Vec::new(), retained: 0 } }

    fn complete(mut self, source: &CheckedFolder, with_glb: bool, cache: &mut ScanCache) -> Result<ResourceTypes, String> {
        loop {
            if let Some(types) = self.step(source, with_glb, cache)? { return Ok(types); }
        }
    }

    fn step(&mut self, source: &CheckedFolder, with_glb: bool, cache: &mut ScanCache) -> Result<Option<ResourceTypes>, String> {
        check_cancelled(source.cancelled)?;
        let path = std::mem::take(&mut self.next);
        let mut known = cache.folder_types(&path, with_glb);
        if known.is_none() {
            let mut layer = source.read(&path, false)?;
            if layer.has_manifest {
                cache.remember_folder(path, with_glb, ResourceTypes::MATCHING_MANIFEST);
                known = Some(ResourceTypes::MATCHING_MANIFEST);
            } else {
                // 同一分支中先查近期发生目录项变动的目录，命中后立即交付，旧目录仍逐个检查。
                if !source.manifest_names().is_empty() {
                    layer.entries.sort_by_cached_key(|entry| std::cmp::Reverse(entry.metadata.modified().ok()));
                }
                let retained = layer.entries.capacity() + 1; // 迭代器耗尽并弹栈前，整块目录项仍占内存。
                self.retained += retained;
                self.stack.push(WalkFolder { entries: layer.entries.into_iter(), path, types: ResourceTypes::default(), retained });
            }
        }
        if let Some(types) = known {
            if types.has_matching_manifest() {
                // 只记录实际通往清单的祖先，尚未走过的旁支保持未判定。
                for folder in self.stack.drain(..).rev() { cache.remember_folder(folder.path, with_glb, types); }
                return Ok(Some(types));
            }
            let Some(parent) = self.stack.last_mut() else { return Ok(Some(types)); };
            parent.types.merge(types);
        }
        loop {
            check_cancelled(source.cancelled)?;
            let folder = self.stack.last_mut().unwrap();
            if let Some(entry) = folder.entries.next() {
                if entry.metadata.is_dir() {
                    self.next = entry.path;
                    return Ok(None);
                }
                folder.types.merge(source.file_types(&entry, with_glb, cache)?.0);
            } else {
                let folder = self.stack.pop().unwrap();
                self.retained -= folder.retained;
                cache.remember_folder(folder.path, with_glb, folder.types);
                let Some(parent) = self.stack.last_mut() else { return Ok(Some(folder.types)); };
                parent.types.merge(folder.types);
            }
        }
    }
}

pub(super) fn check_cancelled(cancelled: Option<&AtomicBool>) -> Result<(), String> {
    if cancelled.is_some_and(|cancelled| cancelled.load(Ordering::Relaxed)) {
        return Err("目录扫描已取消".into());
    }
    Ok(())
}

fn sort_entries(entries: &mut [EditorAssetEntry]) {
    entries.sort_by(|left, right| {
        right.is_directory.cmp(&left.is_directory)
            .then_with(|| left.display_name.to_lowercase().cmp(&right.display_name.to_lowercase()))
            .then_with(|| left.asset_path.cmp(&right.asset_path)) // 同折叠名称按完整路径稳定排序。
    });
}

fn directory_has_manifest(path: &Path, names: &[&str]) -> bool {
    names.iter().any(|name| path.join(name).is_file())
}

fn ignored_discovery_directory(name: &str, system_directories: &[&str]) -> bool {
    const COMMON: &[&str] = &["node_modules", "target", ".git", ".next", ".venv", "__pycache__"];
    matches_file_name(name, COMMON) || matches_file_name(name, system_directories)
}

fn discovery_system_directories(folder: &Path, os: &str) -> &'static [&'static str] {
    // Unix 系统名单只在 / 生效，保留用户目录以及 /Volumes、/mnt、/media、/run/media 等挂载入口。
    match (os, folder == Path::new("/")) {
        ("windows", _) if is_windows_drive_root(folder) => &[
            "Windows", "Program Files", "Program Files (x86)", "ProgramData", "Recovery",
            "PerfLogs", "Documents and Settings", "$Recycle.Bin", "System Volume Information",
        ],
        ("macos", true) => &[
            "Applications", "Library", "System", "bin", "dev", "etc", "private", "sbin", "usr", "var",
            ".vol", ".fseventsd", ".Spotlight-V100", ".Trashes",
        ],
        ("linux", true) => &[
            "bin", "boot", "dev", "etc", "lib", "lib32", "lib64", "libx32", "lost+found", "proc",
            "sbin", "sys", "usr",
        ],
        _ => &[],
    }
}

/// 目录枚举后，场景保存可能把暂存文件原子改名。只跳过确实消失的目录项，
/// 不把断链、权限错误或整个目录丢失当成正常的空结果。
fn entry_vanished(path: &Path, error: &std::io::Error) -> bool {
    error.kind() == std::io::ErrorKind::NotFound
        && std::fs::symlink_metadata(path).is_err_and(|e| e.kind() == std::io::ErrorKind::NotFound)
        && path.parent().is_some_and(|folder| std::fs::symlink_metadata(folder)
            .is_ok_and(|metadata| metadata.is_dir() && !is_link(&metadata)))
}

fn is_link(metadata: &Metadata) -> bool {
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        metadata.file_attributes() & 0x400 != 0
    }
    #[cfg(not(windows))]
    metadata.file_type().is_symlink()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn scene_save_renaming_a_listed_stage_does_not_hide_the_cinematic() {
        use std::{fs, io::ErrorKind, time::{SystemTime, UNIX_EPOCH}};
        let nonce = SystemTime::now().duration_since(UNIX_EPOCH).unwrap().as_nanos();
        let root = std::env::temp_dir().canonicalize().unwrap()
            .join(format!("feathrise-scan-{}-{nonce}", std::process::id()));
        fs::create_dir(&root).unwrap();
        let stage = root.join(".scene.scene_manifest.json.scene-save-27608-8-1.stage");
        let manifest = root.join("scene.scene_manifest.json");
        let cinematic = root.join("intro.cinematic.json");
        fs::write(&stage, b"{}").unwrap();
        fs::write(&cinematic, b"{}").unwrap();
        let folder = CheckedFolder { root: &root, asset_root: Some(&root), scope: FolderScope::Assets, cancelled: None };
        // 先冻结系统枚举结果，再发布新文件。Windows 深层枚举可返回旧元数据，
        // 此时只有随后校验真实路径才能观察到文件消失。
        let list = || fs::read_dir(&root).unwrap().collect::<Vec<_>>();
        let visible = list();
        let nested = list();
        fs::rename(&stage, &manifest).unwrap();
        for (top, entries) in [(true, visible), (false, nested)] {
            let layer = folder.read_entries(&root, top, entries).unwrap();
            assert_eq!(layer.entries.len(), 1);
            assert_eq!(layer.entries[0].path, cinematic);
        }
        assert_eq!(folder.read(&root, true).unwrap().entries.len(), 2);
        assert!(!entry_vanished(&stage, &ErrorKind::PermissionDenied.into()));
        assert!(!entry_vanished(&manifest, &ErrorKind::NotFound.into()));
        fs::remove_file(cinematic).unwrap();
        fs::remove_file(manifest).unwrap();
        fs::remove_dir(&root).unwrap();
        assert!(!entry_vanished(&stage, &ErrorKind::NotFound.into()));
        assert!(folder.read(&root, true).is_err());
    }

    #[test]
    fn asset_extensions_have_typed_editor_roles() {
        assert_eq!(classify(Path::new("tree.glb")), SceneAssetKind::Scene);
        assert_eq!(classify(Path::new("grass.PNG")), SceneAssetKind::Texture);
        assert_eq!(classify(Path::new("density.ktx2")), SceneAssetKind::Texture);
        for path in [
            "README.MD", "shader.WGSL", "tool.py", "config.TOML", "dialogue.yarn", "README",
        ] {
            assert_eq!(classify(Path::new(path)), SceneAssetKind::Data, "{path}");
        }
        assert_eq!(classify(Path::new("sound.ogg")), SceneAssetKind::Unsupported);
    }

    #[test]
    fn author_trash_is_hidden_from_regular_asset_browsing() {
        assert!(hidden_path(Path::new("root"), Path::new("root/.trash"), FolderScope::Assets)); // 删除备份不能被误选为正式场景资产。
        assert!(!hidden_path(Path::new("root"), Path::new("root/terrain"), FolderScope::Assets)); // 普通场景私有目录仍可浏览。
    }

    #[cfg(windows)]
    #[test]
    fn discovery_ignores_system_names_only_at_windows_drive_roots() {
        for folder in [r"C:\", r"\\?\D:\"] {
            let names = discovery_system_directories(Path::new(folder), "windows");
            assert!(ignored_discovery_directory("programdata", names));
            assert!(ignored_discovery_directory("$Recycle.Bin", names));
            assert!(!ignored_discovery_directory("Users", names));
        }
        for folder in [r"C:\Users", r"\\server\share\"] {
            let names = discovery_system_directories(Path::new(folder), "windows");
            assert!(!ignored_discovery_directory("Windows", names));
            assert!(ignored_discovery_directory("NODE_MODULES", names));
        }
    }

    #[test]
    fn discovery_ignores_macos_system_names_only_at_root() {
        let names = discovery_system_directories(Path::new("/"), "macos");
        assert!(ignored_discovery_directory("System", names));
        assert!(ignored_discovery_directory(".Spotlight-V100", names));
        for name in ["Users", "Volumes", "Network", "home", "net", "proc"] {
            assert!(!ignored_discovery_directory(name, names), "{name}");
        }
        assert!(discovery_system_directories(Path::new("/Volumes/work"), "macos").is_empty());
    }

    #[test]
    fn discovery_ignores_linux_system_names_only_at_root() {
        let names = discovery_system_directories(Path::new("/"), "linux");
        assert!(ignored_discovery_directory("proc", names));
        assert!(ignored_discovery_directory("lib64", names));
        for name in ["home", "root", "mnt", "media", "run", "opt", "srv", "var", "Applications"] {
            assert!(!ignored_discovery_directory(name, names), "{name}");
        }
        let names = discovery_system_directories(Path::new("/run/media/user"), "linux");
        assert!(!ignored_discovery_directory("lib64", names));
        assert!(ignored_discovery_directory("target", names));
    }

    #[test]
    fn only_project_root_output_is_hidden_while_reserved_names_remain_global() {
        let root = Path::new("fixture-project");
        for path in ["output", "output/game.exe", "OUTPUT/assets/scene.glb",
            ".feathrise-export-stage", "src/.feathrise-export-stage/data", "src/target",
            "src/.git/config", "assets/.trash/deleted.glb"] {
            assert!(hidden_path(root, &root.join(path), FolderScope::ProjectFiles), "{path}");
        }
        for path in ["src/output", "src/output/module.rs", "assets/output/texture.png", "output_helpers"] {
            assert!(!hidden_path(root, &root.join(path), FolderScope::ProjectFiles), "{path}");
        }
    }
}
