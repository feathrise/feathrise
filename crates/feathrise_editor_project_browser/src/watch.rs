//! 目录扫描槽内的文件监听与子树缓存，主线程只读取原子刷新标记。

use std::{
    collections::HashMap,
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

use feathrise_editor_project_browser_model::{FolderScope, hidden_path};
use super::filter::{GlbMetadataCache, ResourceTypes};

const MAX_CACHED_FOLDERS: usize = 32_768;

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

    /// 该锁只由已占用目录扫描槽的 IO 任务使用。监视器安装、析构和缓存回收也留在同一任务。
    pub(super) fn run<T>(&self, operation: impl FnOnce(&mut DirectoryCache) -> T) -> T {
        let mut cache = self.state.lock().expect("目录缓存仅由原扫描槽持有");
        let result = operation(&mut cache);
        self.watching
            .store(cache.watch.is_some(), Ordering::Release);
        result
    }

    pub(super) fn clear(&self) {
        self.run(|cache| *cache = DirectoryCache::default());
        self.dirty.store(false, Ordering::Release);
    }

    pub(super) fn prepare(
        &self, cache: &mut DirectoryCache, location: ScanLocation, watch: Option<RecursiveMode>,
        refresh: bool, refresh_alias: Option<&Path>,
    ) {
        let discovery = matches!(location.scope, FolderScope::ProjectDiscovery { .. });
        let moved = cache.location.as_ref() != Some(&location);
        if moved {
            // 工程选择的绝对路径可跨目录复用，同一窗口中按清单档位区分。
            if !discovery || cache.location.as_ref().is_none_or(|old| {
                old.context != location.context || !matches!(old.scope, FolderScope::ProjectDiscovery { .. })
            }) {
                cache.folders.clear();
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
        if self.refresh.swap(false, Ordering::AcqRel) || refresh {
            if discovery {
                // 外部变化会影响本子树和它的祖先，两档清单都重新核对，旁支继续复用。
                for folders in cache.folders.values_mut() {
                    invalidate_folder_types(folders, &location.folder, true);
                    if let Some(alias) = refresh_alias {
                        invalidate_folder_types(folders, alias, true);
                    }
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
pub(super) struct DirectoryCache {
    location: Option<ScanLocation>,
    watch: Option<DirectoryWatch>,
    pub(super) glbs: GlbMetadataCache,
    folders: HashMap<FolderScope, FolderTypes>,
}

type FolderTypes = HashMap<PathBuf, (bool, ResourceTypes)>;

impl DirectoryCache {
    pub(super) fn folder_types(&self, path: &Path, with_glb: bool) -> Option<ResourceTypes> {
        self.folders
            .get(&self.location.as_ref()?.scope)?
            .get(path)
            .filter(|(complete, _)| *complete || !with_glb)
            .map(|(_, types)| *types)
    }

    pub(super) fn remember_folder(&mut self, path: PathBuf, with_glb: bool, types: ResourceTypes) {
        let location = self.location.as_ref().unwrap();
        let scope = location.scope;
        let discovery = matches!(scope, FolderScope::ProjectDiscovery { manifest_names } if !manifest_names.is_empty());
        if !discovery && self.watch.is_none() { return; }
        let folders = self.folders.entry(scope).or_default();
        if folders.len() >= MAX_CACHED_FOLDERS && !folders.contains_key(&path) {
            if !discovery || path != location.folder { return; }
            // 保留已有项供大目录下次复用，仍为用户当前浏览的目录留一个位置。
            let evicted = folders.keys().next().unwrap().clone();
            folders.remove(&evicted);
        }
        folders.insert(path, (with_glb, types));
    }

    pub(super) fn remember_discovery_listing(&mut self, path: &Path, has_manifest: bool) {
        let scope = self.location.as_ref().unwrap().scope;
        if self.folder_types(path, false).map(ResourceTypes::has_matching_manifest) != Some(has_manifest)
            && let Some(folders) = self.folders.get_mut(&scope)
        {
            // 当前层直接读到的新判断可能改变祖先，祖先下次按真正可递归的分支汇总。
            for parent in path.ancestors().skip(1) { folders.remove(parent); }
        }
        let types = if has_manifest { ResourceTypes::MATCHING_MANIFEST } else { ResourceTypes::default() };
        self.remember_folder(path.to_path_buf(), false, types);
    }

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
            if let Some(folders) = self.folders.get_mut(&self.location.as_ref().unwrap().scope) {
                invalidate_folder_types(folders, &change.path, change.subtree);
            }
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
