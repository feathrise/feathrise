//! 场景中的文件引用与独立文件标签共用解析入口。一个后台任务服务同源的所有摆放。

use super::{CachedGltfAssetPhase, EditorGltfBrowserState, add_asset_summary, remove_asset_summary};
use super::super::{content, mounted::MountedFile};
use bevy::{asset::AssetId, tasks::{AsyncComputeTaskPool, Task, futures::check_ready}, world_serialization::WorldAsset};
use std::{path::PathBuf, sync::{Arc, atomic::{AtomicBool, Ordering}}};
use feathrise_editor_animation_model::data::AnimationDocument;

pub(in crate::ui::gltf_browser) struct FileJob {
    pub(super) path: String,
    absolute: PathBuf,
    revision: u64,
    id: Option<AssetId<WorldAsset>>,
    shared: Option<Arc<content::Index>>,
    cancel: Arc<AtomicBool>,
    task: Task<Result<Arc<MountedFile>, String>>,
}

impl FileJob {
    pub(super) fn start(root: PathBuf, path: String, revision: u64, id: Option<AssetId<WorldAsset>>,
        draft: Option<Arc<AnimationDocument>>, shared: Option<Arc<content::Index>>) -> Self {
        let absolute = root.join(&path);
        let destination = absolute.clone();
        let cancel = Arc::new(AtomicBool::new(false));
        let reading = cancel.clone();
        let relative = path.clone();
        let worker_shared = shared.clone();
        let task = AsyncComputeTaskPool::get().spawn(async move {
            let index = match worker_shared {
                Some(index) => index, // 同一 Scene0 目录只补外部实例绑定，不再重复解析文件。
                None => content::load(root, relative, draft, reading).await?,
            };
            Ok(MountedFile::new(destination, index))
        });
        Self { path, absolute, revision, id, shared, cancel, task }
    }

    pub(super) fn cancel_path(&self, path: &str) {
        if self.path == path { self.cancel(); }
    }

    pub(in crate::ui::gltf_browser) fn cancel(&self) {
        self.cancel.store(true, Ordering::Release);
    }
}

impl Drop for FileJob {
    fn drop(&mut self) { self.cancel.store(true, Ordering::Release); }
}

pub(super) fn poll(state: &mut EditorGltfBrowserState, animation: Option<&crate::ui::asset_preview::AnimationEditorState>) -> bool {
    let Some(job) = state.file_job.as_mut() else { return false };
    let Some(result) = check_ready(&mut job.task) else { return false };
    let job = state.file_job.take().unwrap();
    let draft = animation.and_then(|state| state.sessions.get(&job.absolute)).map(|s| &s.document);
    let obsolete_draft = state.assets.get(&job.path).is_some_and(|cache| !cache.draft_matches(draft));
    let obsolete_shared = job.shared.as_ref().is_some_and(|index| {
        state.main_glb_path.as_deref() != Some(&job.path)
            || state.main_file.as_ref().is_none_or(|main| main.file.path != job.absolute
                || !Arc::ptr_eq(&main.file.index, index))
    });
    if obsolete_draft || obsolete_shared || job.cancel.load(Ordering::Acquire) {
        // 主场景在后台构建期间换代时必须重读或改用新索引，不能发布旧绑定。
        if obsolete_draft || obsolete_shared { super::enqueue_loading_path(state, &job.path); }
        if let Ok(file) = result { state.retirement.release_file(file); }
        return false;
    }
    adopt(state, &job.path, job.id, job.revision, result)
}

impl super::CachedGltfAsset {
    pub(super) fn draft_matches(&self, current: Option<&Arc<AnimationDocument>>) -> bool {
        self.draft.as_ref().map(std::sync::Weak::as_ptr) == current.map(Arc::as_ptr)
    }
}

impl EditorGltfBrowserState {
    // 场景入口与验收均只认当前文件草稿已采用的目录，不能使用等待重载的旧行。
    pub(in crate::ui) fn ready_index(&self, path: &str, draft: Option<&Arc<AnimationDocument>>) -> Option<&Arc<content::Index>> {
        let cache = self.assets.get(path)?;
        (cache.phase == CachedGltfAssetPhase::Ready && cache.draft_matches(draft) && !self.pending_asset_invalidations.contains(path))
            .then(|| self.file_index(path)?.ok()).flatten()
    }
}

pub(super) fn adopt(state: &mut EditorGltfBrowserState, path: &str, id: Option<AssetId<WorldAsset>>,
    revision: u64, result: Result<Arc<MountedFile>, String>) -> bool {
    if !state.assets.get(path).is_some_and(|cached| cached.handle.as_ref().map(|handle| handle.id()) == id
        && cached.content_revision == revision && cached.phase == CachedGltfAssetPhase::Loading)
    {
        if let Ok(file) = result { state.retirement.release_file(file); }
        return false;
    }
    let file = match result {
        Ok(file) => file,
        Err(error) => {
            state.assets.get_mut(path).unwrap().error = Some(error);
            return super::mark_asset_failed(state, path);
        }
    };
    remove_asset_summary(state, CachedGltfAssetPhase::Loading);
    let cached = state.assets.get_mut(path).unwrap();
    let previous = cached.file.replace(file);
    cached.error = None;
    cached.phase = CachedGltfAssetPhase::Ready;
    if let Some(previous) = previous { state.retirement.release_file(previous); }
    add_asset_summary(state, CachedGltfAssetPhase::Ready);
    true
}
