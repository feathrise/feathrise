//! 地形属性和 LOD 表的字段索引。界面显示与后台尺寸换算读取同一字段。
use feathrise_scene_content::{SceneTerrainKind, SceneTerrainObject};

pub fn field_value(object: &SceneTerrainObject, field: usize, display: bool) -> Option<f32> {
    if field < 3 {
        return Some(object.transform.translation[field]);
    }
    if (3..6).contains(&field) {
        let extent = match field {
            3 => object.world_max[0] - object.world_min[0],
            4 => object
                .voxel
                .as_ref()
                .map_or(object.terrain.height_scale, |v| v.max[1] - v.min[1]),
            _ => object.world_max[1] - object.world_min[1],
        };
        return Some(extent * object.transform.scale[field - 3]);
    }
    if field == 6 {
        return Some(object.transform.yaw_degrees);
    }
    if field == 7 && object.terrain.kind == SceneTerrainKind::Gltf {
        return None;
    }
    if field == 7 {
        return Some(object.voxel.as_ref().map_or(
            (object.world_max[0] - object.world_min[0]) / (object.terrain.resolution[0] - 1) as f32,
            |v| v.cell_size_meters,
        ));
    }
    let row = (field - 8) / 2;
    if let Some(voxel) = &object.voxel {
        let lod = if display {
            &voxel.display_lods
        } else {
            &voxel.collision_lods
        }
        .get(row)?;
        return Some(if field % 2 == 0 {
            lod.max_distance_meters
        } else {
            lod.spacing_multiplier as f32
        });
    }
    if object.terrain.kind != SceneTerrainKind::SparseClipmap {
        return None;
    }
    if display {
        let lod = object.terrain.display_lods.as_ref()?.get(row)?;
        if field % 2 == 0 {
            lod.outer_half_extent_meters
        } else {
            Some(lod.spacing_multiplier as f32)
        }
    } else {
        let lod = object.terrain.collision_lods.get(row)?;
        Some(if field % 2 == 0 {
            lod.max_distance_meters
        } else {
            lod.spacing_multiplier as f32
        })
    }
}
