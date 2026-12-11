//! 文件任务按实际源文件占用作者写入权，真实回执采用后才归还。

use super::resources::FileManagerState;
use crate::{
    authoring::{DraftLoadTask, EditorAuthoringSession, EditorSceneDraft},
    resources::SceneEditorState,
    ui::{
        asset_preview::{AnimationEditorState, DocumentState, FileMediaReaders, weights::WeightEditor},
        scene_documents::SceneDocuments,
    },
};
use bevy::{ecs::system::SystemParam, prelude::*};
use feathrise_editor_project_browser_model::file_operations::{FileOperationKind, FileOperationReceipt, FileSources, path_key};
use feathrise_scene_content::{
    SCENE_CATALOG_ASSET_PATH, SCENE_MANIFEST_FILE_NAME,
    SCENE_PORTALS_FILE_NAME, SCENE_SURFACE_FILE_NAME, SCENE_VEGETATION_FILE_NAME,
    SceneContentHandles, SceneContentRegistry, SceneId, SceneTerrainKind, sparse_height_manifest_asset_path,
};
use std::{path::{Path, PathBuf}, sync::Arc};
use feathrise_editor_animation_model::resources::AnimationDraftScan;

#[derive(Clone)]
struct Reservation {
    context: u64,
    id: u64,
    sources: Vec<FileSources>,
    readers: Vec<super::reference_sessions::Reader>,
    receipt: Option<Arc<FileOperationReceipt>>,
    animation_after: Option<PathBuf>,
    animation_generation: u64,
}

#[derive(Clone, Default, Resource)]
pub(crate) struct FileWriteReservations {
    jobs: Vec<Reservation>,
    scene_deletions: Option<FileSources>,
}

impl FileWriteReservations {
    pub(crate) fn is_empty(&self) -> bool { self.jobs.is_empty() && self.scene_deletions.is_none() }

    pub(crate) fn blocks(&self, path: &Path) -> bool {
        self.jobs.iter().flat_map(|job| &job.sources).chain(&self.scene_deletions)
            .any(|source| source.overlaps(path))
    }

    pub(crate) fn blocks_scene_load(&self, root: &Path, handles: &SceneContentHandles) -> bool {
        !self.is_empty() && scene_handles_match(handles, &|path| self.blocks(&root.join(path)))
    }

    pub(crate) fn blocks_scene_save(&self, root: &Path, draft: &EditorSceneDraft) -> bool {
        self.jobs.iter().flat_map(|job| &job.sources).any(|source| scene_write_matches(root, draft, true, source))
    }

    pub(crate) fn reserve_scene_deletions(&mut self, sources: Option<FileSources>) -> Option<FileSources> {
        std::mem::replace(&mut self.scene_deletions, sources)
    }

    pub(crate) fn add(&mut self, context: u64, id: u64, sources: impl IntoIterator<Item = FileSources>, animation_generation: u64) {
        let sources: Vec<_> = sources.into_iter().collect();
        if !sources.is_empty() {
            self.jobs.push(Reservation { context, id, sources, readers: Vec::new(), receipt: None, animation_after: None, animation_generation });
        }
    }
}

#[derive(SystemParam)]
pub(crate) struct ExternalFileAuthors<'w> {
    pub(super) documents: Option<ResMut<'w, DocumentState>>,
    animation: Option<Res<'w, AnimationEditorState>>,
    weights: Option<Res<'w, WeightEditor>>,
}

pub(super) const ANIMATION_FILE_BLOCKER: &str =
    "选中文件包含未保存动画或动画任务的源文件，请先保存或等待任务完成";

impl ExternalFileAuthors<'_> {
    pub(crate) fn reserve_glb_deletions(&mut self, sources: Option<FileSources>) {
        if let Some(documents) = self.documents.as_mut() { documents.file_writes.reserve_scene_deletions(sources); }
    }

    pub(crate) fn animation_generation(&self) -> u64 {
        self.animation.as_ref().map_or(0, |state| state.sessions.insertion_generation())
    }

    pub(crate) fn animation_drafts(&self, scan: &mut AnimationDraftScan, overlaps: impl FnMut(&Path) -> bool) -> Option<bool> {
        self.animation.as_ref().map_or(Some(false), |state| scan.matches(&state.sessions, overlaps))
    }

    /// 与分帧草稿检查分开。启动真实文件操作前必须在同一输入回合复查在途任务。
    pub(crate) fn blocker(&self, sources: &FileSources) -> Option<String> {
        if self.documents.as_ref().is_some_and(|state| state.protects_file_changes(sources)) {
            return Some("选中文件包含未保存文档或正在写入的文档，请先保存或等待任务完成".into());
        }
        if self.animation.as_ref().is_some_and(|state| {
            state.work.as_ref().is_some_and(|work| sources.overlaps(&work.path))
                || state.pending_model.as_ref().is_some_and(|request| sources.overlaps(&request.source))
                || state.mesh_geometry_transition.as_ref().is_some_and(|request| sources.overlaps(&request.source))
                || (state.pending.is_some() || state.drag.is_some() || state.timeline_held || state.pose_mouse_owned)
                    && state.source().is_some_and(|path| sources.overlaps(path))
        }) {
            return Some(ANIMATION_FILE_BLOCKER.into());
        }
        if self.weights.as_ref().is_some_and(|state| state.protects_file_changes(sources)) {
            return Some("选中文件包含未保存蒙皮权重或调权任务的文件，请先保存或等待任务完成".into());
        }
        None
    }

    pub(crate) fn advance_blocker(&self, scan: &mut AnimationDraftScan, sources: &FileSources) -> Result<bool, String> {
        if let Some(reason) = self.blocker(sources) { return Err(reason); }
        match self.animation_drafts(scan, |path| sources.overlaps(path)) {
            Some(true) => Err(ANIMATION_FILE_BLOCKER.into()),
            Some(false) => Ok(true),
            None => Ok(false),
        }
    }
}

#[derive(SystemParam)]
pub(super) struct ProtectedAuthors<'w> {
    pub(super) external: ExternalFileAuthors<'w>,
    scene: Option<Res<'w, SceneEditorState>>,
    session: Option<ResMut<'w, EditorAuthoringSession>>,
    scenes: Option<ResMut<'w, SceneDocuments>>,
    registry: Option<Res<'w, SceneContentRegistry>>,
    load: Option<Res<'w, DraftLoadTask>>,
    vegetation: Option<Res<'w, crate::ui::vegetation_preset_editor::VegetationPresetEditorState>>,
    water: Option<Res<'w, crate::ui::water_preset_editor::WaterPresetEditorState>>,
    building: Option<Res<'w, crate::ui::building_presets::BuildingPresetEditorState>>,
    surface: Option<Res<'w, feathrise_editor_surface_model::SurfacePresetEditorState>>,
}

impl ProtectedAuthors<'_> {
    pub(super) fn reference_blocker(&self, sources: &FileSources) -> Option<String> {
        use feathrise_scene_content::{BUILDING_PRESET_CATALOG_ASSET_PATH, VEGETATION_PRESET_CATALOG_ASSET_PATH,
            WATER_PRESET_CATALOG_ASSET_PATH, SURFACE_PRESET_CATALOG_ASSET_PATH};
        let root = self.external.documents.as_ref().map(|state| state.asset_root().to_owned())
            .unwrap_or_else(feathrise_editor_core::workspace_asset_root);
        for (path, reason) in [
            (BUILDING_PRESET_CATALOG_ASSET_PATH, self.building.as_ref().and_then(|state| state.exit_blocker())),
            (VEGETATION_PRESET_CATALOG_ASSET_PATH, self.vegetation.as_ref().and_then(|state| state.exit_blocker())),
            (WATER_PRESET_CATALOG_ASSET_PATH, self.water.as_ref().and_then(|state| state.exit_blocker())),
            (SURFACE_PRESET_CATALOG_ASSET_PATH, self.surface.as_ref().and_then(|state| state.exit_blocker())),
        ] {
            if let Some(reason) = reason && sources.overlaps(&root.join(path)) { return Some(reason.into()); }
        }
        if let Some(reason) = self.external.blocker(sources) { return Some(reason); }
        if let Some(session) = &self.session && let Some(reason) = super::reference_sessions::blocker(
            session, self.scene.as_ref().is_some_and(|state| state.dirty), &root, sources) { return Some(reason); }
        if let Some(scenes) = &self.scenes {
            if let Some(reason) = scenes.parked.values().find_map(|parked| super::reference_sessions::blocker(
                &parked.session, parked.dirty, &root, sources)) { return Some(reason); }
            if scenes.history_task.is_some() || scenes.pending_history.is_some() || scenes.preparing_target.is_some() {
                return Some("场景标签正在交接，请稍后确认引用更新".into());
            }
        }
        if let Some(id) = self.load.as_ref().filter(|load| load.task.is_some()).and_then(|load| load.desired_scene_id.as_ref())
            && let Some(handles) = self.registry.as_ref().and_then(|registry| registry.handles(id))
            && scene_handles_match(handles, &|path| sources.overlaps(&root.join(path))) {
            return Some("受影响的场景正在加载，请稍后确认引用更新".into());
        }
        None
    }

    pub(super) fn hold_reference_sessions(&mut self, files: &FileSources, reservations: &mut FileWriteReservations) {
        let Some(job) = reservations.jobs.last_mut() else { return; };
        let root = self.external.documents.as_ref().map(|state| state.asset_root().to_owned())
            .unwrap_or_else(feathrise_editor_core::workspace_asset_root);
        let registry = self.registry.as_deref();
        if let Some(session) = self.session.as_deref_mut()
            && let Some(reader) = super::reference_sessions::hold(session, &root, files, registry) { job.readers.push(reader); }
        if let Some(scenes) = self.scenes.as_deref_mut() {
            job.readers.extend(scenes.parked.values_mut().filter_map(|parked|
                super::reference_sessions::hold(&mut parked.session, &root, files, registry)));
        }
    }
    pub(super) fn blocker(&self, sources: &FileSources) -> Option<String> {
        if let Some(reason) = self.external.blocker(sources) { return Some(reason); }
        let root = self.external.documents.as_ref().map(|state| state.asset_root().to_owned())
            .unwrap_or_else(feathrise_editor_core::workspace_asset_root);
        let matches_handle = |id: &SceneId| {
            self.registry.as_ref().and_then(|registry| registry.handles(id))
                .is_some_and(|handles| scene_handles_match(handles, &|path| sources.overlaps(&root.join(path))))
        };
        // 场景主文件由目录和打开的文档共同拥有。移动它们需要先归还文档，避免保存重建旧路径。
        let protected = |draft: &EditorSceneDraft, dirty: bool| {
            scene_write_matches(&root, draft, dirty, sources) || matches_handle(&draft.scene_id)
        };
        let active = self.session.as_ref().and_then(|session| session.draft.as_ref().filter(|draft| {
            let dirty = self.scene.as_ref().is_some_and(|scene| scene.dirty) || session.saving || session.has_scene_data_changes();
            protected(draft, dirty)
        }));
        let parked = self.scenes.as_ref().and_then(|scenes| scenes.parked.values().find_map(|scene| {
            let dirty = scene.dirty || scene.session.has_scene_data_changes();
            scene.session.draft.as_ref().filter(|draft| protected(draft, dirty))
        }));
        if let Some(draft) = active.or(parked) {
            return Some(format!("场景「{}」正在使用选中的作者文件，请先保存并关闭该场景", draft.manifest.display_name));
        }
        if let Some(id) = self.load.as_ref().filter(|load| load.task.is_some()).and_then(|load| load.desired_scene_id.as_ref())
            && matches_handle(id) {
            return Some(format!("场景「{id}」正在读取选中的作者文件，请等待场景加载后再关闭该场景"));
        }
        None
    }
}

fn scene_handles_match(handles: &SceneContentHandles, matches: &impl Fn(&Path) -> bool) -> bool {
    [handles.manifest.path(), handles.portals.path(), handles.placements.path(),
        handles.surface.as_ref().and_then(Handle::path), handles.vegetation.as_ref().and_then(Handle::path),
        handles.water.as_ref().and_then(Handle::path), handles.boundaries.as_ref().and_then(Handle::path)]
        .into_iter().flatten().any(|path| matches(path.path()))
        || handles.characters_path.as_deref().is_some_and(|path| matches(Path::new(path)))
}

fn scene_draft_matches(root: &Path, draft: &EditorSceneDraft, matches: &impl Fn(&Path) -> bool) -> bool {
    let folder = root.join(&draft.folder);
    [SCENE_MANIFEST_FILE_NAME, SCENE_PORTALS_FILE_NAME, SCENE_SURFACE_FILE_NAME, SCENE_VEGETATION_FILE_NAME]
        .into_iter().any(|file| matches(&folder.join(file)))
        || [draft.water_asset_path.as_str(), draft.manifest.terrain.glb_path.as_str(), SCENE_CATALOG_ASSET_PATH]
            .into_iter().chain(draft.manifest.terrain.height_path.as_deref())
            .chain(draft.manifest.terrain.height_texture_path.as_deref())
            .chain(draft.manifest.puddles.iter().flat_map(|puddles| [puddles.source_path.as_str(), puddles.texture_path.as_str()]))
            .chain(draft.surface.iter().flat_map(|surface| [surface.weight_source_path.as_str(), surface.weight_texture_path.as_str(),
                surface.index_source_path.as_str(), surface.index_texture_path.as_str()]))
            .chain(draft.preserved_asset_paths.iter().map(String::as_str))
            .chain(draft.domain.as_ref().map(|domain| domain.asset_path()))
            .filter(|path| !path.is_empty()).any(|path| matches(&root.join(path)))
        || matches(&root.join(draft.boundary_asset_path()))
        || matches(&root.join(draft.placements_path()))
        || draft.glb_deletions.values().any(|deletion| matches(&root.join(deletion.relative())))
}

pub(super) fn scene_write_matches(root: &Path, draft: &EditorSceneDraft, dirty: bool, sources: &FileSources) -> bool {
    let matches = |path: &str| sources.overlaps(&root.join(path));
    if scene_draft_matches(root, draft, &|path| sources.overlaps(path)) { return true; }
    if !dirty { return false; }
    let folder = root.join(&draft.folder);
    // 体积生成器、模型植被分块和独立地形保存器各自拥有生产路径，限制在这些输出目录。
    if ["volume_sculpt", "vegetation/models"].into_iter().any(|subdir| sources.overlaps_tree(&folder.join(subdir)))
        || sources.overlaps_tree(&root.join("scenes").join(draft.scene_id.as_str()).join("terrains")) {
        return true;
    }
    if draft.manifest.terrain.kind == SceneTerrainKind::SparseClipmap {
        let manifest = root.join(sparse_height_manifest_asset_path(&draft.scene_id));
        if manifest.parent().is_some_and(|folder| ["height_tiles", "height_mips", "versions"]
            .into_iter().any(|subdir| sources.overlaps_tree(&folder.join(subdir)))) { return true; }
    }
    if !sources.overlaps_tree(&folder) { return false; }
    // 兼容旧作者文件的自定义名称。仅检查受影响场景的水/植被层路径，不查看实体或像素数据。
    draft.water.iter().chain(draft.terrain_documents.root_water.iter().filter_map(|canvas| canvas.water.as_ref()))
        .flat_map(|water| &water.layers)
        .any(|layer| matches(&layer.mask_source_path) || matches(&layer.mask_texture_path))
        || draft.vegetation.iter().chain(draft.terrain_documents.root_vegetation.iter().filter_map(|canvas| canvas.vegetation.as_ref()))
            .any(|vegetation| vegetation.layers.iter().any(|layer| matches(&layer.density_source_path) || matches(&layer.density_texture_path))
                || vegetation.authoring.as_ref().is_some_and(|authoring| authoring.layers.iter().any(|layer| matches(&layer.density_source_path))))
}

pub(super) fn settle(
    state: Res<FileManagerState>,
    mut reservations: ResMut<FileWriteReservations>,
    mut documents: Option<ResMut<DocumentState>>,
    mut editor: Option<ResMut<SceneEditorState>>,
    mut animation: Option<ResMut<AnimationEditorState>>,
    mut weights: Option<ResMut<WeightEditor>>,
    mut media: FileMediaReaders,
    mut retirement: Option<ResMut<crate::authoring::AuthoringRetirement>>,
    mut refresh: Option<ResMut<super::reference_sessions::Pending>>,
    server: Option<Res<AssetServer>>,
) {
    if reservations.jobs.is_empty() { return; }
    let Some(snapshot) = state.snapshot.as_ref() else { return; };
    // 文件服务的历史可能淘汰旧回执，匹配上的回执先随原占用票据保持。
    for receipt in &snapshot.completed {
        for job in reservations.jobs.iter_mut().filter(|job| (job.context, job.id) == (receipt.context, receipt.id)) {
            if job.receipt.is_none() { job.receipt = Some(receipt.clone()); }
        }
    }
    let mut released = false;
    let mut animation_batch_used = false;
    // 保留 A→B→C 的回执顺序。每次最多核对一批 GLB 路径，期间不归还这个文件的写入权。
    while let Some(index) = reservations.jobs.iter().position(|job| job.receipt.is_some()) {
        let job = &mut reservations.jobs[index];
        let receipt = job.receipt.as_ref().expect("已找见完成回执").clone();
        if receipt.context == state.context
            && matches!(receipt.kind, FileOperationKind::Delete | FileOperationKind::Move | FileOperationKind::Rename)
            && !receipt.completed.is_empty()
            && let Some(animation) = animation.as_deref_mut()
        {
            if animation_batch_used
                || !retire_animation_sources(animation, &receipt, job.animation_generation, &mut job.animation_after, retirement.as_deref_mut())
            {
                break;
            }
            animation_batch_used = true;
        }
        let job = reservations.jobs.remove(index);
        if receipt.context == state.context && !job.readers.is_empty()
            && let Some(refresh) = refresh.as_deref_mut()
        {
            refresh.published(job.readers, &receipt.repaired_paths, server.as_deref());
        }
        if receipt.context == state.context {
            let selection = editor.as_deref().and_then(|editor| editor.selected_asset.clone());
            if let Some(documents) = documents.as_mut() { documents.apply_file_receipt(&receipt, editor.as_deref_mut()); }
            if let Some(root) = state.asset_root.as_deref().or_else(|| documents.as_deref().map(DocumentState::asset_root)) {
                let follow = |path: &str| changed_asset_selection(root, path, &receipt);
                // 正文优先交接自己的 project:// 或资产身份，普通属性只跟随此刻仍选中的文件。
                if let Some(editor) = editor.as_deref_mut().filter(|editor| editor.selected_asset == selection)
                    && let Some(destination) = selection.as_deref().and_then(follow)
                {
                    editor.selected_asset = destination;
                }
                let audio_root = documents.as_deref().map_or(root, DocumentState::asset_root);
                media.follow_files(audio_root, follow, documents.as_deref().is_some_and(DocumentState::expanded));
            }
            if let Some(weights) = weights.as_mut() { weights.apply_file_receipt(&receipt); }
        }
        released = true;
    }
    if released && let Some(documents) = documents.as_mut() {
        documents.file_writes = reservations.clone();
    }
}

/// 回执和文档比较词法根，输出实际目标路径的原始字母大小写和文件名。
pub(crate) fn receipt_relative_path(root: &Path, path: &Path) -> Option<String> {
    let count = path_key(path).strip_prefix(path_key(root)).ok()?.components().count();
    let suffix: PathBuf = path.components().skip(path.components().count() - count).collect();
    suffix.to_str().map(|value| value.replace('\\', "/"))
}

// 外层 None 表示当前身份未变；内层 None 表示真实源已消失，且目标不在资产根下。
fn changed_asset_selection(root: &Path, selected: &str, receipt: &FileOperationReceipt) -> Option<Option<String>> {
    let (change, suffix) = receipt.change_for(&root.join(selected))?;
    if change.source_retained { return None; }
    Some(change.destination.as_ref().and_then(|target|
        receipt_relative_path(root, &target.join(suffix)).filter(|relative| !relative.is_empty())))
}

fn retire_animation_sources(
    animation: &mut AnimationEditorState,
    receipt: &FileOperationReceipt,
    generation: u64,
    after: &mut Option<PathBuf>,
    retirement: Option<&mut crate::authoring::AuthoringRetirement>,
) -> bool {
    use std::ops::Bound::{Excluded, Unbounded};
    let removed = |path: &Path| receipt.change_for(path).is_some_and(|(change, _)| !change.source_retained);
    let mut keys = animation.sessions.range::<Path, _>((after.as_deref().map_or(Unbounded, Excluded), Unbounded));
    // 文件回执以物理地址区分 Windows 大小写敏感目录中的两个源，不能用 UI 冲突键代替。
    let mut paths = Vec::new();
    let mut cursor = None;
    for (path, session) in keys.by_ref().take(16) {
        cursor = Some(path);
        if !session.dirty() && removed(path) { paths.push(path.clone()); }
    }
    let done = keys.next().is_none();
    *after = cursor.cloned();
    let retired: Vec<_> = paths.into_iter().filter_map(|path| animation.sessions.retire_file_source(&path, generation)).collect();
    if done { animation.file_sources_removed(generation, removed); }
    if !retired.is_empty() {
        if let Some(retirement) = retirement {
            retirement.push(retired);
        } else if let Some(pool) = bevy::tasks::AsyncComputeTaskPool::try_get() {
            pool.spawn(async move { drop(retired); }).detach();
        }
    }
    done
}

#[cfg(test)]
fn test_receipt_state(
    root: &Path, context: u64, completed: Vec<std::sync::Arc<FileOperationReceipt>>, generation: u64,
) -> (FileManagerState, FileWriteReservations) {
    use feathrise_editor_project_browser_model::file_operations::FileOperationSnapshot;

    let mut reservations = FileWriteReservations::default();
    for receipt in &completed {
        let sources = receipt.completed.iter().filter_map(|change| change.source.clone()).collect::<Vec<_>>();
        reservations.add(receipt.context, receipt.id, [FileSources::from(sources)], generation);
    }
    (FileManagerState {
        asset_root: Some(root.to_owned()), context,
        snapshot: Some(FileOperationSnapshot { completed, ..default() }), ..default()
    }, reservations)
}

#[cfg(test)]
pub(crate) fn apply_receipt_for_tests(world: &mut World, root: &Path, receipt: std::sync::Arc<FileOperationReceipt>) {
    use bevy::ecs::system::RunSystemOnce;

    let generation = world.get_resource::<AnimationEditorState>().map_or(0, |state| state.sessions.insertion_generation());
    let (state, reservations) = test_receipt_state(root, receipt.context, vec![receipt], generation);
    world.insert_resource(state);
    world.insert_resource(reservations);
    world.run_system_once(settle).unwrap();
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ui::{
        asset_preview::{AssetPreviewWorkspace, types::ExpandedAssetPreview},
        vegetation_preset_editor::{PresetWorkspaceTab, VegetationPresetEditorState},
    };
    use feathrise_editor_project_browser_model::file_operations::{
        ConflictPolicy, FileOperation, FileOperationChange,
    };
    use std::sync::Arc;

    const ROOT: &str = "C:/fixture/assets";

    fn preview_tab(id: u64, path: &str) -> ExpandedAssetPreview {
        ExpandedAssetPreview {
            id, path: path.into(), return_tab: PresetWorkspaceTab::Scene,
            view: default(), image: default(), snapping: default(), framed: false,
            target: default(), audio_position: 2.0, restore_cursor: 0,
        }
    }

    fn asset_receipt(
        id: u64, context: u64, source: &str, destination: Option<&str>, source_retained: bool,
    ) -> Arc<FileOperationReceipt> {
        let source = Path::new(ROOT).join(source);
        let destination = destination.map(|path| Path::new(ROOT).join(path));
        let sources = FileSources::from(vec![source.clone()]);
        let operation = if let Some(target) = &destination {
            FileOperation::Move { sources, destination: target.parent().unwrap().to_owned(), conflict: ConflictPolicy::KeepBoth }
        } else {
            FileOperation::Delete { sources }
        };
        let mut receipt = FileOperationReceipt::new(id, context, operation.kind());
        receipt.completed.push(FileOperationChange { source: Some(source), destination, source_retained });
        receipt.finish(&operation, None);
        Arc::new(receipt)
    }

    fn settle_assets(
        selected: &str, media: AssetPreviewWorkspace, completed: Vec<Arc<FileOperationReceipt>>,
    ) -> App {
        let (state, reservations) = test_receipt_state(Path::new(ROOT), 1, completed, 0);
        let mut workspace = VegetationPresetEditorState::default();
        workspace.active_tab = PresetWorkspaceTab::AssetPreview;
        let mut app = App::new();
        app.insert_resource(state)
        .insert_resource(reservations)
        .insert_resource(SceneEditorState { selected_asset: Some(selected.into()), ..default() })
        .insert_resource(media)
        .insert_resource(workspace)
        .add_systems(Update, settle);
        app.update();
        assert!(app.world().resource::<FileWriteReservations>().is_empty());
        app
    }

    #[test]
    fn delayed_move_receipt_keeps_a_reopened_session_and_marks_the_old_reader() {
        use feathrise_editor_animation_model::{
            data::tests::test_document,
            resources::{Session, TaskResult, Work},
        };
        let root = Path::new(ROOT);
        let stale = root.join("Source/old.glb");
        let reopened = root.join("Source/reopened.glb");
        let receipt = asset_receipt(1, 1, "Source", Some("Target/Source"), false);
        let mut app = App::new();
        app.add_plugins(MinimalPlugins);
        let mut animation = AnimationEditorState { active: Some(reopened.clone()), ..default() };
        for index in 0..32 {
            animation.sessions.insert(root.join(format!("Earlier/{index:02}.glb")), Session::new(test_document()));
        }
        animation.sessions.insert(stale.clone(), Session::new(test_document()));
        animation.sessions.insert(reopened.clone(), Session::new(test_document()));
        animation.work = Some(Work {
            path: stale.clone(), generation: None, saving: false,
            task: bevy::tasks::AsyncComputeTaskPool::get().spawn(async {
                TaskResult::Load(Ok(Session::new(test_document())))
            }),
        });
        let (files, reservations) = test_receipt_state(root, 1, vec![receipt], animation.sessions.insertion_generation());
        // 文件整理已经提交，但真实回执尚未被编辑器消费；此刻重开的地址属于新一代文件。
        let replacement = Session::new(test_document());
        let identity = replacement.identity.clone();
        animation.sessions.insert(reopened.clone(), replacement);
        app.insert_resource(files).insert_resource(reservations).insert_resource(animation)
            .add_systems(Update, settle);
        app.update();
        assert!(!app.world().resource::<FileWriteReservations>().is_empty());
        app.update();
        app.update();

        let animation = app.world().resource::<AnimationEditorState>();
        assert!(Arc::ptr_eq(&animation.sessions[&reopened].identity, &identity));
        assert!(!animation.sessions.contains_key(&stale));
        assert!(animation.moved_during_read);
        assert!(animation.failed.is_none(), "旧回执不能改变后来打开的同名会话");
        assert!(app.world().resource::<FileWriteReservations>().is_empty());
    }

    #[test]
    fn asset_selection_and_media_tabs_follow_completed_destinations_in_order() {
        let media = AssetPreviewWorkspace {
            expanded: Some(preview_tab(4, "Source/Sub/Tree.GLB")),
            parked: vec![preview_tab(2, "Source/Track.WAV"), preview_tab(3, "Elsewhere/Photo.png")],
            central_active: true, ..default()
        };
        let app = settle_assets("Source/Sub/Tree.GLB", media, vec![
            asset_receipt(1, 1, "Source", Some("Target/Source (2)"), false),
            asset_receipt(2, 1, "Target/Source (2)/Sub/Tree.GLB", Some("Target/Pine.GLB"), false),
        ]);
        let world = app.world();
        assert_eq!(world.resource::<SceneEditorState>().selected_asset.as_deref(), Some("Target/Pine.GLB"));
        let media = world.resource::<AssetPreviewWorkspace>();
        assert_eq!(media.tabs().map(|entry| (entry.id, entry.path.as_str())).collect::<Vec<_>>(), [
            (4, "Target/Pine.GLB"), (2, "Target/Source (2)/Track.WAV"), (3, "Elsewhere/Photo.png"),
        ]);
        assert!(media.restore_view);
        assert_eq!(media.parked[0].audio_position, 2.0);
    }

    #[test]
    fn deleted_and_exported_sources_leave_media_workspace_without_affecting_other_selections() {
        let media = AssetPreviewWorkspace {
            expanded: Some(preview_tab(4, "Source/Tree.glb")),
            parked: vec![preview_tab(2, "Source/Music.wav")],
            central_active: true, ..default()
        };
        let app = settle_assets("Elsewhere/Photo.png", media, vec![
            asset_receipt(1, 1, "Source/Tree.glb", Some("C:/fixture/Tree.glb"), false),
            asset_receipt(2, 1, "Source/Music.wav", None, false),
            asset_receipt(3, 1, "Elsewhere/Photo.png", Some("New/Photo.png"), true),
            asset_receipt(4, 8, "Elsewhere/Photo.png", None, false),
        ]);
        let world = app.world();
        assert_eq!(world.resource::<SceneEditorState>().selected_asset.as_deref(), Some("Elsewhere/Photo.png"));
        let media = world.resource::<AssetPreviewWorkspace>();
        assert!(!media.has_tabs());
        assert!(!media.central_active);
        assert_eq!(world.resource::<VegetationPresetEditorState>().active_tab, PresetWorkspaceTab::Scene);
    }

    #[test]
    fn deleting_the_selected_asset_clears_its_properties() {
        let app = settle_assets("Source/Tree.glb", default(), vec![asset_receipt(1, 1, "Source/Tree.glb", None, false)]);
        assert!(app.world().resource::<SceneEditorState>().selected_asset.is_none());
    }

    #[test]
    fn deleting_active_media_continues_with_the_latest_parked_tab() {
        let media = AssetPreviewWorkspace {
            expanded: Some(preview_tab(4, "Source/Tree.glb")),
            parked: vec![preview_tab(2, "Source/Music.wav"), preview_tab(3, "Source/Photo.png")],
            central_active: true, ..default()
        };
        let app = settle_assets("Source/Tree.glb", media, vec![asset_receipt(1, 1, "Source/Tree.glb", None, false)]);
        let world = app.world();
        let media = world.resource::<AssetPreviewWorkspace>();
        assert_eq!(media.expanded.as_ref().unwrap().id, 3);
        assert_eq!(media.parked[0].id, 2);
        assert!(media.central_active && media.restore_view);
        assert_eq!(world.resource::<VegetationPresetEditorState>().active_tab, PresetWorkspaceTab::AssetPreview);
        assert!(world.resource::<SceneEditorState>().selected_asset.is_none());
    }

    #[test]
    fn live_scene_owns_its_author_files_without_owning_unrelated_files_in_its_folder() {
        let mut draft = crate::authoring::test_heightfield_draft(Arc::new(vec![0; 121]));
        let boundary = format!("{}/custom.scene_boundaries.json", draft.folder);
        draft.boundary_catalog_path = Some(boundary.clone());
        let root = Path::new("C:/fixture/assets");
        let folder = root.join(&draft.folder);
        let overlaps = |path| {
            let selection = FileSources::from(vec![path]);
            scene_write_matches(root, &draft, true, &selection)
        };
        assert!(overlaps(folder.join(SCENE_MANIFEST_FILE_NAME)));
        assert!(overlaps(folder.clone()));
        assert!(overlaps(root.join(draft.placements_path())));
        assert!(overlaps(root.join(boundary)));
        assert!(overlaps(folder.join("vegetation/models/sample.json")));
        assert!(!overlaps(folder.join("notes.txt")));
        assert!(!overlaps(root.join("unrelated/scene.glb")));
    }
}
