//! 红色删除绑定摆放及源字节。只在场景保存成功后永久删除实际 GLB。

use super::{source_path, verify_source_hash};
use bevy::tasks::{AsyncComputeTaskPool, Task, futures::check_ready};
use crate::authoring::{EditorSceneDraft, files::{
    asset_path_collision_key, read_scene_catalog, read_scene_manifest_for_reference_check, safe_asset_path,
}};
use crate::ui::scene_documents::SceneDocuments;
use feathrise_scene_content::{SceneId, ScenePlacementRecord, read_scene_placements};
use feathrise_scene_content::authoring_io::file_hash;
use feathrise_editor_project_browser_model::file_operations::{FileSources, platform_path};
use std::{collections::{BTreeMap, BTreeSet}, path::{Path, PathBuf}, sync::Arc};

#[derive(Clone)]
pub(crate) struct GlbDeletion {
    pub(crate) placement_id: String,
    relative: String,
    expected_hash: String,
}

impl GlbDeletion {
    /// 捕获点只读取文件。异步结果由单行摆放事务再次核对后才进入草稿。
    pub(crate) fn capture(root: &Path, placement_id: String, relative: String) -> Result<Self, String> {
        let path = source_path(root, &relative)?;
        if !path.is_file() { return Err(format!("源 GLB 不是普通文件：{relative}")); }
        Ok(Self {
            placement_id,
            relative,
            expected_hash: file_hash(&path)?,
        })
    }

    pub(crate) fn relative(&self) -> &str { &self.relative }

    pub(crate) fn heap_bytes(&self) -> usize {
        self.placement_id.capacity() + self.relative.capacity() + self.expected_hash.capacity()
    }

    fn verify_path(&self, root: &Path) -> Result<PathBuf, String> {
        let path = source_path(root, &self.relative)?;
        verify_source_hash(&path, &self.expected_hash)?;
        Ok(path)
    }
}

pub(crate) type GlbDeletions = Arc<BTreeMap<String, GlbDeletion>>;

#[derive(Default)]
pub(crate) struct GlbDeletionReceipt {
    pub(crate) removed: BTreeSet<PathBuf>,
    pub(crate) failures: Vec<String>,
}

impl GlbDeletionReceipt {
    pub(crate) fn removed_source(&self, path: &Path) -> bool {
        self.removed.contains(&platform_path(path))
    }
}

/// 只在正常保存的已有后台事务中读取项目目录及摆放。失败发生在开始写入前。
pub(crate) fn preflight<'a>(root: &Path, draft: &'a EditorSceneDraft) -> Result<Vec<&'a GlbDeletion>, String> {
    if draft.glb_deletions.is_empty() { return Ok(Vec::new()); }
    let mut targets = BTreeMap::<_, &GlbDeletion>::new();
    for deletion in draft.glb_deletions.values() {
        let key = asset_path_collision_key(Path::new(deletion.relative()));
        let previous = targets.entry(key).or_insert(deletion);
        if previous.expected_hash != deletion.expected_hash {
            return Err(format!("同一源 GLB 的待删除版本不同：{}", deletion.relative()));
        }
    }
    for deletion in targets.values() { deletion.verify_path(root)?; }
    let key = |path: &str| asset_path_collision_key(Path::new(path));
    let shared = |scene: &SceneId, relative: &str| format!("源 GLB「{relative}」仍被场景 {scene} 使用；请移除引用或撤销文件删除");
    let verify_records = |scene: &SceneId, records: &[ScenePlacementRecord]| {
        for record in records {
            if let Some(target) = targets.get(&key(&record.asset_path)) {
                return Err(shared(scene, target.relative()));
            }
        }
        Ok(())
    };
    let verify_path = |scene: &SceneId, path: &str| {
        targets.get(&key(path)).map_or(Ok(()), |target| Err(shared(scene, target.relative())))
    };
    verify_records(&draft.scene_id, &draft.placements.placements)?;
    verify_path(&draft.scene_id, &draft.placements_path())?;
    for (path, _) in draft.source_glb_edits.0.iter() {
        verify_path(&draft.scene_id, path)?;
    }
    verify_path(&draft.scene_id, &draft.manifest.terrain.glb_path)?;
    for terrain in draft.manifest.terrains.as_deref().into_iter().flatten() {
        verify_path(&draft.scene_id, &terrain.terrain.glb_path)?;
    }
    let catalog = read_scene_catalog(root)
        .map_err(|error| format!("核对 GLB 引用时场景目录不可用：{error}"))?;
    for entry in catalog.scenes.iter().filter(|entry| entry.id != draft.scene_id) {
        let relative = entry.placements_path();
        verify_path(&entry.id, &relative)?;
        let path = safe_asset_path(root, &relative)?;
        let bytes = std::fs::read(&path).map_err(|error| format!("读取场景 {} 摆放以核对 GLB 引用失败：{error}", entry.id))?;
        let placements = read_scene_placements(&bytes, &relative)?;
        if placements.scene_id != entry.id {
            return Err(format!("场景 {} 摆放身份不一致，无法核对 GLB 引用", entry.id));
        }
        verify_records(&entry.id, &placements.placements)?;
        let manifest = read_scene_manifest_for_reference_check(root, entry)?;
        verify_path(&entry.id, &manifest.terrain.glb_path)?;
        for terrain in manifest.terrains.as_deref().into_iter().flatten() {
            verify_path(&entry.id, &terrain.terrain.glb_path)?;
        }
    }
    Ok(targets.into_values().collect())
}

/// 场景已持久化且作者锁仍在。文件失败时保留源，报告实际的部分完成结果。
pub(crate) fn finish(root: &Path, deletions: Vec<&GlbDeletion>) -> GlbDeletionReceipt {
    let mut receipt = GlbDeletionReceipt::default();
    for deletion in deletions {
        let result = deletion.verify_path(root).and_then(|path| {
            std::fs::remove_file(&path).map_err(|error| format!("永久删除源 GLB 失败：{error}"))?;
            Ok(platform_path(&path))
        });
        match result {
            Ok(path) => { receipt.removed.insert(path); }
            Err(error) => receipt.failures.push(format!("「{}」{error}", deletion.relative)),
        }
    }
    receipt
}

struct GlbDeletionSources {
    root: PathBuf,
    pending: GlbDeletions,
    files: FileSources,
    relative_keys: BTreeSet<String>,
}

impl GlbDeletionSources {
    fn build(root: PathBuf, pending: GlbDeletions) -> Self {
        let mut relative_keys = BTreeSet::new();
        let files = pending.values().map(|deletion| {
            relative_keys.insert(asset_path_collision_key(Path::new(deletion.relative())));
            root.join(deletion.relative())
        }).collect::<Vec<_>>().into();
        Self { root, pending, files, relative_keys }
    }
}

/// 删除源文件的预检先在后台索引冻结路径，主线程只分帧核对当前动画草稿。
#[derive(Default)]
pub(crate) struct GlbAuthorPreflight {
    ready: Option<GlbDeletionSources>,
    task: Option<Task<GlbDeletionSources>>,
    check: feathrise_editor_animation_model::resources::AnimationDraftScan,
    parked: ParkedGlbReferences,
}

impl GlbAuthorPreflight {
    fn adopt_index(&mut self) {
        if let Some(index) = self.task.as_mut().and_then(check_ready) {
            self.task = None;
            self.ready = Some(index);
        }
    }

    pub(crate) fn reset(&mut self, retirement: Option<&mut crate::authoring::AuthoringRetirement>) {
        self.adopt_index();
        self.retire_index(retirement);
    }

    fn retire_index(&mut self, retirement: Option<&mut crate::authoring::AuthoringRetirement>) {
        if let Some(index) = self.ready.take() && let Some(retirement) = retirement {
            retirement.push(index);
        }
        self.check = Default::default();
        self.parked = Default::default();
    }

    pub(crate) fn sources(&self) -> Option<&FileSources> {
        self.ready.as_ref().map(|index| &index.files)
    }

    /// 停放场景与动画使用同一个待删除版本，已废弃的路径索引不能继续用于场景检查。
    pub(crate) fn advance_parked(&mut self, documents: &SceneDocuments) -> Result<bool, String> {
        let index = self.ready.as_ref().expect("先确认待删除源路径索引");
        self.parked.advance(documents, &index.relative_keys)
    }

    pub(crate) fn advance(&mut self, root: &Path, pending: &GlbDeletions,
        authors: &crate::ui::file_manager::ExternalFileAuthors,
        retirement: Option<&mut crate::authoring::AuthoringRetirement>,
    ) -> Result<bool, String> {
        self.adopt_index();
        if let Some(index) = self.ready.as_ref().filter(|index| index.root == root && Arc::ptr_eq(&index.pending, pending)) {
            return authors.advance_blocker(&mut self.check, &index.files);
        }
        self.retire_index(retirement);
        if self.task.is_none() {
            let (root, pending) = (root.to_owned(), pending.clone());
            self.task = Some(AsyncComputeTaskPool::get().spawn(async move { GlbDeletionSources::build(root, pending) }));
        }
        Ok(false)
    }
}

/// 停放标签的未保存引用还没写盘，按帧扫描借用记录，避免在保存输入帧拷贝或遍历全部场景。
#[derive(Default)]
struct ParkedGlbReferences {
    revision: Option<Arc<()>>,
    scene: Option<SceneId>,
    record: usize,
}

impl ParkedGlbReferences {
    fn advance(&mut self, documents: &SceneDocuments, paths: &BTreeSet<String>) -> Result<bool, String> {
        use std::ops::Bound::{Excluded, Unbounded};

        let revision = documents.parked.revision();
        if self.revision.as_ref().is_none_or(|previous| !Arc::ptr_eq(previous, revision)) {
            self.revision = Some(revision.clone());
            self.scene = documents.parked.first_key_value().map(|(scene, _)| scene.clone());
            self.record = 0;
        }
        for _ in 0..16 { // 和同一保存入口的摆放采集一样跨帧继续，无场景总量限制。
            let Some(scene) = self.scene.as_ref() else { return Ok(true); };
            let draft = documents.parked.get(scene).and_then(|document| document.session.draft.as_ref());
            let record = draft.and_then(|draft| draft.placements.placements.get(self.record));
            if let Some(record) = record {
                if paths.contains(&asset_path_collision_key(Path::new(&record.asset_path))) {
                    return Err(format!("源 GLB「{}」仍被打开的场景 {scene} 使用", record.asset_path));
                }
                self.record += 1;
            } else {
                self.scene = documents.parked.range((Excluded(scene.clone()), Unbounded)).next().map(|(next, _)| next.clone());
                self.record = 0;
            }
        }
        Ok(self.scene.is_none())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{authoring::{EditorAuthoringSession, test_heightfield_draft}, ui::scene_documents::SceneDocumentSnapshot};

    #[test]
    fn parked_glb_references_resume_and_recheck_a_changed_snapshot() {
        let deletion = GlbDeletion {
            placement_id: "pending".into(), relative: "model.glb".into(), expected_hash: String::new(),
        };
        let pending = Arc::new(BTreeMap::from([(deletion.placement_id.clone(), deletion)]));
        let mut preflight = GlbAuthorPreflight {
            ready: Some(GlbDeletionSources::build(PathBuf::from("assets"), pending)),
            ..Default::default()
        };
        let scene = SceneId::parse("PARKED-GLB-REFERENCE").unwrap();
        let mut draft = test_heightfield_draft(Arc::new(vec![0; 121]));
        draft.scene_id = scene.clone();
        let mut record = crate::viewport::placement_move::interaction_tests::record();
        record.asset_path = "other.glb".into();
        draft.placements.placements = vec![record; 48];
        let mut documents = SceneDocuments::default();
        documents.parked.insert(scene.clone(), SceneDocumentSnapshot::with_test_session(EditorAuthoringSession {
            draft: Some(draft), ..Default::default()
        }));

        assert!(!preflight.advance_parked(&documents).unwrap());
        assert_eq!(preflight.parked.record, 16);
        assert!(!preflight.advance_parked(&documents).unwrap());
        assert_eq!(preflight.parked.record, 32);

        // 同一记录数量和作者修订下，改动已检查过的引用也必须重新检查。
        let parked = documents.parked.get_mut(&scene).unwrap();
        parked.session.draft.as_mut().unwrap().placements.placements[0].asset_path = "MODEL.glb".into();
        let error = preflight.advance_parked(&documents).unwrap_err();
        assert!(error.contains(scene.as_str()) && error.contains("MODEL.glb"), "{error}");

        documents.parked.remove(&scene).unwrap();
        assert!(preflight.advance_parked(&documents).unwrap());
    }
}
