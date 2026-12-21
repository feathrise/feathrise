//! 待删源 GLB 的冻结版本、路径索引和保存回执。对外不开放伪造源文件摘要的构造器。
use super::{source_path, verify_source_hash, SourceGlbEdits};
use bevy::prelude::Resource;
use feathrise_editor_project_browser_model::file_operations::{FileSources, platform_path};
use feathrise_scene_content::{SceneId, ScenePlacementRecord, SceneManifestAsset, authoring_io::file_hash};
use std::{collections::{BTreeMap, BTreeSet}, path::{Path, PathBuf}, sync::Arc};

#[derive(Clone)]
pub struct GlbDeletion {
    pub placement_id: String,
    relative: String,
    expected_hash: String,
}

impl GlbDeletion {
    /// 捕获点只读取文件。异步结果由单行摆放事务再次核对后才进入草稿。
    pub fn capture(root: &Path, placement_id: String, relative: String) -> Result<Self, String> {
        let path = source_path(root, &relative)?;
        if !path.is_file() { return Err(format!("源 GLB 不是普通文件：{relative}")); }
        Ok(Self {
            placement_id,
            relative,
            expected_hash: file_hash(&path)?,
        })
    }

    pub fn relative(&self) -> &str { &self.relative }
    pub fn same_version(&self, other: &Self) -> bool { self.expected_hash == other.expected_hash }

    pub fn heap_bytes(&self) -> usize {
        self.placement_id.capacity() + self.relative.capacity() + self.expected_hash.capacity()
    }

    pub fn verify_path(&self, root: &Path) -> Result<PathBuf, String> {
        let path = source_path(root, &self.relative)?;
        verify_source_hash(&path, &self.expected_hash)?;
        Ok(path)
    }
}

pub type GlbDeletions = Arc<BTreeMap<String, GlbDeletion>>;

#[derive(Default)]
pub struct GlbDeletionReceipt {
    pub removed: BTreeSet<PathBuf>,
    pub failures: Vec<String>,
}

impl GlbDeletionReceipt {
    pub fn removed_source(&self, path: &Path) -> bool {
        self.removed.contains(&platform_path(path))
    }
}

pub struct GlbDeletionSources {
    pub root: PathBuf,
    pub pending: GlbDeletions,
    pub files: FileSources,
    pub relative_keys: BTreeSet<String>,
}

/// 只借用保存快照中的引用记录，后台检查不复制场景、放置数组和资产内容。
pub struct DeletionDraft<'a> {
    pub scene: &'a SceneId,
    pub placements: &'a [ScenePlacementRecord],
    pub path: String,
    pub edits: &'a SourceGlbEdits,
    pub manifest: &'a SceneManifestAsset,
    pub pending: &'a GlbDeletions,
}

/// 检查和真正删除分居同一作者事务的提交两侧。中途失败时不调用 finish。
#[derive(Resource, Clone, Copy)]
pub struct GlbDeletionBackend {
    pub index: fn(PathBuf, GlbDeletions) -> GlbDeletionSources,
    pub preflight: for<'a> fn(&Path, DeletionDraft<'a>) -> Result<Vec<&'a GlbDeletion>, String>,
    pub finish: fn(&Path, Vec<&GlbDeletion>) -> GlbDeletionReceipt,
}
