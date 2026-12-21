//! 私有画布与作者源在IO池读取，几何派生在CPU池完成；失败不交换正在编辑的对象。
use feathrise_editor_assets::files::{safe_asset_path, safe_scene_private_asset_path, workspace_asset_root};
use feathrise_editor_scene_model::{io::load::read_exact_bytes, terrain::{TerrainCanvas, TerrainDocumentIdentity}};
use feathrise_scene_content::*;
use std::{path::Path, sync::Arc};

fn json<T: serde::de::DeserializeOwned>(
    root: &Path,
    path: Option<&str>,
) -> Result<Option<T>, String> {
    let Some(path) = path else {
        return Ok(None);
    };
    let target = safe_asset_path(root, path)?;
    use std::io::Read;
    let mut bytes = Vec::new();
    std::fs::File::open(&target)
        .map_err(|e| format!("读取地形文档{path}失败：{e}"))?
        .take(16 * 1024 * 1024 + 1)
        .read_to_end(&mut bytes)
        .map_err(|e| e.to_string())?;
    if bytes.len() > 16 * 1024 * 1024 {
        return Err("地形文档超过16MiB读取预算".into());
    }
    serde_json::from_slice(&bytes)
        .map(Some)
        .map_err(|e| format!("地形文档{path}格式无效：{e}"))
}
pub(crate) fn load(
    mut identity: TerrainDocumentIdentity,
    cached: Option<Arc<TerrainCanvas>>,
    geometry_only: bool,
    saved: bool,
) -> Result<TerrainCanvas, String> {
    let object = identity.definition.clone();
    let root = workspace_asset_root();
    let mut canvas = if let Some(cached) = cached {
        Arc::try_unwrap(cached).unwrap_or_else(|shared| (*shared).clone())
    } else {
        TerrainCanvas::default()
    };
    let fresh = canvas.identity.is_none();
    if let Some(previous) = &canvas.identity {
        identity.manifest.puddles = previous.manifest.puddles.clone();
    }
    if saved {
        canvas.clear_dirty();
    }
    if (fresh || canvas.vegetation_only) && !geometry_only {
        canvas.surface = json(&root, object.surface_path.as_deref())?;
        if !canvas.vegetation_only { read_vegetation(&root, &identity, &mut canvas)?; }
        canvas.water = json(&root, object.water_path.as_deref())?;
        canvas.water_asset_path = object
            .water_path
            .clone()
            .unwrap_or_else(|| format!("{}/{}", identity.folder, SCENE_WATER_FILE_NAME));
        canvas.validate_paths(&root, &identity.folder)?; // 同SceneId仍不得借用另一地形的像素源。
        if let Some(surface) = &canvas.surface {
            if surface.scene_id != identity.manifest.id
                || surface.schema_version != SCENE_SURFACE_SCHEMA_VERSION
            {
                return Err("地形地表文档的场景或版本不匹配".into());
            }
            let texels = surface.resolution[0] as usize * surface.resolution[1] as usize;
            if texels > 4096 * 4096 {
                return Err("地形地表画布超出4096边长预算".into());
            }
            canvas.surface_weights = Some(Arc::new(read_exact_bytes(
                &safe_asset_path(&root, &surface.weight_source_path)?,
                texels * 4,
                "地表权重",
            )?));
            canvas.surface_indices = Some(Arc::new(read_exact_bytes(
                &safe_asset_path(&root, &surface.index_source_path)?,
                texels * 16,
                "地表索引",
            )?));
        }
        if let Some(water) = &canvas.water {
            water.validate(&identity.manifest.id)?;
            for layer in &water.layers {
                let pixels = read_exact_bytes(
                    &safe_asset_path(&root, &layer.mask_source_path)?,
                    layer.resolution[0] as usize * layer.resolution[1] as usize,
                    "水域覆盖",
                )?;
                canvas
                    .water_masks
                    .insert(layer.id.clone(), Arc::new(pixels));
            }
        }
        if let Some(puddles) = &identity.manifest.puddles {
            puddles.validate()?;
            safe_scene_private_asset_path(
                &root,
                &identity.folder,
                &puddles.texture_path,
            )?;
            canvas.puddle_mask = Some(Arc::new(read_exact_bytes(
                &safe_scene_private_asset_path(
                    &root,
                    &identity.folder,
                    &puddles.source_path,
                )?,
                puddles.resolution[0] as usize * puddles.resolution[1] as usize,
                "积水潜力",
            )?));
        }
        canvas.water_asset_path = object
            .water_path
            .clone()
            .unwrap_or_else(|| format!("{}/{}", identity.folder, SCENE_WATER_FILE_NAME));
    }
    // 换源只更新几何，已有未保存画布保留；加载对象不会把旧磁盘像素覆盖到当前作者版本。
    let changed = saved || canvas.vegetation_only
        || canvas.identity.as_ref().is_none_or(|old| {
            old.definition.terrain != object.terrain || old.definition.voxel != object.voxel
        });
    if changed {
        canvas.terrain_mesh = None;
        canvas.terrain_editing_index = None;
        canvas.heights = None;
        canvas.terrain_source_sha256 = None;
    }
    canvas.identity = Some(identity);
    canvas.vegetation_only = false;
    Ok(canvas)
}

/// 跨网格笔划只冻结植被。首次完整载入时沿用已编辑的密度，不读旧像素覆盖新笔划。
pub(crate) fn load_vegetation(
    identity: TerrainDocumentIdentity,
    cached: Option<Arc<TerrainCanvas>>,
    saved: bool,
) -> Result<TerrainCanvas, String> {
    let mut canvas = cached
        .map(Arc::unwrap_or_clone)
        .unwrap_or_else(|| TerrainCanvas { vegetation_only: true, ..Default::default() });
    if saved {
        canvas.clear_dirty();
    }
    if canvas.identity.is_none() {
        let root = workspace_asset_root();
        read_vegetation(&root, &identity, &mut canvas)?;
        canvas.validate_paths(&root, &identity.folder)?;
    }
    canvas.identity = Some(identity);
    Ok(canvas)
}

/// 所选网格和跨网格冷目标共用同一份目录检查、作者层校验与密度读取。
fn read_vegetation(
    root: &Path,
    identity: &TerrainDocumentIdentity,
    canvas: &mut TerrainCanvas,
) -> Result<(), String> {
    canvas.vegetation = json(root, identity.definition.vegetation_path.as_deref())?;
    let Some(vegetation) = &canvas.vegetation else { return Ok(()); };
    if vegetation.scene_id != identity.manifest.id || vegetation.schema_version != SCENE_SCHEMA_VERSION {
        return Err("地形植被文档身份不匹配".into());
    }
    if let Some(authoring) = &vegetation.authoring {
        authoring.validate(&vegetation.layers)?;
    }
    for layer in &vegetation.layers {
        let path = safe_scene_private_asset_path(root, &identity.folder, &layer.density_source_path)?;
        let pixels = read_exact_bytes(&path, layer.resolution[0] as usize * layer.resolution[1] as usize, "植被密度")?;
        if canvas.vegetation_only && pixels.iter().any(|v| *v != 0) {
            canvas.vegetation_nonzero_layers.insert(layer.id.clone());
        }
        canvas.vegetation_densities.insert(layer.id.clone(), Arc::new(pixels));
    }
    if let Some(authoring) = &vegetation.authoring {
        for layer in &authoring.layers {
            let path = safe_scene_private_asset_path(root, &identity.folder, &layer.density_source_path)?;
            let pixels = read_exact_bytes(&path, layer.resolution[0] as usize * layer.resolution[1] as usize, "植被作者密度")?;
            canvas.vegetation_author_densities.insert(layer.id.clone(), Arc::new(pixels));
        }
    }
    Ok(())
}
