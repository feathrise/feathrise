//! 单墙与通用对象变换共同使用的姿态，保留非均匀缩放下的网格局部原点。

use bevy::prelude::*;
use feathrise_scene_content::{SceneBoundaryPath, SceneBoundarySurface};

#[derive(Clone, Copy)]
pub struct BoundaryShape {
    pub bottom: f32,
    pub top: f32,
}

impl From<&SceneBoundaryPath> for BoundaryShape {
    fn from(path: &SceneBoundaryPath) -> Self {
        path.surface.as_ref().map_or(Self { bottom: path.bottom_y, top: path.top_y }, |surface| {
            let [min, max] = surface.bounds();
            Self { bottom: min.y, top: max.y }
        })
    }
}

/// 稳定帧只把姿态用于已经可见的线段，松手才生成完整的新轮廓。
#[derive(Clone, Copy)]
pub struct BoundaryPose {
    pub origin: Vec3,
    pub position: Vec3,
    pub yaw: f32,
    pub scale: Vec3,
}

impl BoundaryPose {
    pub fn at(origin: Vec3) -> Self {
        Self { origin, position: origin, yaw: 0.0, scale: Vec3::ONE }
    }

    pub fn point(self, point: [f32; 2]) -> [f32; 2] {
        if self.scale == Vec3::ONE && self.yaw == 0.0 {
            return (Vec2::from_array(point) + (self.position - self.origin).xz()).to_array();
        }
        let local = (Vec3::new(point[0], self.origin.y, point[1]) - self.origin) * self.scale;
        (self.position + Quat::from_rotation_y(self.yaw.to_radians()) * local).xz().to_array()
    }

    pub fn shape(self, path: &SceneBoundaryPath) -> BoundaryShape {
        let delta_y = self.position.y - self.origin.y;
        let height = |y| if self.scale.y == 1.0 { y + delta_y }
            else { self.position.y + (y - self.origin.y) * self.scale.y };
        BoundaryShape {
            bottom: height(path.bottom_y),
            top: height(path.top_y),
        }
    }

    pub fn surface_transform(self, surface: &SceneBoundarySurface) -> Transform {
        let transform = surface.transform();
        let minimum = Vec3::splat(feathrise_scene_content::MIN_SCENE_PLACEMENT_SCALE);
        let maximum = Vec3::splat(feathrise_scene_content::MAX_SCENE_PLACEMENT_SCALE);
        let scale = (transform.scale * self.scale).clamp(minimum, maximum);
        let local_origin = transform.rotation.inverse() * (transform.translation - self.origin);
        let rotation = Quat::from_rotation_y(self.yaw.to_radians()) * transform.rotation;
        Transform::from_translation(self.position + rotation * (local_origin * (scale / transform.scale)))
            .with_rotation(rotation)
            .with_scale(scale)
    }

    pub fn apply(self, path: &SceneBoundaryPath) -> SceneBoundaryPath {
        let mut result = path.clone();
        if let Some(surface) = &mut result.surface {
            // 对象变换与普通实例相同，只修改位置、方向和局部比例。
            // 大型墙面也复用原拓扑，松键时无需重新检查每个顶点。
            if self.position != self.origin || self.yaw != 0.0 || self.scale != Vec3::ONE {
                let transform = self.surface_transform(surface);
                surface.origin = transform.translation;
                surface.yaw_degrees = (surface.yaw_degrees + self.yaw).rem_euclid(360.0);
                surface.scale = transform.scale;
            }
        } else {
            let shape = self.shape(path);
            for point in &mut result.points {
                *point = self.point(*point);
            }
            result.bottom_y = shape.bottom;
            result.top_y = shape.top;
        }
        result
    }
}
