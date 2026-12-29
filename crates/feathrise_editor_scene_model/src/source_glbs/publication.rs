//! 场景源文件的发布契约。冻结原件和撤销基线只由模型组装。
use super::*;
use bevy::{prelude::Resource, tasks::Task, world_serialization::WorldAsset, asset::AssetId};

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum SourcePublication {
    Draft,
    Scene(AssetId<WorldAsset>, u64),
}

pub type Prepared = Result<Option<(SourceGlbEdits, usize)>, String>;

/// 场景只持有任务和采用条件。宿主为两个入口安装相同的后台编辑器。
#[derive(Resource)]
pub struct SourceGlbBackend(pub fn(PathBuf, SourceGlbEdits, SourceGlbTarget, SourceGlbOperation) -> Task<Prepared>);

/// 同一次后台编码和校验生成的文件、目录及变更。历史身份由模型从冻结来源继承。
pub struct CheckedSourceFile {
    pub document: AnimationDocument,
    pub bytes: Arc<Vec<u8>>,
    pub file_hash: String,
    pub file: Arc<MountedFile>,
    pub preview_requires_rewrite: bool,
    pub cleanup: Option<Arc<MainFileCleanup>>,
    pub material_changes: Arc<BTreeMap<String, (ScenePlacementAssetTarget, ScenePlacementAssetTarget)>>,
}

impl SourceGlbEdits {
    pub fn original_poses(&self, path: &str) -> Arc<BTreeMap<usize, Option<Transform>>> {
        self.version(path).map_or_else(Arc::default, |v| v.original_node_poses.clone())
    }

    /// 仅在后台候选内写时复制。所有文件完成并复核后，调用方才把整批交给场景。
    pub fn record_file(
        &mut self,
        path: String,
        loaded: FrozenSource,
        checked: CheckedSourceFile,
        original_node_poses: Arc<BTreeMap<usize, Option<Transform>>>,
        original_target: &SourceGlbTarget,
        materials: bool,
    ) {
        let FrozenSource { original_hash, original, external, .. } = loaded;
        let CheckedSourceFile {
            document, bytes, file_hash, file, preview_requires_rewrite, cleanup, material_changes,
        } = checked;
        let old_version = self.version(&path);
        let content_hash = source_content_hash(&file_hash, &external);
        let baseline = old_version.and_then(|v| v.data.baseline.clone());
        let data = SourceData::file(document, bytes, baseline);
        // 清单与草稿共用历史，切换选择、撤销或新增同源实例都能重放。
        let projection = old_version.map(|v| v.geometry_projection.clone()).unwrap_or_default();
        let projection = if cleanup.is_some() || materials { projection } else { projection.after_edit(None) };
        let edited = (path == original_target.path && self.scene(&path).is_some())
            .then_some(original_target.node.as_ref()).flatten();
        let original_scene_meshes = SourceGlbVersion::original_meshes_after(old_version, edited, &file);
        let surface = old_version.and_then(|v| v.surface.clone());
        let version = SourceGlbVersion {
            surface, mounted_surface: old_version.and_then(|v| v.mounted_surface.clone()),
            cleanup, material_changes, file, original_hash, content_hash, data,
            original, external, preview_requires_rewrite, original_node_poses,
            original_scene_meshes, geometry_projection: projection,
        };
        Arc::make_mut(&mut self.0).insert(path, version);
    }
}
