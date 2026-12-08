//! 作者网格统一使用可逆仿射：世界空间交互，本地半毫米配方保存。

use bevy::{math::{DMat4, DVec3}, prelude::*};
use feathrise_scene_content::ScenePlacementRecord;

/// 显示点、拾取射线和拓扑操作必须冻结同一变换，不能把父级剪切近似成 TRS。
#[derive(Clone, Copy)]
pub(super) struct AuthorAffine {
    world: DMat4,
    inverse: DMat4,
}

impl AuthorAffine {
    pub fn new(record: &ScenePlacementRecord, world: Option<Mat4>) -> Result<Self, String> {
        let world = if let Some(world) = world {
            if !world.is_finite() || world.x_axis.w != 0.0 || world.y_axis.w != 0.0
                || world.z_axis.w != 0.0 || world.w_axis.w != 1.0 {
                return Err("作者网格世界变换必须是有限仿射矩阵".into());
            }
            DMat4::from_cols_array(&world.to_cols_array().map(f64::from))
        } else {
            let translation = Vec3::from_array(record.translation);
            let scale = Vec3::from_array(record.scale);
            let rotation = crate::authoring::placement_pose::placement_rotation(record);
            if !translation.is_finite() || !scale.is_finite() || scale.min_element() <= 0.0
                || !rotation.is_finite() {
                return Err("作者网格实例变换无效".into());
            }
            DMat4::from_scale_rotation_translation(scale.as_dvec3(), rotation.as_dquat().normalize(), translation.as_dvec3())
        };
        let inverse = world.inverse();
        if !world.is_finite() || !inverse.is_finite() {
            return Err("作者网格世界变换不可逆".into());
        }
        Ok(Self { world, inverse })
    }

    pub fn point(self, local_half_mm: DVec3) -> DVec3 {
        self.world.transform_point3(local_half_mm * 0.0005)
    }

    #[cfg(test)]
    pub fn vector(self, local_half_mm: DVec3) -> DVec3 {
        self.world.transform_vector3(local_half_mm * 0.0005)
    }

    pub fn local_point(self, world: DVec3) -> DVec3 {
        self.inverse.transform_point3(world) * 2_000.0
    }

    pub fn local_vector(self, world: DVec3) -> DVec3 {
        self.inverse.transform_vector3(world) * 2_000.0
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn record() -> ScenePlacementRecord {
        serde_json::from_value(serde_json::json!({
            "id":"affine-author", "asset_path":"",
            "asset_target":feathrise_scene_content::ScenePlacementAssetTarget::DEFAULT_CUBOID,
            "translation":[3,2,-4], "yaw_degrees":37, "scale":[1.2,2.1,0.7]
        })).unwrap()
    }

    #[test]
    fn mirror_and_parent_shear_round_trip_points_and_vectors() {
        let world = Mat4::from_scale_rotation_translation(
            Vec3::new(-2.0, 3.0, 0.8), Quat::from_rotation_y(0.43), Vec3::new(8.0, -5.0, 2.0),
        ) * Mat4::from_scale_rotation_translation(
            Vec3::new(1.0, 0.6, 1.7), Quat::from_rotation_z(0.71), Vec3::new(0.5, 1.0, -0.8),
        );
        assert!(world.determinant() < 0.0);
        let space = AuthorAffine::new(&record(), Some(world)).unwrap();
        let point = DVec3::new(1234.0, -567.0, 789.0);
        let vector = DVec3::new(-80.0, 500.0, 2.0);
        assert!(space.local_point(space.point(point)).distance(point) < 1e-8);
        assert!(space.local_vector(space.vector(vector)).distance(vector) < 1e-8);
    }

    #[test]
    fn singular_and_projective_transforms_do_not_enter_modeling() {
        let before = record();
        assert!(AuthorAffine::new(&before, Some(Mat4::from_scale(Vec3::new(1.0, 0.0, 1.0)))).is_err());
        let mut projective = Mat4::IDENTITY;
        projective.x_axis.w = 0.25;
        assert!(AuthorAffine::new(&before, Some(projective)).is_err());
        assert!(AuthorAffine::new(&before, None).is_ok());
    }
}
