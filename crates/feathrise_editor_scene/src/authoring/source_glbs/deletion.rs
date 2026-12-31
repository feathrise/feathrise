//! 当前作者会话向同一保存事务提供冻结源文件和停放场景的未保存引用。
use bevy::tasks::{AsyncComputeTaskPool, Task, futures::check_ready};
use crate::authoring::{EditorSceneDraft, files::asset_path_collision_key};
use crate::ui::scene_documents::SceneDocuments;
use feathrise_scene_content::SceneId;
use feathrise_editor_project_browser_model::file_operations::FileSources;
use std::{collections::BTreeSet, path::{Path, PathBuf}, sync::Arc};
pub(crate) use feathrise_editor_scene_model::source_glbs::deletion::{
    GlbDeletion, GlbDeletions, GlbDeletionBackend,
};
use feathrise_editor_scene_model::source_glbs::deletion::{DeletionDraft, GlbDeletionSources};

pub(crate) fn preflight<'a>(root: &Path, draft: &'a EditorSceneDraft, backend: Option<GlbDeletionBackend>)
    -> Result<Vec<&'a GlbDeletion>, String> {
    if draft.glb_deletions.is_empty() { return Ok(Vec::new()); }
    let backend = backend.ok_or("源 GLB 删除事务尚未安装")?;
    (backend.preflight)(root, DeletionDraft {
        scene: &draft.scene_id, placements: &draft.placements.placements, path: draft.placements_path(),
        edits: &draft.source_glb_edits, manifest: &draft.manifest, pending: &draft.glb_deletions,
    })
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
    pub(crate) fn advance_parked(&mut self, documents: &SceneDocuments) -> Result<bool, (PathBuf, String)> {
        let index = self.ready.as_ref().expect("先确认待删除源路径索引");
        self.parked.advance(documents, &index.root, &index.relative_keys)
    }

    pub(crate) fn advance(&mut self, root: &Path, pending: &GlbDeletions, backend: GlbDeletionBackend,
        authors: &crate::ui::file_manager::ExternalFileAuthors,
        retirement: Option<&mut crate::authoring::AuthoringRetirement>,
    ) -> Result<bool, (PathBuf, String)> {
        self.adopt_index();
        if let Some(index) = self.ready.as_ref().filter(|index| index.root == root && Arc::ptr_eq(&index.pending, pending)) {
            return authors.advance_blocked_file(&mut self.check, &index.files);
        }
        self.retire_index(retirement);
        if self.task.is_none() {
            let (root, pending) = (root.to_owned(), pending.clone());
            self.task = Some(AsyncComputeTaskPool::get().spawn(async move { (backend.index)(root, pending) }));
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
    fn advance(&mut self, documents: &SceneDocuments, root: &Path, paths: &BTreeSet<String>) -> Result<bool, (PathBuf, String)> {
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
                    return Err((root.join(&record.asset_path), format!("源 GLB「{}」仍被打开的场景 {scene} 使用", record.asset_path)));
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
        let path = "skinned_rig.glb";
        let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../feathrise_editor_animation/tests/fixtures/animation_preview")
            .canonicalize().unwrap();
        let deletion = feathrise_editor_scene_files::capture_deletion(&root, "pending".into(), path.into()).unwrap();
        let pending = Arc::new(std::collections::BTreeMap::from([(deletion.placement_id.clone(), deletion)]));
        let mut preflight = GlbAuthorPreflight {
            ready: Some((feathrise_editor_source_glb::deletion_backend().index)(root, pending)),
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
        parked.session.draft.as_mut().unwrap().placements.placements[0].asset_path = "SKINNED_RIG.glb".into();
        let (blocked, error) = preflight.advance_parked(&documents).unwrap_err();
        assert_eq!(blocked, preflight.ready.as_ref().unwrap().root.join("SKINNED_RIG.glb"));
        assert!(error.contains(scene.as_str()) && error.contains("SKINNED_RIG.glb"), "{error}");

        documents.parked.remove(&scene).unwrap();
        assert!(preflight.advance_parked(&documents).unwrap());
    }
}
