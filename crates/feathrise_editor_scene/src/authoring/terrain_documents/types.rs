//! 场景持有当前地形与停放槽，画布加载、切换、历史和保存共享相同字段。
use super::super::resources::EditorSceneDraft;
pub(crate) use feathrise_editor_scene_model::terrain::{TerrainCanvas, TerrainDocumentIdentity};
use feathrise_scene_content::*;
use std::{collections::{BTreeMap, BTreeSet}, sync::Arc};

#[derive(Clone, Default)]
pub(crate) struct TerrainDocumentStore {
    pub active: Option<TerrainDocumentIdentity>,
    /// 根静水独立于网格；切换私有画布时仅停放水文档及其像素、路径和保存责任。
    pub root_water: Option<RootWaterCanvas>,
    /// 根植被图层和私有地形独立保存，切换地形只停放共享快照。
    pub root_vegetation: Option<Arc<TerrainCanvas>>,
    /// 空场景打开只冻结磁盘基线；真正编辑后才转为登记责任，避免无操作即产生未保存提示。
    pub root_vegetation_unregistered_hash: Option<String>,
    /// 根植被JSON独立记脏；共享active_dirty不能把一次根水修改复制成植被保存责任。
    pub root_vegetation_dirty: bool,
    pub root_water_revision: u64,
    pub values: BTreeMap<TerrainId, Arc<TerrainCanvas>>,
    pub scoped_through: usize,
    /// 仅保存投影使用；阻止对象画布保存制造另一份场景/角色/摆放文档。
    pub detached: bool,
    pub active_dirty: bool,
    pub saved: BTreeSet<TerrainId>,
    /// 停放槽无需复制大画布；撤销首次迁移时仍须采用保存后的精确GLB基线。
    pub saved_digests: BTreeMap<TerrainId, [u8; 32]>,
    /// 停放时增量登记脏责任，UI/关闭门不再逐帧扫描全部缓存画布。
    pub dirty_stored: BTreeSet<TerrainId>,
    pub loading: bool,
    pub paint_groups_dirty: bool, // 场景容器的绘制关联独立于活动网格脏位。
}
#[derive(Clone, Default)]
pub(crate) struct RootWaterCanvas {
    pub revision: u64,
    /// 仅改水位或删除最后一层时没有R8脏层，仍须保留根JSON的保存责任。
    pub structural_dirty: bool,
    pub water: Option<SceneWaterAsset>,
    pub water_masks: BTreeMap<String, Arc<Vec<u8>>>,
    pub water_asset_path: String,
    pub water_dirty_layers: BTreeSet<String>,
    pub water_catalog_registration_required: bool,
    pub water_registration_source_hash: Option<String>,
}

impl EditorSceneDraft {
    pub(crate) fn swap_terrain_canvas(&mut self, canvas: &mut TerrainCanvas) {
        // 字段整体交换保持源/派生/脏层同代，不允许把A对象的描述与B对象的像素配对。
        macro_rules! swap { ($($field:ident),* $(,)?) => { $(std::mem::swap(&mut canvas.$field, &mut self.$field);)* }; }
        swap!(
            terrain_mesh,
            terrain_editing_index,
            terrain_source_sha256,
            terrain_overwrite_authorized_sha256,
            heights,
            surface,
            surface_weights,
            surface_indices,
            puddle_mask,
            vegetation,
            vegetation_densities,
            vegetation_nonzero_layers,
            vegetation_density_stats,
            vegetation_author_densities,
            vegetation_conflicts,
            water,
            water_masks,
            water_asset_path,
            terrain_dirty,
            surface_dirty,
            puddles_dirty,
            vegetation_dirty_layers,
            vegetation_author_dirty_layers,
            water_dirty_layers,
            water_catalog_registration_required,
            water_registration_source_hash,
            vegetation_registration_source_hash
        );
        std::mem::swap(&mut canvas.identity, &mut self.terrain_documents.active);
        std::mem::swap(
            &mut canvas.structural_dirty,
            &mut self.terrain_documents.active_dirty,
        );
    }

    pub(crate) fn terrain_canvas_snapshot(&self) -> TerrainCanvas {
        TerrainCanvas {
            vegetation_only: false,
            identity: self.terrain_documents.active.clone(),
            structural_dirty: self.terrain_documents.active_dirty,
            terrain_mesh: self.terrain_mesh.clone(),
            terrain_editing_index: self.terrain_editing_index.clone(),
            terrain_source_sha256: self.terrain_source_sha256,
            terrain_overwrite_authorized_sha256: self.terrain_overwrite_authorized_sha256,
            heights: self.heights.clone(),
            surface: self.surface.clone(),
            surface_weights: self.surface_weights.clone(),
            surface_indices: self.surface_indices.clone(),
            puddle_mask: self.puddle_mask.clone(),
            vegetation: self.vegetation.clone(),
            vegetation_densities: self.vegetation_densities.clone(),
            vegetation_nonzero_layers: self.vegetation_nonzero_layers.clone(),
            vegetation_density_stats: self.vegetation_density_stats.clone(),
            vegetation_author_densities: self.vegetation_author_densities.clone(),
            vegetation_conflicts: self.vegetation_conflicts.clone(),
            water: self.water.clone(),
            water_masks: self.water_masks.clone(),
            water_asset_path: self.water_asset_path.clone(),
            terrain_dirty: self.terrain_dirty,
            surface_dirty: self.surface_dirty,
            puddles_dirty: self.puddles_dirty,
            vegetation_dirty_layers: self.vegetation_dirty_layers.clone(),
            vegetation_author_dirty_layers: self.vegetation_author_dirty_layers.clone(),
            water_dirty_layers: self.water_dirty_layers.clone(),
            water_catalog_registration_required: self.water_catalog_registration_required,
            water_registration_source_hash: self.water_registration_source_hash.clone(),
            vegetation_registration_source_hash: self.vegetation_registration_source_hash.clone(),
        }
    }

    pub fn stored_terrain_changes(&self) -> bool {
        self.stored_terrain_changes_with_root_registration(true)
    }

    /// 纯加载补齐只忽略根文档登记，显式保存仍通过原脏位读取完整登记责任。
    pub(in crate::authoring) fn stored_terrain_edits(&self) -> bool {
        self.stored_terrain_changes_with_root_registration(false)
    }

    fn stored_terrain_changes_with_root_registration(&self, include_root_registration: bool) -> bool {
        let store = &self.terrain_documents;
        !store.dirty_stored.is_empty()
            || store.active_dirty
            || store.paint_groups_dirty
            || store.root_water.as_ref().is_some_and(|canvas| {
                if include_root_registration {
                    canvas.dirty()
                } else {
                    canvas.dirty_without_registration()
                }
            })
            || store.root_vegetation.as_ref().is_some_and(|canvas| {
                if include_root_registration {
                    canvas.dirty()
                } else {
                    canvas.dirty_without_registration()
                }
            })
    }
    pub fn terrain_manifest(&self) -> &SceneManifestAsset {
        self.terrain_documents
            .active
            .as_ref()
            .map_or(&self.manifest, |active| &active.manifest)
    }
    pub fn terrain_manifest_mut(&mut self) -> &mut SceneManifestAsset {
        self.terrain_documents
            .active
            .as_mut()
            .map_or(&mut self.manifest, |active| &mut active.manifest)
    }
    pub fn terrain_folder(&self) -> &str {
        self.terrain_documents
            .active
            .as_ref()
            .map_or(&self.folder, |active| &active.folder)
    }
    pub fn terrain_point(&self, world: bevy::prelude::Vec3) -> bevy::prelude::Vec3 {
        self.terrain_documents
            .active
            .as_ref()
            .map_or(world, |active| {
                active
                    .definition
                    .transform
                    .as_transform()
                    .to_matrix()
                    .inverse()
                    .transform_point3(world)
            })
    }
    pub fn uses_legacy_clipmap_cursor(&self) -> bool {
        self.manifest.terrains.is_none()
            && self.terrain_manifest().terrain.kind == SceneTerrainKind::SparseClipmap
    }
}
