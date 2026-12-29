//! 先冻结一次来源版本，再在同一任务中完成雕刻、集合校验和新画布初始化。
use super::objects::NewSource;
use bevy::tasks::{AsyncComputeTaskPool, IoTaskPool, Task};
use feathrise_editor_assets::files::{atomic_write, safe_asset_path};
use feathrise_editor_scene_model::terrain::{Mutation, Prepared};
use feathrise_editor_scene_queries::terrain::TerrainRequest;
use feathrise_scene_content::*;
use feathrise_scene_save::{SparseHeightSave as _, authoring_transaction::commit_owned_files};
use std::path::PathBuf;
use std::sync::Arc;

pub(super) fn prepare(
    root: PathBuf,
    owner: SceneManifestAsset,
    objects: Arc<[SceneTerrainObject]>,
    request: TerrainRequest,
    creation: [f32; 8],
    serial: u64,
) -> Task<Result<Prepared, String>> {
    IoTaskPool::get().spawn(async move {
        let owner_id = owner.id.clone();
        let mutation = match request {
            TerrainRequest::Edit(mutation) => mutation,
            TerrainRequest::Brush(id, input, edit_voxel) => {
                let (object, version) = source_version(objects.clone(), id.clone(), serial).await?;
                let edited = super::sculpt::edit(
                    root.clone(), owner_id.clone(), object, input, version, edit_voxel,
                ).await?;
                Mutation::Replace(id, Box::new(edited))
            }
            TerrainRequest::Field(id, input, edit_fields) => {
                let (object, version) = source_version(objects.clone(), id.clone(), serial).await?;
                let edited = edit_fields(
                    root.clone(), owner_id.clone(), object, input, version,
                ).await?;
                Mutation::Replace(id, Box::new(edited))
            }
        };
        let initialize_canvas = matches!(&mutation, Mutation::Add(_));
        let (prepared, source) = super::objects::prepare(
            root.clone(), owner, objects, mutation, creation, serial,
        ).await?;
        if let Some(source) = source {
            let root = root.clone();
            IoTaskPool::get()
                .spawn(async move {
                    match source {
                        NewSource::Voxel(path, bytes) => {
                            let target = safe_asset_path(&root, &path)?;
                            if target.exists() {
                                return Err("新网格作者路径已经存在，未覆盖原文件".into());
                            }
                            atomic_write(&target, &bytes)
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
                    super::documents::prepare_sources(&owner_id, &object)
                })
                .await?;
            IoTaskPool::get()
                .spawn(async move {
                    let files = files
                        .into_iter()
                        .map(|(path, bytes)| {
                            let target = safe_asset_path(&root, &path)?;
                            if target.exists() {
                                return Err("新网格画布路径已经存在，未覆盖任何文件".to_string());
                            }
                            Ok((target, bytes))
                        })
                        .collect::<Result<Vec<_>, String>>()?;
                    commit_owned_files(files).map_err(|error| error.to_string())
                })
                .await?;
        }
        Ok(prepared)
    })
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
