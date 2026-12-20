//! 地形属性写侧。LOD 目的和下标由点击时冻结，后台只修改被提交的条目。
use feathrise_editor_surface_model::terrain::fields::field_value;
use feathrise_scene_content::*;

pub(super) fn set_value(
    object: &mut SceneTerrainObject,
    field: usize,
    value: f32,
    display: bool,
) -> Result<(), String> {
    if !value.is_finite() {
        return Err("网格参数必须是有限数值".into());
    }
    if field < 3 {
        object.transform.translation[field] = value;
    } else if (3..6).contains(&field) {
        let old = field_value(object, field, display).ok_or("网格源尺寸失效")?;
        if value <= 0.0 {
            return Err("网格源尺寸必须大于零".into());
        }
        object.transform.scale[field - 3] *= value / old;
    } else if field == 6 {
        object.transform.yaw_degrees = value.rem_euclid(360.0);
    } else if field == 7 {
        return Err("作者格距属于源数据；整体大小使用尺寸字段调整".into());
    } else {
        let row = (field - 8) / 2;
        let spacing = if field % 2 == 1 {
            if value.fract() != 0.0
                || value < 1.0
                || value > 32768.0
                || !(value as u32).is_power_of_two()
            {
                return Err("LOD倍率必须为1、2、4、8等二次幂".into());
            }
            Some(value as u32)
        } else {
            None
        };
        if let Some(voxel) = &mut object.voxel {
            let lod = if display {
                &mut voxel.display_lods
            } else {
                &mut voxel.collision_lods
            }
            .get_mut(row)
            .ok_or("LOD行已失效")?;
            if let Some(spacing) = spacing {
                lod.spacing_multiplier = spacing;
            } else {
                lod.max_distance_meters = value;
            }
        } else if display {
            let lod = object.terrain.display_lods.as_mut()
                .and_then(|rows| rows.get_mut(row))
                .ok_or("显示LOD行已失效")?;
            if let Some(spacing) = spacing {
                lod.spacing_multiplier = spacing;
            } else if lod.outer_half_extent_meters.is_some() {
                lod.outer_half_extent_meters = Some(value);
            } else {
                return Err("末显示层固定覆盖此网格边界".into());
            }
        } else {
            let lod = object
                .terrain
                .collision_lods
                .get_mut(row)
                .ok_or("碰撞LOD行已失效")?;
            if let Some(spacing) = spacing {
                lod.spacing_multiplier = spacing;
            } else {
                lod.max_distance_meters = value;
            }
        }
    }
    object.transform.validate()
}

pub(super) fn change_lods(object: &mut SceneTerrainObject, display: bool, remove: Option<usize>) -> Result<(), String> {
    if let Some(voxel) = &mut object.voxel {
        let lods = if display {
            &mut voxel.display_lods
        } else {
            &mut voxel.collision_lods
        };
        change_distance_lods(lods, remove)
    } else if object.terrain.kind == SceneTerrainKind::SparseClipmap && display {
        let lods = object.terrain.display_lods.as_mut()
            .ok_or("Clipmap网格缺少显式显示LOD配置")?;
        if remove.is_none() {
            let previous = lods
                .iter()
                .rev()
                .find_map(|lod| lod.outer_half_extent_meters)
                .unwrap_or(16.0);
            let last = lods.last_mut().ok_or("显示LOD为空")?;
            last.outer_half_extent_meters = Some(previous * 2.0);
            let multiplier = last.spacing_multiplier;
            lods.push(SceneTerrainDisplayLod {
                outer_half_extent_meters: None,
                spacing_multiplier: multiplier,
            });
        } else {
            if lods.len() <= 1 { return Err("显示LOD至少保留一层".into()); }
            let index = remove.unwrap();
            if index >= lods.len() { return Err("所选显示LOD已失效".into()); }
            lods.remove(index); // 首层、中间和末层都按提交时真实下标删除，不重排其余作者参数。
            lods.last_mut().unwrap().outer_half_extent_meters = None; // 删尾后新末层仍完整覆盖网格边界。
        }
        Ok(())
    } else if object.terrain.kind == SceneTerrainKind::SparseClipmap {
        change_distance_lods(&mut object.terrain.collision_lods, remove)
    } else {
        Err("该网格表示不使用原生分层LOD列表".into())
    }
}
fn change_distance_lods(lods: &mut Vec<SceneCollisionLod>, remove: Option<usize>) -> Result<(), String> {
    if remove.is_none() {
        let last = lods.last().ok_or("LOD列表为空")?;
        lods.push(SceneCollisionLod {
            max_distance_meters: last.max_distance_meters * 2.0,
            spacing_multiplier: last.spacing_multiplier,
        });
    } else {
        if lods.len() <= 1 { return Err("LOD至少保留一层".into()); }
        let index = remove.unwrap();
        if index >= lods.len() { return Err("所选LOD已失效".into()); }
        lods.remove(index); // 显示和碰撞使用独立列表；只删除本次冻结的用途和条目。
    }
    Ok(())
}
