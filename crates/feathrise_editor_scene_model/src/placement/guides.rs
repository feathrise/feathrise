//! 局部灯光光域及拖动的冻结输入。交互、绘制、验收均消费同一份手柄边界。
use super::local_lights::{self, Shape};
use bevy::prelude::*;
use feathrise_editor_animation_model::gizmo::{
    RING_SEGMENTS as SEGMENTS,
    foreground::Canvas,
    handles::{LightHandle, MoveCamera, MoveHandle},
};
use feathrise_scene_content::{ScenePlacementAssetTarget, ScenePlacementRecord};
use std::{f32::consts::TAU, sync::LazyLock};

pub const PICK_LOGICAL_PIXELS: f32 = 8.0;

const CIRCLE: LazyLock<[(f32, f32); SEGMENTS + 1]> =
    LazyLock::new(|| std::array::from_fn(|i| (TAU * i as f32 / SEGMENTS as f32).sin_cos()));

#[derive(Clone, Copy)]
pub struct LightGuide {
    pub origin: Vec3,
    pub basis: Mat3,
    pub range: f32,
    pub shape: Shape,
}

fn ring(center: Vec3, a: Vec3, b: Vec3, mut edge: impl FnMut(Vec3, Vec3)) {
    let mut previous = center + a;
    for &(sin, cos) in &CIRCLE[1..] {
        let next = center + cos * a + sin * b;
        edge(previous, next);
        previous = next;
    }
}

impl LightGuide {
    pub fn new(origin: Vec3, basis: Mat3, record: &ScenePlacementRecord) -> Option<Self> {
        let light = local_lights::parameters(&record.asset_target)?;
        let shape = match light.shape {
            // Bevy 根据摆放缩放实算光面宽高，轮廓也必须反映 X/Y 轴缩放。
            Shape::Rect([width, height]) => Shape::Rect([
                width * record.scale[0].abs(),
                height * record.scale[1].abs(),
            ]),
            other => other,
        };
        Some(Self {
            origin,
            basis,
            range: light.range.unwrap_or(20.0),
            shape,
        })
    }

    pub fn edges(self, mut emit: impl FnMut(Option<LightHandle>, Vec3, Vec3)) {
        let front = -self.basis.z_axis;
        let [inner, outer] = match self.shape {
            Shape::Point => {
                for (a, b) in [(Vec3::X, Vec3::Y), (Vec3::Y, Vec3::Z), (Vec3::Z, Vec3::X)] {
                    ring(self.origin, a * self.range, b * self.range, |a, b| {
                        emit(Some(LightHandle::Range), a, b)
                    });
                }
                return;
            }
            Shape::Rect([width, height]) => {
                let a = self.basis.x_axis * (width * 0.5);
                let b = self.basis.y_axis * (height * 0.5);
                let corners = [
                    self.origin - a - b,
                    self.origin + a - b,
                    self.origin + a + b,
                    self.origin - a + b,
                ];
                for index in 0..corners.len() {
                    emit(None, corners[index], corners[(index + 1) % corners.len()]);
                }
                let tip = self.origin + front * self.range;
                // 光面边界只示意面积。射程沿法向拖动，正视时拾取仍落在距光心非零的点。
                emit(Some(LightHandle::Range), self.origin.lerp(tip, 0.05), tip);
                return;
            }
            Shape::Spot(angles) => angles,
        };
        let sides = [
            self.basis.x_axis,
            self.basis.y_axis,
            -self.basis.x_axis,
            -self.basis.y_axis,
        ];
        // KHR_lights_punctual 的范围是到光源的球面距离。外圈位于球面，内圈缩短以分开 0° 内锥和轴端范围手柄。
        for (handle, angle, distance) in [
            (LightHandle::Outer, outer, self.range),
            (LightHandle::Inner, inner, self.range * 0.68),
        ] {
            let (sin, cos) = angle.sin_cos();
            let center = self.origin + front * (distance * cos);
            let radius = distance * sin;
            ring(
                center,
                self.basis.x_axis * radius,
                self.basis.y_axis * radius,
                |a, b| emit(Some(handle), a, b),
            );
            for side in sides {
                emit(Some(handle), self.origin, center + side * radius);
            }
        }
        // 范围前端的四条球面弧在正视光轴时仍可抓取，便于从任一视角单独调整射程。
        for side in sides {
            let mut previous = self.origin + front * self.range;
            for i in 1..=SEGMENTS / 4 {
                let (sin, cos) = (outer * i as f32 / (SEGMENTS / 4) as f32).sin_cos();
                let next = self.origin + (front * cos + side * sin) * self.range;
                emit(Some(LightHandle::Range), previous, next);
                previous = next;
            }
        }
    }
}

pub struct LightDrag<'a> {
    pub target: &'a ScenePlacementAssetTarget,
    pub basis: Mat3,
    pub world_origin: Vec3,
    pub start_point: Vec3,
    pub start_cursor: Vec2,
    pub camera: MoveCamera,
}

#[derive(Resource, Clone, Copy)]
pub struct PlacementGuides {
    pub draw_light: fn(LightGuide, MoveCamera, &mut Canvas, Option<MoveHandle>),
    pub pick_light: fn(LightGuide, MoveCamera, Vec2) -> Option<(LightHandle, Vec3)>,
    pub adjust_light: fn(LightDrag, LightHandle, Vec2) -> Result<ScenePlacementAssetTarget, String>,
    pub draw_wind_zone: fn(MoveCamera, &mut Canvas, Vec3, Mat3, Vec3, f32, f32),
}
