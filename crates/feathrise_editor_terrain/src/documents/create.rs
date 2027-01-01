//! 按正式场景默认值创建单个地形独享的空白地表、植被和水域。
use feathrise_editor_assets::ktx2::encode_surface_maps;
use feathrise_editor_scene_model::io::{creation_input::new_scene_surface_asset, vegetation_defaults::empty_vegetation_authoring, water_defaults::default_water_asset};
use feathrise_scene_content::*;

/// 对象初始化只建立零贡献画布；任何源都不覆盖，结构候选尚未采用时文件不影响活动场景。
pub(crate) fn prepare_sources(
    map: &SceneId,
    object: &SceneTerrainObject,
) -> Result<Vec<(String, Vec<u8>)>, String> {
    let folder = object.private_folder(map);
    let surface = new_scene_surface_asset(map, &folder);
    let texels = surface.resolution[0] as usize * surface.resolution[1] as usize;
    let indices = vec![0; texels * 16];
    let weights = vec![0; texels * 4];
    let (index_texture, weight_texture) =
        encode_surface_maps(&indices, &weights, surface.resolution, 0)?;
    let vegetation = SceneVegetationAsset {
        schema_version: SCENE_SCHEMA_VERSION,
        scene_id: map.clone(),
        layers: Vec::new(),
        authoring: Some(empty_vegetation_authoring()),
    };
    let water = default_water_asset(map);
    Ok(vec![
        (surface.index_source_path.clone(), indices),
        (surface.weight_source_path.clone(), weights),
        (surface.index_texture_path.clone(), index_texture),
        (surface.weight_texture_path.clone(), weight_texture),
        (
            format!("{folder}/{SCENE_SURFACE_FILE_NAME}"),
            authoring_transaction::encode_json_bytes(std::path::Path::new(SCENE_SURFACE_FILE_NAME), &surface)?,
        ),
        (
            format!("{folder}/{SCENE_VEGETATION_FILE_NAME}"),
            authoring_transaction::encode_json_bytes(std::path::Path::new(SCENE_VEGETATION_FILE_NAME), &vegetation)?,
        ),
        (
            format!("{folder}/{SCENE_WATER_FILE_NAME}"),
            authoring_transaction::encode_json_bytes(std::path::Path::new(SCENE_WATER_FILE_NAME), &water)?,
        ),
    ])
}
