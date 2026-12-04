//! 目录扫描槽内的文件监听与子树缓存，主线程只读取原子刷新标记。

use std::{
    collections::{HashMap, HashSet},
    path::{Path, PathBuf},
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, Ordering},
        mpsc::{Receiver, sync_channel},
    },
};

use notify::{
    EventKind, RecommendedWatcher, RecursiveMode, Watcher,
    event::{AccessKind, AccessMode, CreateKind, ModifyKind, RemoveKind},
};

use feathrise_editor_project_browser_model::{DirectoryQuery, FolderScope, hidden_path};
use super::filter::{GlbMetadataCache, ResourceTypes};

pub(super) const MAX_CACHED_FOLDERS: usize = 32_768;

#[derive(Clone, Default)]
pub(super) struct DirectoryWorker {
    state: Arc<Mutex<DirectoryCache>>,
    dirty: Arc<AtomicBool>,
    refresh: Arc<AtomicBool>,
    watching: Arc<AtomicBool>,
}

impl DirectoryWorker {
    pub(super) fn take_changed(&self) -> bool {
        self.dirty.swap(false, Ordering::AcqRel)
    }

    pub(super) fn request_refresh(&self) {
        self.refresh.store(true, Ordering::Release);
    }

    pub(super) fn is_watching(&self) -> bool {
        self.watching.load(Ordering::Acquire)
    }

    pub(super) fn clear(&self) {
        *self.state.lock().unwrap() = DirectoryCache::default();
        self.watching.store(false, Ordering::Release);
        self.dirty.store(false, Ordering::Release);
    }

    pub(super) fn run<T>(
        &self, location: ScanLocation, watch: Option<RecursiveMode>, query: &DirectoryQuery, refresh_alias: Option<&Path>,
        operation: impl FnOnce(&mut ScanCache<'_>) -> Result<T, String>,
    ) -> Result<T, String> {
        let mut cache = self.state.lock().unwrap();
        // 解析目标路径期间也可能发生换代，已取消的请求不能再替新目录重置缓存。
        super::scan::check_cancelled(query.cancelled)?;
        let scope = location.scope;
        let discovery = matches!(location.scope, FolderScope::ProjectDiscovery { .. });
        let moved = cache.location.as_ref() != Some(&location);
        if moved {
            cache.folders.clear();
            if !discovery || cache.location.as_ref().is_none_or(|old| {
                old.context != location.context || !matches!(old.scope, FolderScope::ProjectDiscovery { .. })
            }) {
                cache.projects.clear();
            }
            if cache
                .location
                .as_ref()
                .is_none_or(|old| old.root != location.root || old.context != location.context)
            {
                cache.glbs = GlbMetadataCache::default();
            } else {
                cache.invalidate_changes();
            }
            cache.watch = None;
        }
        if self.refresh.swap(false, Ordering::AcqRel) || query.refresh {
            if discovery {
                // 两档都换一代。旧任务只握有已取空的槽，即使在 F5 之后收尾也不能写回旧判断。
                for slot in cache.projects.values_mut() {
                    let mut folders = slot.lock().unwrap().take().unwrap();
                    folders.invalidate(&location.folder);
                    if let Some(alias) = refresh_alias { folders.invalidate(alias); }
                    *slot = Arc::new(Mutex::new(Some(folders)));
                }
            } else {
                cache.folders.clear();
                cache.glbs = GlbMetadataCache::default();
            }
        }
        cache.location = Some(location);
        if let Some(mode) = watch.filter(|_| cache.watch.is_none()) {
            cache.watch =
                DirectoryWatch::start(cache.location.as_ref().unwrap(), mode, Arc::clone(&self.dirty));
        }
        cache.invalidate_changes();
        self.watching.store(cache.watch.is_some(), Ordering::Release);
        if let FolderScope::ProjectDiscovery { manifest_names } = scope {
            let folders = if manifest_names.is_empty() { ScanFolders::Unwatched } else {
                ScanFolders::Discovery(cache.projects.entry(scope)
                    .or_insert_with(|| Arc::new(Mutex::new(Some(ManifestFolders::default())))).clone())
            };
            // 同窗中父目录可继续查找，子目录可立即开始。磁盘读取、排序及进度回调均在锁外。
            drop(cache);
            return operation(&mut ScanCache { folders, glbs: &mut GlbMetadataCache::default() });
        }
        let DirectoryCache { folders, glbs, watch, .. } = &mut *cache;
        let folders = if watch.is_some() { ScanFolders::Watched(folders) } else { ScanFolders::Unwatched };
        operation(&mut ScanCache { folders, glbs })
    }
}

#[derive(PartialEq, Eq)]
pub(super) struct ScanLocation {
    pub(super) context: u64,
    pub(super) root: PathBuf,
    pub(super) folder: PathBuf,
    pub(super) scope: FolderScope,
    pub(super) asset_root: Option<PathBuf>,
}

#[derive(Default)]
struct DirectoryCache {
    location: Option<ScanLocation>,
    watch: Option<DirectoryWatch>,
    glbs: GlbMetadataCache,
    folders: FolderTypes,
    projects: HashMap<FolderScope, Arc<Mutex<Option<ManifestFolders>>>>,
}

type FolderTypes = HashMap<PathBuf, (bool, ResourceTypes)>;

pub(super) struct ScanCache<'a> {
    folders: ScanFolders<'a>,
    pub(super) glbs: &'a mut GlbMetadataCache,
}

enum ScanFolders<'a> {
    Unwatched,
    Watched(&'a mut FolderTypes),
    Discovery(Arc<Mutex<Option<ManifestFolders>>>),
}

impl ScanCache<'_> {
    pub(super) fn folder_types(&self, path: &Path, with_glb: bool) -> Option<ResourceTypes> {
        match &self.folders {
            ScanFolders::Unwatched => None,
            ScanFolders::Watched(folders) => folders.get(path)
                .filter(|(complete, _)| *complete || !with_glb).map(|(_, types)| *types),
            ScanFolders::Discovery(slot) => slot.lock().unwrap().as_ref()?.get(path)
                .map(|found| if found { ResourceTypes::MATCHING_MANIFEST } else { ResourceTypes::default() }),
        }
    }

    pub(super) fn remember_folder(&mut self, path: PathBuf, with_glb: bool, types: ResourceTypes) {
        match &mut self.folders {
            ScanFolders::Watched(folders) if folders.len() < MAX_CACHED_FOLDERS || folders.contains_key(&path) => {
                folders.insert(path, (with_glb, types));
            }
            ScanFolders::Discovery(slot) => {
                if let Some(folders) = slot.lock().unwrap().as_mut() {
                    folders.remember(path, types.has_matching_manifest(), false);
                }
            }
            _ => {}
        }
    }

    pub(super) fn remember_discovery_listing(&mut self, path: &Path, has_manifest: bool) {
        if let ScanFolders::Discovery(slot) = &self.folders && let Some(folders) = slot.lock().unwrap().as_mut() {
            folders.remember(path.to_path_buf(), has_manifest, true);
        }
    }
}

#[derive(Default)]
struct ManifestFolders {
    found: HashSet<PathBuf>,
    empty: HashSet<PathBuf>,
}

impl ManifestFolders {
    fn get(&self, path: &Path) -> Option<bool> {
        if self.found.contains(path) { Some(true) } else { self.empty.contains(path).then_some(false) }
    }

    fn remember(&mut self, path: PathBuf, found: bool, listing: bool) {
        let previous = self.get(&path);
        if previous == Some(found) { return; }
        if listing {
            // 新命中推翻祖先的未命中；原命中消失才会推翻正向证明。其他分支的证据仍可立即导航。
            for parent in path.ancestors().skip(1) {
                if found { self.empty.remove(parent); } else if previous == Some(true) { self.found.remove(parent); }
            }
        }
        self.found.remove(&path);
        self.empty.remove(&path);
        if self.found.len() + self.empty.len() >= MAX_CACHED_FOLDERS {
            if !listing && !found { return; }
            // AppData 等大目录积累大量空枝后，仍要留下通往清单的路径，进入子目录可直接显示它。
            let victims = if self.empty.is_empty() { &mut self.found } else { &mut self.empty };
            let evicted = victims.iter().next().unwrap().clone();
            victims.remove(&evicted);
        }
        if found { self.found.insert(path); } else { self.empty.insert(path); }
    }

    fn invalidate(&mut self, path: &Path) {
        for folders in [&mut self.found, &mut self.empty] {
            for parent in path.ancestors() { folders.remove(parent); }
            folders.retain(|folder| !folder.starts_with(path));
        }
    }
}

impl DirectoryCache {
    fn invalidate_changes(&mut self) {
        let Some(watch) = &self.watch else {
            return;
        };
        if watch.overflow.swap(false, Ordering::AcqRel) {
            self.folders.clear();
            self.glbs = GlbMetadataCache::default();
        }
        // 收件有固定容量和单次读取上限，快速改写不会把后台目录扫描饿死。
        for change in watch.changes.try_iter().take(128) {
            invalidate_folder_types(&mut self.folders, &change.path, change.subtree);
            self.glbs.invalidate(&change.path, change.subtree);
        }
    }
}

fn invalidate_folder_types(folders: &mut FolderTypes, path: &Path, subtree: bool) {
    for parent in path.ancestors() { folders.remove(parent); }
    if subtree {
        // 同名目录删掉再创建时，旧目录后代的命中位不能被误用。
        folders.retain(|folder, _| !folder.starts_with(path));
    }
}

struct DirectoryWatch {
    _watcher: RecommendedWatcher,
    changes: Receiver<ChangedPath>,
    overflow: Arc<AtomicBool>,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn discovery_keeps_the_manifest_witness_when_empty_branches_fill_the_cache() {
        let mut folders = ManifestFolders {
            empty: (0..MAX_CACHED_FOLDERS).map(|index| PathBuf::from(format!("empty/{index}"))).collect(),
            ..Default::default()
        };
        let witness = Path::new("wcz/AppData/Roaming/project");
        for directory in witness.ancestors().filter(|path| !path.as_os_str().is_empty()) {
            folders.remember(directory.to_owned(), true, false);
        }
        assert_eq!(folders.found.len() + folders.empty.len(), MAX_CACHED_FOLDERS);
        assert!(witness.ancestors().filter(|path| !path.as_os_str().is_empty())
            .all(|path| folders.get(path) == Some(true)));
    }
}

struct ChangedPath {
    path: PathBuf,
    subtree: bool,
}

impl DirectoryWatch {
    fn start(location: &ScanLocation, mode: RecursiveMode, dirty: Arc<AtomicBool>) -> Option<Self> {
        let (send, changes) = sync_channel(128);
        let overflow = Arc::new(AtomicBool::new(false));
        let lost = Arc::clone(&overflow);
        let (root, folder, scope) = (
            location.root.clone(),
            location.folder.clone(),
            location.scope,
        );
        let on_change = move |result: notify::Result<notify::Event>| {
            let Ok(event) = result else {
                lost.store(true, Ordering::Release);
                dirty.store(true, Ordering::Release);
                return;
            };
            if event.need_rescan() || event.paths.is_empty() {
                lost.store(true, Ordering::Release);
                dirty.store(true, Ordering::Release);
                return;
            }
            if matches!(event.kind, EventKind::Access(access) if access != AccessKind::Close(AccessMode::Write)) {
                return; // 解析器自身读取 GLB 不应反过来触发无限刷新。
            }
            let subtree = !matches!(event.kind,
                EventKind::Create(CreateKind::File) | EventKind::Remove(RemoveKind::File)
                    | EventKind::Modify(ModifyKind::Data(_)) | EventKind::Access(_));
            for path in event.paths {
                let Some(path) = event_path(&folder, &path) else {
                    // 此 watcher 只属于当前目录。遇到无法映射的路径时使缓存失效，兼容系统路径别名。
                    lost.store(true, Ordering::Release);
                    dirty.store(true, Ordering::Release);
                    continue;
                };
                if hidden_path(&root, &path, scope) {
                    continue;
                }
                if send.try_send(ChangedPath { path, subtree }).is_err() {
                    lost.store(true, Ordering::Release); // 容量满时重新建立当前子树，保留最终状态。
                }
                dirty.store(true, Ordering::Release);
            }
        };
        let mut watcher = RecommendedWatcher::new(on_change, notify::Config::default().with_follow_symlinks(false)).ok()?;
        watcher
            .watch(&location.folder, mode)
            .ok()?;
        Some(Self {
            _watcher: watcher,
            changes,
            overflow,
        })
    }
}

fn event_path(folder: &Path, path: &Path) -> Option<PathBuf> {
    if let Ok(relative) = path.strip_prefix(folder) {
        return Some(folder.join(relative));
    }
    #[cfg(windows)]
    {
        use std::path::{Component, Prefix};
        let mut parts = path.components();
        for parent in folder.components() {
            let part = parts.next()?;
            let matches = match (parent, part) {
                (Component::Prefix(left), Component::Prefix(right)) => {
                    match (left.kind(), right.kind()) {
                        (
                            Prefix::VerbatimDisk(left) | Prefix::Disk(left),
                            Prefix::VerbatimDisk(right) | Prefix::Disk(right),
                        ) => left.eq_ignore_ascii_case(&right),
                        (
                            Prefix::VerbatimUNC(left_host, left_share)
                            | Prefix::UNC(left_host, left_share),
                            Prefix::VerbatimUNC(right_host, right_share)
                            | Prefix::UNC(right_host, right_share),
                        ) => {
                            left_host.eq_ignore_ascii_case(right_host)
                                && left_share.eq_ignore_ascii_case(right_share)
                        }
                        _ => left == right,
                    }
                }
                _ => parent.as_os_str().eq_ignore_ascii_case(part.as_os_str()),
            };
            if !matches {
                return None;
            }
        }
        return Some(folder.join(parts.as_path()));
    }
    #[cfg(not(windows))]
    None
}
