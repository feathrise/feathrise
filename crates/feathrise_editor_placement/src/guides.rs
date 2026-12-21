//! 局部灯具和风区叠加在公共变换画布上。投影使用实际相机，调整结果仍走普通摆放历史。
use bevy::prelude::*;
use feathrise_editor_animation_model::gizmo::{
    RING_SEGMENTS as SEGMENTS,
    foreground::Canvas,
    handles::{LightHandle, MoveCamera, MoveHandle},
};
use feathrise_editor_scene_model::placement::{
    guides::{LightDrag, LightGuide, PICK_LOGICAL_PIXELS as PICK, PlacementGuides},
    local_lights::{self, Shape},
};
use feathrise_scene_content::ScenePlacementAssetTarget;
use std::f32::consts::FRAC_PI_2;

pub const GUIDES: PlacementGuides = PlacementGuides {
    draw_light,
    pick_light,
    adjust_light,
    draw_wind_zone,
};

fn handle_color(handle: LightHandle) -> Color {
    match handle {
        LightHandle::Range => Color::srgb_u8(255, 193, 82),
        LightHandle::Outer => Color::srgb_u8(246, 146, 53),
        LightHandle::Inner => Color::srgb_u8(83, 222, 231),
    }
}

fn closest(point: Vec2, a: Vec2, b: Vec2) -> (f32, f32) {
    let delta = b - a;
    let t = if delta.length_squared() > f32::EPSILON {
        ((point - a).dot(delta) / delta.length_squared()).clamp(0.0, 1.0)
    } else {
        0.0
    };
    (point.distance_squared(a + t * delta), t)
}

fn draw_light(
    guide: LightGuide,
    camera: MoveCamera,
    canvas: &mut Canvas,
    active: Option<MoveHandle>,
) {
    guide.edges(|handle, a, b| {
        let selected = handle.is_some_and(|handle| active == Some(MoveHandle::Light(handle)));
        let color = if selected {
            Color::WHITE
        } else {
            handle.map_or_else(|| handle_color(LightHandle::Outer), handle_color)
        };
        canvas.world_line(camera, a, b, if selected { 2.5 } else { 1.5 }, color);
    });
    if !matches!(guide.shape, Shape::Point)
        && let Some(p) = canvas.point(camera, guide.origin - guide.basis.z_axis * guide.range)
    {
        let d = 4.0;
        canvas.quad(
            [
                p - Vec2::Y * d,
                p + Vec2::X * d,
                p + Vec2::Y * d,
                p - Vec2::X * d,
            ],
            handle_color(LightHandle::Range),
        );
    }
}

fn pick_light(guide: LightGuide, camera: MoveCamera, cursor: Vec2) -> Option<(LightHandle, Vec3)> {
    let size = camera.size * camera.inverse_scale;
    let mut nearest = PICK * PICK;
    let mut result = None;
    guide.edges(|handle, a, b| {
        let Some(handle) = handle else {
            return;
        };
        let Some((pa, pb)) = camera.project(a).zip(camera.project(b)) else {
            return;
        };
        let (distance, t) = closest(cursor * size, pa * size, pb * size);
        if distance < nearest {
            nearest = distance;
            result = Some((handle, a.lerp(b, t)));
        }
    });
    result
}

// 用冻结的世界径向和相机射线求最近点。光轴正对相机时改用按下深度的屏幕平面，向上拖会增大射程。
fn range_delta(
    camera: MoveCamera,
    origin: Vec3,
    grip: Vec3,
    start: Vec2,
    cursor: Vec2,
) -> Option<f32> {
    let axis = (grip - origin).try_normalize()?;
    let first = camera.ray(start)?;
    let last = camera.ray(cursor)?;
    let scalar = |ray: Ray3d| {
        let dot = axis.dot(*ray.direction);
        let perpendicular = 1.0 - dot * dot;
        let offset = ray.origin - origin;
        (perpendicular > 0.0001)
            .then(|| (axis.dot(offset) - dot * ray.direction.dot(offset)) / perpendicular)
    };
    if let Some((first, last)) = scalar(first).zip(scalar(last)) {
        return Some(last - first);
    }
    let normal = *first.direction;
    let point =
        |ray: Ray3d| ray.get_point((grip - ray.origin).dot(normal) / ray.direction.dot(normal));
    let delta = cursor - start;
    let sign = if delta.y.abs() >= delta.x.abs() {
        -delta.y.signum()
    } else {
        delta.x.signum()
    };
    Some(sign * point(first).distance(point(last)))
}

fn adjust_light(
    drag: LightDrag,
    handle: LightHandle,
    cursor: Vec2,
) -> Result<ScenePlacementAssetTarget, String> {
    let mut light = local_lights::parameters(drag.target).ok_or("灯具身份已经变化")?;
    let grip = drag.start_point;
    match handle {
        LightHandle::Range => {
            let delta = range_delta(
                drag.camera,
                drag.world_origin,
                grip,
                drag.start_cursor,
                cursor,
            )
            .ok_or("当前视角无法计算照射范围")?;
            if !delta.is_finite() {
                return Err("照射范围无效".into());
            }
            light.range = Some((light.range.unwrap_or(20.0) + delta).max(f32::MIN_POSITIVE));
        }
        LightHandle::Inner | LightHandle::Outer => {
            let Shape::Spot(angles) = &mut light.shape else {
                return Err("当前灯具缺少聚光锥".into());
            };
            let basis = drag.basis;
            let forward = -basis.z_axis;
            let offset = grip - drag.world_origin;
            let angular = offset - forward * offset.dot(forward);
            let index = usize::from(handle == LightHandle::Outer);
            // 默认内锥为零，轴上起点没有方位。把拖动方向投回灯具截面，自任一侧均可展开。
            let side = if angles[index] > 0.0
                && let Some(side) = angular.try_normalize()
            {
                side
            } else {
                let project = |p| drag.camera.project(p).ok_or("锥角在相机后方");
                let center = project(grip)?;
                let x = project(grip + basis.x_axis)? - center;
                let y = project(grip + basis.y_axis)? - center;
                let motion = cursor - drag.start_cursor;
                let determinant = x.perp_dot(y);
                let weights = if determinant.abs() > x.length() * y.length() * 0.001 {
                    Vec2::new(motion.perp_dot(y), x.perp_dot(motion)) / determinant
                } else {
                    Vec2::new(motion.dot(x), motion.dot(y))
                };
                (basis.x_axis * weights.x + basis.y_axis * weights.y)
                    .try_normalize()
                    .unwrap_or(basis.x_axis)
            };
            let (lo, hi) = if index == 0 {
                (0.0, angles[1].next_down())
            } else {
                (angles[0].next_up(), FRAC_PI_2)
            };
            // 沿按下方位的投影四分之一圆寻找光标最近位置，透视与正交共用，端视时也不依赖面交点。
            let radius = offset.length();
            let point = |angle: f32| {
                let (sin, cos) = angle.sin_cos();
                drag.camera
                    .project(drag.world_origin + (forward * cos + side * sin) * radius)
            };
            let size = drag.camera.size * drag.camera.inverse_scale;
            let goal =
                (point(angles[index]).ok_or("锥角在相机后方")? + cursor - drag.start_cursor) * size;
            let mut previous = (lo, point(lo));
            let mut nearest = None;
            for i in 1..=SEGMENTS {
                let angle = lo + (hi - lo) * (i as f32 / SEGMENTS as f32);
                let projected = point(angle);
                if let Some((a, b)) = previous.1.zip(projected) {
                    let (d, t) = closest(goal, a * size, b * size);
                    if nearest.is_none_or(|(best, _)| d < best) {
                        nearest = Some((d, previous.0 + t * (angle - previous.0)));
                    }
                }
                previous = (angle, projected);
            }
            angles[index] = nearest.ok_or("当前视角无法投影锥角")?.1.clamp(lo, hi);
        }
    }
    local_lights::target(light)
}

fn draw_wind_zone(
    camera: MoveCamera,
    canvas: &mut Canvas,
    origin: Vec3,
    basis: Mat3,
    size: Vec3,
    wind_grade: f32,
    edge_fade: f32,
) {
    let half = size * 0.5;
    let tint = Color::srgb_u8(107, 218, 224);
    draw_wind_box(camera, canvas, origin, basis, half, tint);
    let inner = half - Vec3::splat(edge_fade);
    if edge_fade > 0.0 && inner.cmpgt(Vec3::ZERO).all() {
        // 浅色内框标出达到完整风级的位置。过渡宽于任一半边长时，整个盒子都处于过渡带。
        draw_wind_box(camera, canvas, origin, basis, inner, tint.with_alpha(0.48));
    }

    // 0 级静风仍显示体积和过渡，只有存在有效气流时才画方向箭头。
    let horizontal = (-basis.z_axis).with_y(0.0);
    if wind_grade == 0.0 || horizontal.length_squared() <= 1e-12 {
        return;
    }
    let forward = horizontal.normalize();
    let length = (half / (basis.transpose() * forward).abs()).min_element();
    let tip = origin + forward * (length * 0.85);
    let tail = origin - forward * (length * 0.7);
    let wing = half.min_element() * 0.22;
    let base = tip - forward * (wing * 1.8);
    let side = forward.cross(Vec3::Y);
    canvas.world_line(camera, tail, tip, 2.5, tint);
    for side in [side, -side, Vec3::Y, Vec3::NEG_Y] {
        canvas.world_line(camera, base + side * wing, tip, 2.5, tint);
    }
}

fn draw_wind_box(
    camera: MoveCamera,
    canvas: &mut Canvas,
    origin: Vec3,
    basis: Mat3,
    half: Vec3,
    tint: Color,
) {
    // 单位盒与运行时采样体积一致，用正在预览的公共变换绘制十二条边。
    let corners: [Vec3; 8] = std::array::from_fn(|index| {
        let sign = |bit| if index & bit == 0 { -1.0 } else { 1.0 };
        origin + basis * (half * Vec3::new(sign(1), sign(2), sign(4)))
    });
    for (index, corner) in corners.into_iter().enumerate() {
        for bit in [1, 2, 4] {
            if index & bit == 0 {
                canvas.world_line(camera, corner, corners[index | bit], 1.5, tint);
            }
        }
    }
}
