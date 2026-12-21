//! 同一地形的几何、像素与脏责任共享完整槽位。停放和后台加载都保留原像素所有权。
use feathrise_editor_surface_model::vegetation::{CompiledDensityImage, CompiledDensityStats};
use feathrise_scene_content::*;
use feathrise_terrain::{TerrainEditingIndex, TerrainMeshInput};
use std::{collections::{BTreeMap, BTreeSet}, sync::Arc};

#[derive(Clone)]
pub struct TerrainDocumentIdentity {
    pub definition: Arc<SceneTerrainObject>,
    pub manifest: SceneManifestAsset,
    pub folder: String,
}

#[derive(Clone, Default)]
pub struct TerrainCanvas {
    /// 跨网格冷目标只载入植被；首次成为活动画布时补齐其余域，不能重新读取已画植被。
    pub vegetation_only: bool,
    pub structural_dirty: bool,
    pub identity: Option<TerrainDocumentIdentity>,
    pub terrain_mesh: Option<Arc<TerrainMeshInput>>,
    pub terrain_editing_index: Option<Arc<TerrainEditingIndex>>,
    pub terrain_source_sha256: Option<[u8; 32]>,
    pub terrain_overwrite_authorized_sha256: Option<[u8; 32]>,
    pub heights: Option<Arc<Vec<u16>>>,
    pub surface: Option<SceneSurfaceAsset>,
    pub surface_weights: Option<Arc<Vec<u8>>>,
    pub surface_indices: Option<Arc<Vec<u8>>>,
    pub puddle_mask: Option<Arc<Vec<u8>>>,
    pub vegetation: Option<SceneVegetationAsset>,
    pub vegetation_densities: BTreeMap<String, Arc<Vec<u8>>>,
    pub vegetation_nonzero_layers: BTreeSet<String>,
    pub vegetation_density_stats: BTreeMap<String, CompiledDensityStats>,
    pub vegetation_author_densities: BTreeMap<String, Arc<Vec<u8>>>,
    pub vegetation_conflicts: BTreeMap<String, CompiledDensityImage>,
    pub water: Option<SceneWaterAsset>,
    pub water_masks: BTreeMap<String, Arc<Vec<u8>>>,
    pub water_asset_path: String,
    pub terrain_dirty: bool,
    pub surface_dirty: bool,
    pub puddles_dirty: bool,
    pub vegetation_dirty_layers: BTreeSet<String>,
    pub vegetation_author_dirty_layers: BTreeSet<String>,
    pub water_dirty_layers: BTreeSet<String>,
    pub water_catalog_registration_required: bool,
    pub water_registration_source_hash: Option<String>,
    pub vegetation_registration_source_hash: Option<String>,
}
impl TerrainCanvas {
    pub fn validate_paths(&self, root: &std::path::Path, folder: &str) -> Result<(), String> {
        let check = |path: &str| {
            feathrise_editor_assets::files::safe_scene_private_asset_path(root, folder, path).map(|_| ())
        };
        if let Some(surface) = &self.surface {
            for path in [
                &surface.weight_source_path,
                &surface.weight_texture_path,
                &surface.index_source_path,
                &surface.index_texture_path,
            ] {
                check(path)?;
            }
        }
        if let Some(vegetation) = &self.vegetation {
            for layer in &vegetation.layers {
                check(&layer.density_source_path)?;
                check(&layer.density_texture_path)?;
            }
            if let Some(authoring) = &vegetation.authoring {
                for layer in &authoring.layers {
                    check(&layer.density_source_path)?;
                }
            }
        }
        if let Some(water) = &self.water {
            check(&self.water_asset_path)?;
            for layer in &water.layers {
                check(&layer.mask_source_path)?;
                check(&layer.mask_texture_path)?;
            }
        }
        if let Some(puddles) = self
            .identity
            .as_ref()
            .and_then(|identity| identity.manifest.puddles.as_ref())
        {
            check(&puddles.source_path)?;
            check(&puddles.texture_path)?;
        }
        Ok(())
    }
    pub fn dirty(&self) -> bool {
        self.dirty_without_registration()
            || self.water_catalog_registration_required
            || self.water_registration_source_hash.is_some()
            || self.vegetation_registration_source_hash.is_some()
    }

    pub fn dirty_without_registration(&self) -> bool {
        self.structural_dirty
            || self.terrain_dirty
            || self.surface_dirty
            || self.puddles_dirty
            || !self.vegetation_dirty_layers.is_empty()
            || !self.vegetation_author_dirty_layers.is_empty()
            || !self.water_dirty_layers.is_empty()
    }
    pub fn clear_dirty(&mut self) {
        self.structural_dirty = false;
        self.terrain_dirty = false;
        self.surface_dirty = false;
        self.puddles_dirty = false;
        self.vegetation_dirty_layers.clear();
        self.vegetation_author_dirty_layers.clear();
        self.water_dirty_layers.clear();
        self.water_catalog_registration_required = false;
        self.water_registration_source_hash = None;
        self.vegetation_registration_source_hash = None;
    }
}

/// 旧主网格沿用场景原资料目录；新对象的独立画布按稳定 ID 隔离，不受场景显示名影响。
pub fn author_folder(object: &SceneTerrainObject, scene: &SceneId, scene_folder: &str) -> String {
    if object.id == TerrainId::legacy() {
        scene_folder.to_owned()
    } else {
        object.private_folder(scene)
    }
}
