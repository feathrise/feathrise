//! 用公共目录快照维护当前场景的演出文件，交给原场景树行池显示。

use super::{EditorGltfBrowserEntryKind, EditorGltfBrowserState, SceneEditorGltfBrowserRow,
    entries::{CreatedItem, request_visible_entries_rebuild}};
use crate::{SceneEditorSystemSet, authoring::EditorAuthoringSession, resources::SceneEditorState,
    ui::file_manager::FileManagerState, workbench::WorkbenchModel};
use bevy::{prelude::*, tasks::{IoTaskPool, Task, futures::check_ready}};
use feathrise_editor_project_browser_model::{DirectoryFilters, DirectoryOperations, DirectoryQuery,
    DirectoryWorker, FolderScope, file_operations::{FileEntryStamp, FileOperationKind}};
use feathrise_scene_content::SceneId;
use std::{borrow::Cow, path::{Path, PathBuf}, sync::Arc};

#[derive(Default)]
pub(super) struct CinematicFiles {
    source: Option<Source>,
    pub(super) files: Arc<[CinematicFile]>,
    revision: u64,
}

#[derive(PartialEq, Eq)]
pub(crate) struct CinematicFile {
    pub(crate) path: PathBuf,
    pub(crate) asset_path: String,
    pub(crate) stamp: FileEntryStamp,
    pub(super) label: String,
}

#[derive(Clone)]
struct Source {
    context: u64,
    root: PathBuf,
    scene: SceneId,
    folder: String,
}

struct ActiveScene<'a> {
    context: u64,
    root: Cow<'a, Path>,
    scene: &'a SceneId,
    folder: &'a str,
}

impl ActiveScene<'_> {
    fn matches(&self, source: &Source) -> bool {
        self.context == source.context && self.root.as_ref() == source.root
            && self.scene == &source.scene && self.folder == source.folder
    }

    fn freeze(self) -> Source {
        Source { context: self.context, root: self.root.into_owned(),
            scene: self.scene.clone(), folder: self.folder.into() }
    }
}

fn active_scene<'a>(editor: &SceneEditorState, session: &'a EditorAuthoringSession,
    host: Option<&'a WorkbenchModel>) -> Option<ActiveScene<'a>> {
    let draft = session.draft.as_ref().filter(|draft| editor.open && !editor.close_requested
        && !editor.scene_transition_in_progress && editor.pending_scene_transition.is_none()
        && editor.selected_scene_id.as_ref() == Some(&draft.scene_id))?;
    let (context, root) = if let Some(host) = host {
        (host.context, Cow::Borrowed(host.asset_root.as_deref()?))
    } else {
        (0, Cow::Owned(feathrise_editor_core::workspace_asset_root()))
    };
    Some(ActiveScene { context, root, scene: &draft.scene_id, folder: draft.folder.trim_end_matches('/') })
}

impl EditorGltfBrowserState {
    pub(crate) fn cinematic_row_file(&self, row: &SceneEditorGltfBrowserRow, editor: &SceneEditorState,
        session: &EditorAuthoringSession, host: Option<&WorkbenchModel>) -> Option<&CinematicFile> {
        if self.entries_revision != self.published_entries_revision
            || !active_scene(editor, session, host)?.matches(self.cinematics.source.as_ref()?) {
            return None;
        }
        let EditorGltfBrowserEntryKind::Cinematic(index) = self.entries.get(row.bound_entry(self)?)?.kind else { return None; };
        self.cinematic_file(index)
    }

    pub(crate) fn cinematic_file(&self, index: usize) -> Option<&CinematicFile> {
        self.cinematics.files.get(index)
    }

    pub(crate) fn cinematic_files_revision(&self) -> u64 {
        self.cinematics.revision
    }
}

struct ScanResult {
    files: Option<Arc<[CinematicFile]>>,
    rows_changed: bool,
    reveal: Option<PathBuf>,
}

type ScanTask = Task<Option<Result<ScanResult, String>>>;

#[derive(Default)]
struct Scan {
    worker: DirectoryWorker,
    task: Option<(u64, ScanTask)>,
    generation: u64,
    dirty: bool,
    last_receipt: Option<(u64, u64)>,
    reveal: Option<PathBuf>,
}

pub(super) fn install(app: &mut App) {
    app.add_systems(Update, sync.in_set(SceneEditorSystemSet::Tasks)
        .before(super::refresh_gltf_browser_cache));
}

fn sync(operations: Option<Res<DirectoryOperations>>, editor: Res<SceneEditorState>,
    session: Res<EditorAuthoringSession>, host: Option<Res<WorkbenchModel>>,
    files: Option<Res<FileManagerState>>, mut browser: ResMut<EditorGltfBrowserState>, mut scan: Local<Scan>) {
    let Some(operations) = operations else { return; };
    let active = active_scene(&editor, &session, host.as_deref());
    let same_source = match (&active, &browser.cinematics.source) {
        (Some(active), Some(source)) => active.matches(source),
        (None, None) => true,
        _ => false,
    };
    if !same_source {
        scan.generation = scan.generation.wrapping_add(1);
        scan.reveal = None;
        scan.dirty = active.is_some();
        browser.cinematics.source = active.map(ActiveScene::freeze);
        if !browser.cinematics.files.is_empty() {
            retire(std::mem::take(&mut browser.cinematics.files));
            browser.cinematics.revision = browser.cinematics.revision.wrapping_add(1);
            request_visible_entries_rebuild(&mut browser);
        }
    }
    if let Some(files) = files.as_deref() {
        scan.observe_receipts(files, browser.cinematics.source.as_ref());
    }
    let watched_change = scan.worker.take_changed();
    scan.dirty |= watched_change;

    // 换场景不抢占正在读盘的任务。旧目录完成后仍需核对工程和场景代次。
    if let Some((generation, task)) = &mut scan.task {
        let Some(result) = check_ready(task) else { return; };
        let current = *generation == scan.generation;
        scan.task = None;
        match result {
            Some(Ok(result)) if current => {
                if let Some(files) = result.files {
                    retire(std::mem::replace(&mut browser.cinematics.files, files));
                    browser.cinematics.revision = browser.cinematics.revision.wrapping_add(1);
                }
                let reveal = result.reveal.is_some();
                if let Some(path) = result.reveal {
                    browser.reveal_created(CreatedItem::Cinematic(path), None, session.placement_structure_revision);
                }
                if result.rows_changed || reveal { request_visible_entries_rebuild(&mut browser); }
            }
            Some(Ok(result)) => { if let Some(files) = result.files { retire(files); } }
            Some(Err(error)) if current => warn!("读取场景剧情演出列表失败：{error}"),
            _ => {}
        }
    }

    if let Some(source) = browser.cinematics.source.as_ref() {
        if !std::mem::take(&mut scan.dirty) { return; }
        scan.worker.ensure(*operations);
        let worker = scan.worker.clone();
        let source = source.clone();
        let previous = browser.cinematics.files.clone();
        let reveal = scan.reveal.take();
        scan.task = Some((scan.generation, IoTaskPool::get().spawn(async move {
            Some(read(source, worker, previous, reveal))
        })));
    } else if scan.worker.is_watching() {
        let worker = scan.worker.clone();
        scan.task = Some((scan.generation, IoTaskPool::get().spawn(async move {
            worker.clear();
            None
        })));
    }
}

impl Scan {
    fn observe_receipts(&mut self, files: &FileManagerState, source: Option<&Source>) {
        let context = files.service_context();
        let through = files.receipts().next_back().map_or(0, |receipt| receipt.id);
        let previous = self.last_receipt.replace((context, through));
        let seen = previous.filter(|&(old, _)| old == context).map_or(0, |(_, id)| id);
        let Some(source) = source.filter(|_| through > seen) else { return; };
        let directory = source.root.join(&source.folder);
        for receipt in files.receipts().filter(|receipt| receipt.id > seen && receipt.affects_directory(&directory)) {
            self.dirty = true; // 文件窗口回执也能刷新不支持系统目录监听的文件系统。
            if receipt.kind == FileOperationKind::CreateFile && receipt.error.is_none()
                && let [change] = receipt.completed.as_slice()
                && let Some(path) = change.destination.as_deref().filter(|path| feathrise_cinematic::is_cinematic_path(path))
            {
                self.reveal = Some(crate::ui::external_files::platform_path(path));
            }
        }
    }
}

fn read(source: Source, worker: DirectoryWorker, previous: Arc<[CinematicFile]>,
    reveal: Option<PathBuf>) -> Result<ScanResult, String> {
    crate::authoring::safe_asset_path(&source.root, &source.folder)?;
    let snapshot = worker.scan(source.root.clone(), source.folder, DirectoryQuery {
        context: source.context, scope: FolderScope::Assets, asset_root: None,
        filters: &DirectoryFilters::default(), reveal_file: None, refresh: false, watch_folder: true, cancelled: None,
    })?;
    // 只列当前场景目录的直属文件。历史演出即使未写作者场景字段，也能按实际保存位置出现。
    let files: Vec<_> = snapshot.entries.into_iter().filter_map(|entry| {
        if entry.is_directory || !feathrise_cinematic::is_cinematic_path(Path::new(&entry.display_name)) { return None; }
        let end = entry.display_name.len() - ".cinematic.json".len();
        let label = if end == 0 { entry.display_name } else { entry.display_name[..end].into() };
        let path = crate::ui::external_files::platform_path(&source.root.join(&entry.asset_path));
        Some(CinematicFile { path, asset_path: entry.asset_path, stamp: entry.metadata.stamp, label })
    }).collect();
    let reveal = reveal.filter(|path| files.iter().any(|file| &file.path == path));
    // 保存后的文件戳供属性刷新和文件操作核验。路径顺序不变时继续使用原树行。
    let changed = files.as_slice() != previous.as_ref();
    let rows_changed = changed && !files.iter().map(|file| &file.path).eq(previous.iter().map(|file| &file.path));
    Ok(ScanResult { files: changed.then(|| files.into()), rows_changed, reveal })
}

fn retire(files: Arc<[CinematicFile]>) {
    if !files.is_empty() {
        IoTaskPool::get().spawn(async move { drop(files); }).detach();
    }
}
