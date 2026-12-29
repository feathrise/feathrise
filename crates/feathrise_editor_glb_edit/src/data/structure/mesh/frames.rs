//! 按建模手势提供的真实局部线性变换处理方向和形态偏移，不能从平面三角形猜测变换。

use bevy::prelude::{Mat3, Vec3, Vec4};
use std::sync::atomic::AtomicBool;

pub(super) struct MorphFrames {
    pub position: Option<(usize, Vec<Vec3>)>,
    pub normal: Option<(usize, Vec<Vec3>)>,
    pub tangent: Option<(usize, Vec<Vec3>)>,
}

/// 形态差值和基础方向使用同一缩放系数，使任意形态权重下的方向仍等于原方向经过线性变换后的结果。
pub(super) fn transform_frames(
    matrix: Mat3,
    affected: &[u32],
    normals: &mut Option<Vec<Vec3>>,
    tangents: &mut Option<Vec<Vec4>>,
    targets: &mut [MorphFrames],
    cancel: Option<&AtomicBool>,
) -> Result<(), String> {
    super::accessor::check_cancel(cancel)?;
    if matrix == Mat3::IDENTITY || affected.is_empty() {
        return Ok(());
    }
    let inverse = matrix.inverse();
    if !inverse.is_finite() {
        return Err("网格线性变换不可逆，无法安全更新方向".into());
    }
    let normal_matrix = inverse.transpose();
    for (index, &vertex) in affected.iter().enumerate() {
        if index % 1024 == 0 { super::accessor::check_cancel(cancel)?; }
        let vertex = vertex as usize;
        let normal = normals.as_ref().map(|values| values[vertex]);
        let tangent = tangents.as_ref().map(|values| values[vertex]);
        let transformed_normal = normal.map(|value| direction(normal_matrix, value)).transpose()?;
        let transformed_tangent = tangent.map(|value| direction(matrix, value.truncate())).transpose()?;
        for (target_index, target) in targets.iter_mut().enumerate() {
            if target_index % 1024 == 0 { super::accessor::check_cancel(cancel)?; }
            if let Some((_, values)) = &mut target.position {
                values[vertex] = checked_vector(matrix * values[vertex])?;
            }
            if let Some((_, values)) = &mut target.normal {
                let (_, scale) = transformed_normal.ok_or("形态法线缺少基础法线")?;
                values[vertex] = checked_vector(normal_matrix * values[vertex] * scale)?;
            }
            if let Some((_, values)) = &mut target.tangent {
                let (_, scale) = transformed_tangent.ok_or("形态切线缺少基础切线")?;
                values[vertex] = checked_vector(matrix * values[vertex] * scale)?;
            }
        }
        if let (Some(values), Some((value, _))) = (normals.as_mut(), transformed_normal) {
            values[vertex] = value;
        }
        if let (Some(values), Some((value, _))) = (tangents.as_mut(), transformed_tangent) {
            let handedness = tangent.expect("切线来源与结果同时存在").w;
            if !handedness.is_finite() {
                return Err("网格切线手性无效".into());
            }
            values[vertex] = value.extend(if matrix.determinant() < 0.0 { -handedness } else { handedness });
        }
    }
    Ok(())
}

fn direction(matrix: Mat3, value: Vec3) -> Result<(Vec3, f32), String> {
    let value = checked_vector(matrix * value)?;
    let length = value.length();
    if !length.is_finite() || length == 0.0 {
        return Err("变换后的网格方向无效".into());
    }
    let scale = 1.0 / length;
    Ok((checked_vector(value * scale)?, scale))
}

fn checked_vector(value: Vec3) -> Result<Vec3, String> {
    value.is_finite().then_some(value).ok_or_else(|| "变换后的网格属性超出浮点范围".into())
}

/// 仅当各顶点的浮点位移完全相等时，旧接口才可证明平移不改变方向与形态差值。
pub(super) fn same_translation(source: &[Vec3], positions: &[Vec3]) -> bool {
    let Some((first, next)) = source.first().zip(positions.first()) else { return true; };
    let displacement = first.to_array().into_iter().zip(next.to_array())
        .map(|(a, b)| b as f64 - a as f64).collect::<Vec<_>>();
    source.iter().zip(positions).all(|(from, to)| {
        from.to_array().into_iter().zip(to.to_array()).enumerate()
            .all(|(i, (a, b))| b as f64 - a as f64 == displacement[i])
    })
}
