//! 待删源 GLB 的冻结版本、路径索引和保存回执。对外不开放伪造源文件摘要的构造器。
use super::SourceGlbEdits;
use feathrise_editor_assets::files::AssetFileSnapshot;
use bevy::prelude::Resource;
use feathrise_editor_project_browser_model::file_operations::{FileSources, platform_path};
use feathrise_scene_content::{SceneId, ScenePlacementRecord, SceneManifestAsset};
use std::{collections::{BTreeMap, BTreeSet}, path::{Path, PathBuf}, sync::Arc};

#[derive(Clone)]
pub struct GlbDeletion {
    pub placement_id: String,
    pub source: AssetFileSnapshot,
}

impl GlbDeletion {
    pub fn relative(&self) -> &str { self.source.relative() }
    pub fn same_version(&self, other: &Self) -> bool { self.source == other.source }
    pub fn heap_bytes(&self) -> usize { self.placement_id.capacity() + self.source.heap_bytes() }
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
