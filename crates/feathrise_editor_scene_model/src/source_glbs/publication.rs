//! 新源版本从冻结的原件和目录生成。这里统一维护外链、撤销基线与版本身份。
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

/// 计算结束后必须重新核对编辑前冻结的原件，不能把计算后的文件当作基线。
pub struct SourceCheck(OriginalGlb, GlbExternalSnapshot);

impl SourceCheck {
    pub fn verify(&self, root: &Path, relative: &str, before: &SourceGlbEdits) -> Result<(), String> {
        verify_frozen_source(&source_path_for_edits(root, relative, before)?, &self.0)?;
        self.1.check_disk()
    }
}

impl FrozenSource {
    pub fn check(&self) -> SourceCheck { SourceCheck(self.original.clone(), self.external.clone()) }
    pub fn hash(&self) -> &str { &self.content_hash }
}

impl SourceGlbEdits {
    pub fn original_poses(&self, path: &str) -> Arc<BTreeMap<usize, Option<Transform>>> {
        self.version(path).map_or_else(Arc::default, |v| v.original_node_poses.clone())
    }

    /// 对同一后台批次写时复制，任一文件失败时整个候选丢弃。
    pub fn stage_file(&mut self, root: &Path, path: String, document: GlbStructure,
        loaded: FrozenSource, original_node_poses: Arc<BTreeMap<usize, Option<Transform>>>,
        original_target: &SourceGlbTarget, materials: bool, cleanup: &Option<(Arc<MainFile>, usize)>,
    ) -> Result<usize, String> {
        let old_version = self.version(&path);
        let mut material_changes = old_version.map(|v| v.material_changes.clone()).unwrap_or_default();
        // 跨文件迁移和目录操作需要完整字节。
        let base = loaded.file_bytes()?;
        let FrozenSource { original_hash, original, external, .. } = loaded;
        let bytes = document.encode()?;
        if bytes == *base { return Ok(0); }
        // 替换文件不能悄悄引入尚未冻结的 URI，也不能在编辑时重读另一代资源。
        let document = external.open_document(bytes.clone())?;
        let preview_requires_rewrite = document.requires_self_contained_preview();
        // 非几何结构事务同样不能悄悄破坏同文件的作者配方或未知数据块。
        feathrise_scene_content::verify_scene_author_geometry_preserved(&base, &bytes)?;
        let changed_bytes = bytes.capacity();
        let file = if cleanup.is_some() { MountedFile::from_scene_bytes(&root.join(&path), &bytes)? }
            else { MountedFile::from_bytes(&root.join(&path), &bytes)? };
        if materials && cleanup.is_some() {
            // 只在后台比较这次清理实际改变的原生绑定。场景历史仍持有保存前的网格号和材质号。
            let old = feathrise_scene_content::read_scene_placements(&base, &path)?;
            let new = feathrise_scene_content::read_scene_placements(&bytes, &path)?;
            if old.placements.len() != new.placements.len() { return Err("清理材质改变了场景摆放数量".into()); }
            for (old, new) in old.placements.into_iter().zip(new.placements) {
                if old.id != new.id { return Err("清理材质改变了场景对象身份".into()); }
                if old.asset_target != new.asset_target {
                    Arc::make_mut(&mut material_changes).entry(old.id)
                        .and_modify(|pair| pair.1 = new.asset_target.clone())
                        .or_insert((old.asset_target, new.asset_target));
                }
            }
        }
        let content_hash = source_content_hash(&bytes_hash(&bytes), &external);
        let baseline = old_version.and_then(|v| v.data.baseline.clone());
        let data = SourceData::file(document, Arc::new(bytes), baseline);
        let cleanup = cleanup.as_ref().map(|(main, count)| Arc::new(MainFileCleanup {
            before: main.clone(), after: main.after_cleanup(file.clone()), count: *count,
        }));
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
        Ok(changed_bytes)
    }
}
