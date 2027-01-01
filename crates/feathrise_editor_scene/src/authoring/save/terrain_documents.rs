//! 对象画布保存投影只包含自己的作者域；集合更新在CPU池完成，所有文件复用唯一回滚事务。
use crate::authoring::{
    EditorSceneDraft,
    terrain_documents::{TerrainCanvas, TerrainDocumentStore},
};
use feathrise_scene_content::*;
use std::sync::Arc;

/// 只映射场景私有草稿。地形插件已确认对象归属、输出路径和本次全部保存责任。
fn projection(canvas: &TerrainCanvas) -> Result<EditorSceneDraft, String> {
    let identity = canvas.identity.as_ref().ok_or("对象画布没有完整来源身份")?;
    let map = identity.manifest.id.clone();
    Ok(EditorSceneDraft {
        scene_id: map.clone(),
        folder: identity.folder.clone(),
        placement_glb_hash: None,
        placement_json_hash: None,
        manifest_hash: None,
        recovered_placements: false,
        pruned_unrecoverable: false,
        scene_index_name: None,
        source_glb_edits: Default::default(),
        glb_deletions: Default::default(),
        manifest: identity.manifest.clone(),
        terrain_ground: None,
        terrain_documents: TerrainDocumentStore {
            detached: true,
            active: Some(identity.clone()),
            ..Default::default()
        },
        placements: ScenePlacementsAsset {
            schema_version: SCENE_SCHEMA_VERSION,
            scene_id: map.clone(),
            placements: Vec::new(),
        },
        object_folders: Default::default(),
        portals: ScenePortalsAsset {
            schema_version: SCENE_SCHEMA_VERSION,
            scene_id: map.clone(),
            portals: Vec::new(),
        },
        domain: None, preserved_asset_paths: Default::default(),
        motion: Default::default(),
        boundaries: None,
        boundary_catalog_path: None,
        boundary_catalog_registration_required: false,
        boundaries_dirty: false,
        environment_dirty: false,
        terrain_mesh: canvas.terrain_mesh.clone(),
        terrain_editing_index: canvas.terrain_editing_index.clone(),
        terrain_source_sha256: canvas.terrain_source_sha256.clone(),
        terrain_overwrite_authorized_sha256: canvas.terrain_overwrite_authorized_sha256.clone(),
        heights: canvas.heights.clone(),
        surface: canvas.surface.clone(),
        surface_weights: canvas.surface_weights.clone(),
        surface_indices: canvas.surface_indices.clone(),
        puddle_mask: canvas.puddle_mask.clone(),
        vegetation: canvas.vegetation.clone(),
        vegetation_densities: canvas.vegetation_densities.clone(),
        vegetation_nonzero_layers: canvas.vegetation_nonzero_layers.clone(),
        vegetation_density_stats: canvas.vegetation_density_stats.clone(),
        vegetation_author_densities: canvas.vegetation_author_densities.clone(),
        vegetation_conflicts: canvas.vegetation_conflicts.clone(),
        water: canvas.water.clone(),
        water_masks: canvas.water_masks.clone(),
        water_asset_path: canvas.water_asset_path.clone(),
        terrain_dirty: canvas.terrain_dirty.clone(),
        surface_dirty: canvas.surface_dirty.clone(),
        puddles_dirty: canvas.puddles_dirty.clone(),
        vegetation_dirty_layers: canvas.vegetation_dirty_layers.clone(),
        vegetation_author_dirty_layers: canvas.vegetation_author_dirty_layers.clone(),
        water_dirty_layers: canvas.water_dirty_layers.clone(),
        water_catalog_registration_required: canvas.water_catalog_registration_required.clone(),
        water_registration_source_hash: canvas.water_registration_source_hash.clone(),
        vegetation_registration_source_hash: canvas.vegetation_registration_source_hash.clone(),
    })
}

pub(super) async fn prepare(
    draft: &EditorSceneDraft,
    tools: feathrise_editor_scene_queries::terrain::TerrainTools,
) -> Result<
    (
        Option<SceneManifestAsset>,
        Vec<EditorSceneDraft>,
        Vec<TerrainId>,
    ),
    String,
> {
    if draft.manifest.terrains.is_none() {
        return Ok((None, Vec::new(), Vec::new()));
    }
    let active = draft.terrain_canvas_snapshot();
    let mut sources: Vec<_> = draft
        .terrain_documents
        .values
        .iter()
        .filter(|(id, _)| !draft.terrain_documents.saved.contains(*id))
        .map(|(_, canvas)| canvas.clone())
        .collect();
    if active.identity.is_some() {
        sources.push(Arc::new(active));
    }

    let plan = (tools.plan_save)(draft.manifest.clone(), sources).await?;
    let projections = plan.canvases.iter().map(|canvas| projection(canvas)).collect::<Result<_, _>>()?;
    Ok((Some(plan.owner), projections, plan.saved))
}
