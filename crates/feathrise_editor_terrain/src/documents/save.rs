//! 仅在后台归并活动和停放的脏画布并整体验证地形集合，保留已删除对象的可撤销数据。
use bevy::tasks::{AsyncComputeTaskPool, Task};
use feathrise_editor_scene_model::terrain::{TerrainCanvas, TerrainSavePlan};
use feathrise_scene_content::*;
use std::sync::Arc;

pub(crate) fn prepare(
    mut owner: SceneManifestAsset,
    sources: Vec<Arc<TerrainCanvas>>,
) -> Task<Result<TerrainSavePlan, String>> {
    AsyncComputeTaskPool::get()
        .spawn(async move {
            let mut records = owner.terrain_objects_for_edit().to_vec();
            let mut projections = Vec::new();
            let mut saved = Vec::new();
            for canvas in sources {
                let Some(identity) = &canvas.identity else {
                    continue;
                };
                let Some(object) = records
                    .iter_mut()
                    .find(|object| object.id == identity.definition.id)
                else {
                    // 删除只改变容器引用。仍保存脏作者文件，保证本会话撤销删除能恢复完整涂绘。
                    if canvas.dirty() {
                        saved.push(identity.definition.id.clone());
                        projections.push(canvas);
                    }
                    continue;
                };
                object.puddles = identity.manifest.puddles.clone();
                if canvas.dirty() {
                    if canvas.surface.is_some() {
                        object.surface_path =
                            Some(format!("{}/{}", identity.folder, SCENE_SURFACE_FILE_NAME));
                    }
                    if canvas.vegetation.is_some() {
                        object.vegetation_path =
                            Some(format!("{}/{}", identity.folder, SCENE_VEGETATION_FILE_NAME));
                    }
                    if canvas.water.is_some() {
                        object.water_path = Some(canvas.water_asset_path.clone());
                    }
                    saved.push(object.id.clone());
                    projections.push(canvas);
                }
            }
            owner.terrains = Some(records.into());
            validate_terrain_objects(&owner)?;
            Ok(TerrainSavePlan { owner, canvases: projections, saved })
        })
}
