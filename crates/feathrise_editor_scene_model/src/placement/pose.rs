//! 摆放记录的源局部与世界姿态边界；三维地形保留父级非等比缩放形成的完整仿射组合。

use bevy::prelude::*;
use feathrise_scene_content::{ScenePlacementRecord, TerrainObjectTransform};

// 公开旧 SDK 仍按原 Y 轴合同编译，匹配的 SDK 通过同名固有方法接管完整四元数。
#[allow(dead_code)]
trait LegacyPlacementRotation {
    const SUPPORTS_FULL_ROTATION: bool = false;
    fn rotation(&self) -> Quat;
    fn set_rotation(&mut self, rotation: Quat) -> Result<(), String>;
}

impl LegacyPlacementRotation for ScenePlacementRecord {
    fn rotation(&self) -> Quat {
        Quat::from_rotation_y(self.yaw_degrees.to_radians())
    }

    fn set_rotation(&mut self, rotation: Quat) -> Result<(), String> {
        if !rotation.is_finite() || rotation.length_squared() <= f32::EPSILON {
            return Err("旋转必须为有效四元数".into());
        }
        let rotation = rotation.normalize();
        if !(rotation * Vec3::Y).abs_diff_eq(Vec3::Y, BASIS_TOLERANCE) {
            return Err("当前 SDK 的普通摆放只支持绕 Y 轴旋转".into());
        }
        let forward = rotation * Vec3::Z;
        self.yaw_degrees = forward.x.atan2(forward.z).to_degrees().rem_euclid(360.0);
        Ok(())
    }
}

pub const fn placement_supports_full_rotation() -> bool {
    ScenePlacementRecord::SUPPORTS_FULL_ROTATION
}

pub fn placement_rotation(record: &ScenePlacementRecord) -> Quat {
    record.rotation()
}

pub fn set_placement_rotation(
    record: &mut ScenePlacementRecord,
    rotation: Quat,
) -> Result<(), String> {
    record.set_rotation(rotation)
}

pub fn placement_rotation_degrees(record: &ScenePlacementRecord) -> [f32; 3] {
    let rotation = placement_rotation(record);
    if rotation.x == 0.0 && rotation.z == 0.0 {
        return [0.0, record.yaw_degrees, 0.0];
    }
    let (x, y, z) = rotation.to_euler(EulerRot::XYZ);
    [x.to_degrees(), y.to_degrees(), z.to_degrees()]
}

/// 自动体积的记录、接缝与驻留根由专用雕刻/拓扑链共同拥有，普通选择、变换和批删不得接管。
/// 两个标志独立检查以失败关闭；普通外部GLB三维地形仍沿用完整源坐标编辑能力。
pub fn is_automatic_volume(record: &feathrise_scene_content::ScenePlacementRecord) -> bool {
    record
        .terrain_patch
        .as_ref()
        .is_some_and(|patch| patch.sculpted_volume || patch.streamed_volume)
}

// 只容忍f32矩阵乘法和求逆的舍入残差；按单位基向量比较，不能因世界坐标很大而放宽倾斜/剪切。
const BASIS_TOLERANCE: f32 = 32.0 * f32::EPSILON;

/// 将所属地形的源局部记录转为完整世界矩阵；不能先拆TRS，否则会丢失合法父子组合的剪切。
pub fn source_to_world(
    pose: TerrainObjectTransform,
    source: TerrainObjectTransform,
) -> Result<Mat4, String> {
    let local = checked_pose(pose, "三维地形源局部姿态")?;
    if pose.pitch_degrees != 0.0 || pose.roll_degrees != 0.0 {
        return Err("三维地形记录只支持绕Y轴旋转，不能携带俯仰或翻滚".into());
    }
    let source = checked_pose(source, "三维地形所属源姿态")?;
    let world = source * local;
    checked_matrix(world, "三维地形世界姿态")?;
    Ok(world)
}

/// 确认时转入真实目标地形的源局部空间，仅接受可由现有yaw及正缩放格式重建的结果。
pub fn world_to_source(
    world: Mat4,
    target: TerrainObjectTransform,
) -> Result<TerrainObjectTransform, String> {
    checked_matrix(world, "三维地形世界姿态")?;
    let target = checked_pose(target, "三维地形目标源姿态")?;
    let local = target.inverse() * world;
    checked_matrix(local, "三维地形目标局部姿态")?;

    let axes = [
        local.x_axis.truncate(),
        local.y_axis.truncate(),
        local.z_axis.truncate(),
    ];
    let scale = Vec3::new(axes[0].length(), axes[1].length(), axes[2].length());
    if !scale.is_finite() || scale.cmple(Vec3::ZERO).any() {
        return Err("三维地形目标局部缩放必须有限且大于零".into());
    }
    let basis = [axes[0] / scale.x, axes[1] / scale.y, axes[2] / scale.z];
    if basis[0].dot(basis[1]).abs() > BASIS_TOLERANCE
        || basis[0].dot(basis[2]).abs() > BASIS_TOLERANCE
        || basis[1].dot(basis[2]).abs() > BASIS_TOLERANCE
    {
        return Err("三维地形在目标源局部空间产生剪切，现有姿态格式无法准确保存".into());
    }
    // yaw正缩放的本地Y轴必须朝上，X/Z轴必须水平；拒绝用丢弃pitch/roll的分量近似改变模型。
    if !basis[1].abs_diff_eq(Vec3::Y, BASIS_TOLERANCE)
        || basis[0].y.abs() > BASIS_TOLERANCE
        || basis[2].y.abs() > BASIS_TOLERANCE
    {
        return Err("三维地形在目标源局部空间包含俯仰或翻滚，现有记录只支持绕Y轴旋转".into());
    }
    let pose = TerrainObjectTransform {
        translation: local.w_axis.truncate().to_array(),
        yaw_degrees: (-basis[0].z)
            .atan2(basis[0].x)
            .to_degrees()
            .rem_euclid(360.0),
        scale: scale.to_array(),
        ..Default::default()
    };
    let rebuilt = checked_pose(pose, "三维地形目标局部姿态")?;
    let rebuilt_axes = [
        rebuilt.x_axis.truncate(),
        rebuilt.y_axis.truncate(),
        rebuilt.z_axis.truncate(),
    ];
    if axes
        .into_iter()
        .zip(rebuilt_axes)
        .zip(scale.to_array())
        .any(|((actual, expected), size)| {
            !(actual / size).abs_diff_eq(expected / size, BASIS_TOLERANCE)
        })
    {
        return Err("三维地形目标局部姿态无法由绕Y轴旋转和正缩放准确重建".into());
    }
    Ok(pose) // 洞口直角旋转及所属源范围仍由原terrain_cutouts统一校验，不在此另设合同。
}

fn checked_pose(pose: TerrainObjectTransform, label: &str) -> Result<Mat4, String> {
    pose.validate()
        .map_err(|error| format!("{label}无效：{error}"))?;
    let matrix = pose.as_transform().to_matrix();
    checked_matrix(matrix, label)?;
    Ok(matrix)
}

fn checked_matrix(matrix: Mat4, label: &str) -> Result<(), String> {
    let determinant = matrix.determinant();
    if !matrix.is_finite()
        || !determinant.is_finite()
        || determinant <= 0.0
        || !matrix.inverse().is_finite()
    {
        return Err(format!("{label}必须有限、可逆且使用正缩放"));
    }
    if matrix.x_axis.w.abs() > BASIS_TOLERANCE
        || matrix.y_axis.w.abs() > BASIS_TOLERANCE
        || matrix.z_axis.w.abs() > BASIS_TOLERANCE
        || (matrix.w_axis.w - 1.0).abs() > BASIS_TOLERANCE
    {
        return Err(format!("{label}必须是仿射矩阵，不能包含投影分量"));
    }
    Ok(())
}

/// 大坐标只允许毫米级位移残差；线性轴按自身长度归一比较，不能把真实倾斜/剪切当成缩放舍入。
pub fn same_source_matrix(actual: Mat4, expected: Mat4) -> bool {
    actual.is_finite()
        && expected.is_finite()
        && actual.w_axis.abs_diff_eq(expected.w_axis, 0.002)
        && [actual.x_axis, actual.y_axis, actual.z_axis]
            .into_iter()
            .zip([expected.x_axis, expected.y_axis, expected.z_axis])
            .all(|(actual, expected)| {
                let size = expected.truncate().length();
                size > 0.0 && (actual / size).abs_diff_eq(expected / size, 32.0 * f32::EPSILON)
            })
}
