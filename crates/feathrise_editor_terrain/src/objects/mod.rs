//! 地形集合编辑和拼接。规约、源初始化与全量校验只在单飞计算任务中执行。
mod fields;
mod stitches;
mod types;

pub(super) use types::NewSource;

use bevy::tasks::{AsyncComputeTaskPool, Task};
use feathrise_editor_scene_model::terrain::{Mutation, Prepared, creation};
use feathrise_scene_content::*;
use fields::{change_lods, set_value};
use std::sync::Arc;

pub(super) fn prepare(
    root: std::path::PathBuf,
    owner: SceneManifestAsset,
    objects: Arc<[SceneTerrainObject]>,
    mutation: Mutation,
    creation: [f32; 8],
    serial: u64,
) -> Task<Result<(Prepared, Option<NewSource>), String>> {
    AsyncComputeTaskPool::get().spawn(async move {
        let stitching = matches!(&mutation, Mutation::StitchNearest(..) | Mutation::Unstitch(_));
        let mut records = if let Mutation::StitchNearest(id, blocked) = &mutation {
            stitches::prepare(root, owner.id.clone(), &objects, id, blocked, serial).await?
        } else {
            objects.to_vec()
        };
        let mut source = None;
        let selected = match mutation {
            Mutation::StitchNearest(id,_) => Some(id),
            Mutation::Unstitch(id) => {stitches::remove(&mut records,&id);Some(id)},
            Mutation::LodPolicy(id, policy) => {
                if let Some(policy) = policy { policy.validate()?; }
                records.iter_mut().find(|object| object.id == id)
                    .ok_or("网格已失效")?.mesh_lod = policy;
                Some(id)
            }
            Mutation::Rename(id, name) => {
                let name = name.trim();
                if name.is_empty()
                    || name.chars().count() > 128
                    || name.chars().any(char::is_control)
                {
                    return Err("网格名称须为1至128个可显示字符".into());
                }
                records
                    .iter_mut()
                    .find(|object| object.id == id)
                    .ok_or("网格已失效")?
                    .display_name = name.to_owned();
                Some(id)
            }
            Mutation::Enabled(id, value) => {
                records
                    .iter_mut()
                    .find(|object| object.id == id)
                    .ok_or("网格已失效")?
                    .enabled = value;
                Some(id)
            }
            Mutation::Replace(id, edited) => {
                *records
                    .iter_mut()
                    .find(|object| object.id == id)
                    .ok_or("网格已失效")? = *edited;
                Some(id)
            }
            Mutation::Transform(id, pose) => {
                let object = records
                    .iter_mut()
                    .find(|object| object.id == id)
                    .ok_or("所选网格已失效")?;
                pose.validate()?;
                object.transform = pose;
                Some(id)
            }
            Mutation::Add(kind) => {
                let stamp = std::time::SystemTime::now()
                    .duration_since(std::time::UNIX_EPOCH)
                    .map_err(|e| e.to_string())?
                    .as_millis();
                let id = TerrainId::parse(format!("terrain-{stamp:x}-{serial:x}"))?;
                let mut object = new_object(&owner.id, id.clone(), kind, creation)?;
                let folder = object.private_folder(&owner.id);
                source = Some(match kind {

                    SceneTerrainKind::SparseClipmap => {
                        let spec = SparseHeightSpec::new(
                            object.world_min,
                            object.world_max,
                            creation[7],
                            object.terrain.base_height,
                            object.terrain.height_scale,
                        )?;
                        object.terrain.resolution = spec.cells.map(|v| v as u32 + 1);
                        object.terrain.collision_lods =
                            default_collision_lods_for_resolution(object.terrain.resolution);
                        object.terrain.display_lods =
                            Some(default_display_lods_for_spec(&spec)?);
                        NewSource::Clipmap(owner.id.clone(), id.clone(), spec)
                    }
                    SceneTerrainKind::Voxel => {
                        let descriptor =
                            object.voxel.as_ref().ok_or("体素初始化缺少作者配置")?;
                        let data = SceneVoxelTerrainSource {
                            schema_version: feathrise_scene_content::SCENE_SCHEMA_VERSION,
                            scene_id: owner.id.clone(),
                            terrain_id: id.clone(),
                            cell_size_meters: descriptor.cell_size_meters,
                            min: descriptor.min,
                            max: descriptor.max,
                            blocks: Default::default(),
                            surface_fields_path: None,
                        };
                        data.validate()?;
                        let path = format!("{folder}/source.scene_voxel_source.json");
                        let bytes = authoring_transaction::encode_json_bytes(std::path::Path::new(&path), &data)?;
                        NewSource::Voxel(path, bytes)
                    }
                    _ => return Err("添加操作只接受高度地形或体素地形".into()),
                });
                records.push(object);
                Some(id)
            }
            Mutation::Remove(id) => {
                records.retain(|object| object.id != id);
                None
            }
            Mutation::Value(id, field, value, display) => {
                let object = records
                    .iter_mut()
                    .find(|object| object.id == id)
                    .ok_or("所选网格已失效")?;
                set_value(object, field, value, display)?;
                Some(id)
            }
            Mutation::AddLod(id, display) => {
                let object = records
                    .iter_mut()
                    .find(|object| object.id == id)
                    .ok_or("所选网格已失效")?;
                change_lods(object, display, None)?;
                Some(id)
            }
            Mutation::RemoveLod(id, display, index) => {
                let object = records
                    .iter_mut()
                    .find(|object| object.id == id)
                    .ok_or("所选网格已失效")?;
                change_lods(object, display, Some(index))?;
                Some(id)
            }
        };
        let records: Arc<[SceneTerrainObject]> = records.into();
        let changed =
            owner.terrains.as_deref() != Some(records.as_ref()) || !owner.terrain.is_empty();
        let stitch_bytes=if stitching {
            owner.terrains.iter().flat_map(|o|o.iter()).chain(records.iter()).flat_map(|o|o.clipmap_stitches.iter())
                .map(|s|std::mem::size_of::<ClipmapStitch>()+s.profile.samples.len()*4+s.id.len()+s.source_path.len()+s.peer_source_path.len()).sum()
        }else{0};
        let mut candidate = owner;
        candidate.terrain = SceneTerrainDescriptor::empty();
        candidate.terrains = Some(records.clone());
        validate_terrain_objects(&candidate)?;
        for object in records
            .iter()
            .filter(|object| object.terrain.kind == SceneTerrainKind::SparseClipmap)
        {
            let projected = object.source_manifest(&candidate);
            let spec = SparseHeightSpec::from_resolution(
                object.world_min,
                object.world_max,
                object.terrain.resolution,
                object.terrain.base_height,
                object.terrain.height_scale,
            )?;
            if let Some(lods) = &projected.terrain.display_lods {
                compile_display_lod_plan(&spec, lods)?;
            }
            feathrise_scene_terrain::layered::validate_layered_collision_settings(
                &spec,
                &projected.terrain.collision_lods,
            )?;
        }
        let selected_index = selected
            .as_ref()
            .and_then(|id| records.iter().position(|object| &object.id == id));
        Ok::<_, String>((
            Prepared {
                stitch_bytes,
                changed,
                objects: records,
                selected,
                selected_index,
            },
            source,
        ))
    })
}

fn new_object(
    map: &SceneId,
    id: TerrainId,
    kind: SceneTerrainKind,
    values: [f32; 8],
) -> Result<SceneTerrainObject, String> {
    let creation::CreationSpec { min, max, resolution } = creation::validate(kind, &values)?;
    let folder = format!("scenes/{map}/terrains/{}", id.as_str());
    let voxel = (kind == SceneTerrainKind::Voxel).then(|| SceneVoxelTerrainDescriptor {
        cell_size_meters: values[7],
        min: [min[0], -values[4], min[1]],
        max: [max[0], 0.0, max[1]],
        source_path: format!("{folder}/source.scene_voxel_source.json"),
        display_lods: default_collision_lods(),
        collision_lods: default_collision_lods(),
    });
    Ok(SceneTerrainObject {clipmap_stitches: Default::default(),
        id,
        display_name: match kind {
            SceneTerrainKind::Gltf => "GLB网格",
            SceneTerrainKind::SparseClipmap => "高度地形",
            _ => "体素地形",
        }
        .into(),
        enabled: true,
        mesh_lod: None, // 新网格默认继承全局策略，旧TerrainId和私有作者路径保持兼容。
        transform: TerrainObjectTransform {
            translation: values[..3].try_into().unwrap(),
            yaw_degrees: values[6],
            ..Default::default()
        },
        world_min: min,
        world_max: max,
        terrain: SceneTerrainDescriptor {resolved_stitches: Default::default(),
            kind,
            glb_path: String::new(),
            height_path: (kind == SceneTerrainKind::SparseClipmap)
                .then(|| format!("{folder}/height_tiles.scene_height_manifest.json")),
            resolution,
            base_height: -values[4] * 0.5,
            height_scale: values[4],
            ..SceneTerrainDescriptor::empty()
        },
        voxel,
        surface_path: Some(format!("{folder}/{SCENE_SURFACE_FILE_NAME}")),
        vegetation_path: Some(format!("{folder}/{SCENE_VEGETATION_FILE_NAME}")),
        water_path: Some(format!("{folder}/{SCENE_WATER_FILE_NAME}")),
        puddles: None,
    })
}
