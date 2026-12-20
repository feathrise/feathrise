//! 场景持有源文件和画布事务。地形插件只生成经过完整校验的集合与待写入源。
use super::types::{Mutation, Prepared, TerrainRequest};
use bevy::tasks::{AsyncComputeTaskPool, IoTaskPool};
use feathrise_editor_surface_model::terrain::{NewSource, TerrainTools, TerrainWork};
pub(super) use feathrise_editor_surface_model::terrain::fields::field_value;
use feathrise_scene_content::*;
use std::path::PathBuf;
use std::sync::Arc;

pub(super) async fn prepare_at(
    root: PathBuf,
    owner: SceneManifestAsset,
    objects: Arc<[SceneTerrainObject]>,
    request: TerrainRequest,
    creation: [f32; 8],
    serial: u64,
    tools: TerrainTools,
) -> Result<Prepared, String> {
    let owner_id = owner.id.clone();
    let mutation = match request {
        TerrainRequest::Edit(mutation) => mutation,
        TerrainRequest::Brush(id, input) => {
            let (object, version) = source_version(objects.clone(), id.clone(), serial).await?;
            let edited = crate::authoring::terrain_editing::edit(
                root.clone(), owner_id.clone(), object, input, version,
            ).await?;
            Mutation::Replace(id, Box::new(edited))
        }
        TerrainRequest::Field(id, input) => {
            let (object, version) = source_version(objects.clone(), id.clone(), serial).await?;
            let edited = crate::authoring::terrain_editing::edit_fields(
                root.clone(), owner_id.clone(), object, input, version,
            ).await?;
            Mutation::Replace(id, Box::new(edited))
        }
    };
    let initialize_canvas = matches!(&mutation, Mutation::Add(_));
    let (prepared, source) = (tools.prepare)(TerrainWork {
        root: root.clone(), owner, objects, mutation, creation, serial,
        validate_collision: feathrise_scene::validate_layered_collision_settings,
    }).await?;
    if let Some(source) = source {
        let root = root.clone();
        IoTaskPool::get()
            .spawn(async move {
                match source {
                    NewSource::Voxel(path, bytes) => {
                        let target = crate::authoring::safe_asset_path(&root, &path)?;
                        if target.exists() {
                            return Err("新网格作者路径已经存在，未覆盖原文件".into());
                        }
                        crate::authoring::atomic_write(&target, &bytes)
                    }
                    NewSource::Clipmap(map, id, spec) => {
                        let mut document =
                            SparseHeightDocument::create_for_terrain(&root, map, Some(id), spec)?;
                        document.save_dirty()
                    }
                }
            })
            .await?;
    }
    if initialize_canvas
        && let Some(object) = prepared
            .selected_index
            .and_then(|index| prepared.objects.get(index))
            .cloned()
    {
        let files = AsyncComputeTaskPool::get()
            .spawn(async move {
                crate::authoring::terrain_documents::prepare_sources(&owner_id, &object)
            })
            .await?;
        IoTaskPool::get()
            .spawn(async move {
                let files = files
                    .into_iter()
                    .map(|(path, bytes)| {
                        let target = crate::authoring::safe_asset_path(&root, &path)?;
                        if target.exists() {
                            return Err("新网格画布路径已经存在，未覆盖任何文件".to_string());
                        }
                        Ok((target, bytes))
                    })
                    .collect::<Result<Vec<_>, String>>()?;
                crate::authoring::commit_owned_files(files).map_err(|error| error.to_string())
            })
            .await?;
    }
    Ok(prepared)
}

async fn source_version(
    objects: Arc<[SceneTerrainObject]>,
    id: TerrainId,
    serial: u64,
) -> Result<(SceneTerrainObject, String), String> {
    let object = AsyncComputeTaskPool::get()
        .spawn(async move {
            objects.iter().find(|object| object.id == id).cloned().ok_or("所选网格源已失效")
        })
        .await?;
    let stamp = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_err(|e| e.to_string())?
        .as_millis();
    Ok((object, format!("edit-{stamp:x}-{serial:x}")))
}
