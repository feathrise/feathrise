//! 场景与模型共用的三维视口观察状态、取景和相机计算。

use bevy::camera::{CameraProjection, OrthographicProjection, Projection, ScalingMode};
use bevy::prelude::*;

/// 唯一的三维文档工作台，时间线与视口共享它的可用尺寸。
#[derive(Component, Default, Clone)]
pub struct ViewportWorkspace;

/// 各视口实例保存各自模式；对象、骨骼与网格元素从同一工具集合绑定允许的操作。
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum ViewportMode {
    #[default]
    Select,
    Move,
    Rotate,
    Scale,
    Transform,
    Edit,
}

impl ViewportMode {
    pub fn transforms_placement(self) -> bool {
        matches!(self, Self::Move | Self::Rotate | Self::Scale | Self::Transform)
    }

    pub fn accepts_transform(self, handle_mode: Self) -> bool {
        self == handle_mode || self == Self::Transform && handle_mode.transforms_placement()
    }
}

/// 方向和投影互相独立；自由方向仍可使用正交投影。
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum EditorView {
    #[default]
    Perspective,
    Top,
    Front,
    Side,
}

/// 来源只提供裁剪和缩放余量；姿态、导航及投影由同一套公式计算。
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum ViewportProfile {
    Scene,
    #[default]
    Model,
}

pub const PERSPECTIVE_FOV_RADIANS: f32 = 50.0_f32.to_radians();
// 此值只保护浮点相机矩阵，实际缩放下界还随内容尺度变化。
pub const MIN_EXTENT_METERS: f32 = f32::EPSILON;
pub const MAX_EXTENT_METERS: f32 = 20_000.0; // 旧场景控制器兼容；公共控制器不按地图尺寸限制模型。

/// 每个标签保留自己的观察状态，不包含相机实体、加载状态或文档身份。
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ViewportView {
    pub center: Vec3,
    pub extent: f32,
    pub yaw: f32,
    pub pitch: f32,
    pub orthographic: bool,
    pub scene_center: Vec3,
    pub scene_half_extents: Vec3,
    pub profile: ViewportProfile,
    pub render_size: UVec2,
}

impl Default for ViewportView {
    fn default() -> Self {
        Self {
            center: Vec3::ZERO,
            extent: 1.0,
            yaw: -0.72,
            pitch: 0.64,
            orthographic: false,
            scene_center: Vec3::ZERO,
            scene_half_extents: Vec3::splat(0.5),
            profile: ViewportProfile::Model,
            render_size: UVec2::ONE,
        }
    }
}

impl ViewportView {
    pub fn rotation(self) -> Quat {
        rotation(self.yaw, self.pitch)
    }

    /// 方向只更改姿态，不重置平移、距离和投影。模型正面朝向由来源提供。
    pub fn set_direction(&mut self, direction: EditorView, front_yaw: f32) {
        let (yaw, pitch) = orbit_angles_from_view(direction);
        self.yaw = yaw + front_yaw;
        self.pitch = pitch;
    }

    pub fn direction(self, front_yaw: f32) -> EditorView {
        let direction = Quat::from_rotation_y(-front_yaw) * (self.rotation() * Vec3::Z);
        if direction.y > 0.999_999 {
            EditorView::Top
        } else if direction.z > 0.999_999 {
            EditorView::Front
        } else if direction.x > 0.999_999 {
            EditorView::Side
        } else {
            EditorView::Perspective
        }
    }

    /// 内容范围用于裁剪；焦点可独立移动到某个对象或关节。
    pub fn set_bounds(&mut self, center: Vec3, half_extents: Vec3) {
        if center.is_finite() && half_extents.is_finite() {
            self.scene_center = center;
            self.scene_half_extents = half_extents.abs();
        }
    }

    pub fn frame(&mut self, center: Vec3, half_extents: Vec3, render_size: UVec2) {
        if center.is_finite() && half_extents.is_finite() {
            self.center = center;
            self.render_size = render_size.max(UVec2::ONE);
            self.extent = framing_extent(half_extents, self.yaw, self.pitch, render_size, self.orthographic);
        }
    }

    /// 指数缩放以内容精度为下界，不把小模型固定限制在地图级距离。
    pub fn zoom(&mut self, lines: f32) {
        if !lines.is_finite() || lines == 0.0 {
            return;
        }
        let minimum = minimum_distance(self.scene_half_extents);
        let extent = if self.extent.is_finite() { self.extent.max(minimum) } else { minimum };
        let fitted = framing_extent(self.scene_half_extents, self.yaw, self.pitch, self.render_size, self.orthographic);
        let maximum = match self.profile {
            ViewportProfile::Scene => MAX_EXTENT_METERS.max(fitted),
            ViewportProfile::Model => {
                // 原模型允许缩至完整取景的十分之一；沿用其球形包围估计作为上界，避免缩窗或旋转时范围变小。
                let radius = self.scene_half_extents.length().max(0.05);
                let aspect = (self.render_size.x.max(1) as f32 / self.render_size.y.max(1) as f32).clamp(0.05, 20.0);
                let tangent = (42.0_f32.to_radians() * 0.5).tan();
                (radius / tangent.min(tangent * aspect) * 1.18 * 10.0).max(fitted)
            }
        }.max(extent).min(f32::MAX.sqrt() * 0.25).max(minimum);
        // 上限按原场景或模型完整取景范围确定，并防止矩阵运算溢出。
        self.extent = (extent * (-lines.clamp(-64.0, 64.0) * 0.11).exp())
            .clamp(minimum, maximum);
    }

    /// 使用独立俯仰旋转以跨越顶视和底视，避免 look_at 在极点翻转。
    pub fn orbit(&mut self, delta: Vec2) {
        if delta.is_finite() && delta != Vec2::ZERO {
            self.yaw = (self.yaw - delta.x * 0.006).rem_euclid(std::f32::consts::TAU);
            self.pitch = (self.pitch + delta.y * 0.006 + std::f32::consts::PI)
                .rem_euclid(std::f32::consts::TAU) - std::f32::consts::PI;
        }
    }

    pub fn pan(&mut self, delta: Vec2, canvas_height: f32) {
        if delta.is_finite() && canvas_height.is_finite() && canvas_height > 0.0 {
            let (right, up) = navigation_axes(self.yaw, self.pitch);
            let extent = self.extent.max(minimum_distance(self.scene_half_extents));
            self.center += (-right * delta.x + up * delta.y) * focus_plane_height(extent) / canvas_height;
        }
    }

    /// 同一帧采用姿态和裁剪；正交区域立即更新，拾取不必等待相机系统下一帧。
    pub fn apply(self, aspect_ratio: f32, transform: &mut Transform, projection: &mut Projection) {
        let aspect = if aspect_ratio.is_finite() && aspect_ratio > 0.0 { aspect_ratio } else { 1.0 };
        let direction = self.rotation() * Vec3::Z;
        let half_depth = direction.abs().dot(self.scene_half_extents.abs());
        let margin = match self.profile {
            ViewportProfile::Scene => 64.0, // 地形高度范围之外仍容纳树冠、墙和作者辅助图形。
            ViewportProfile::Model => self.scene_half_extents.length().max(0.05) * 3.0
                + (self.center - self.scene_center).length(), // 静态包围盒之外保留动画活动及观察平移余量。
        };
        // 两种投影和拖动画布必须使用同一有效距离，切换时焦点平面的尺寸才不会突变。
        let extent = self.extent.max(minimum_distance(self.scene_half_extents));
        if self.orthographic {
            *transform = orthographic_transform_with_margin(self.center, self.scene_center, self.scene_half_extents, self.yaw, self.pitch, margin);
            let mut camera = orthographic_projection_with_margin(focus_plane_height(extent), half_depth, self.scene_half_extents, margin,
                if self.profile == ViewportProfile::Scene { 1.0 } else { 0.0 });
            if self.profile == ViewportProfile::Model { camera.far = camera.far.max(camera.near + 1.0); }
            camera.update(aspect, 1.0);
            *projection = Projection::Orthographic(camera);
        } else {
            *transform = perspective_transform(self.center, extent, self.yaw, self.pitch);
            // 地图视图原来的 0.2m 近裁剪是上限，放大细节和小模型继续按实际距离收紧。
            let near = (extent * 0.001).min(margin * 0.5).min(0.2).max(f32::MIN_POSITIVE);
            let back = extent - (self.scene_center - self.center).dot(direction) + half_depth + margin;
            let far = back.max(extent + margin).max(near * 2.0);
            let far = match self.profile {
                ViewportProfile::Scene => far.max(10_000.0).max(extent * 12.0),
                ViewportProfile::Model => far.max(near + 1.0), // 延续小模型动画的最小深度范围。
            };
            *projection = Projection::Perspective(PerspectiveProjection {
                fov: PERSPECTIVE_FOV_RADIANS, aspect_ratio: aspect, near, far, ..default()
            });
        }
    }
}

fn rotation(yaw: f32, pitch: f32) -> Quat {
    Quat::from_rotation_y(yaw) * Quat::from_rotation_x(-pitch)
}

fn minimum_distance(half_extents: Vec3) -> f32 {
    (half_extents.abs().max_element() * f32::EPSILON * 16.0).max(MIN_EXTENT_METERS)
}

pub fn perspective_transform(center: Vec3, extent: f32, yaw: f32, pitch: f32) -> Transform {
    let rotation = rotation(yaw, pitch);
    Transform { translation: center + rotation * Vec3::Z * extent.max(MIN_EXTENT_METERS), rotation, ..default() }
}

pub fn orbit_angles_from_view(view: EditorView) -> (f32, f32) {
    match view {
        EditorView::Top => (0.0, std::f32::consts::FRAC_PI_2),
        EditorView::Front => (0.0, 0.0),
        EditorView::Side => (std::f32::consts::FRAC_PI_2, 0.0),
        EditorView::Perspective => (-0.72, 0.64),
    }
}

pub fn focus_plane_height(extent: f32) -> f32 {
    2.0 * (PERSPECTIVE_FOV_RADIANS * 0.5).tan() * extent.max(MIN_EXTENT_METERS)
}

fn half_depth(yaw: f32, pitch: f32, half_extents: Vec3) -> f32 {
    (rotation(yaw, pitch) * Vec3::Z).abs().dot(half_extents.abs())
}

pub fn orthographic_projection(viewport_height: f32, yaw: f32, pitch: f32, half_extents: Vec3) -> OrthographicProjection {
    let depth = half_depth(yaw, pitch, half_extents);
    orthographic_projection_with_margin(viewport_height, depth, half_extents, 64.0, 1.0)
}

fn orthographic_projection_with_margin(viewport_height: f32, depth: f32, half_extents: Vec3, margin: f32, far_padding: f32) -> OrthographicProjection {
    OrthographicProjection {
        scaling_mode: ScalingMode::FixedVertical { viewport_height },
        near: minimum_distance(half_extents) * 0.5,
        far: (depth + margin) * 2.0 + far_padding,
        ..OrthographicProjection::default_3d()
    }
}

pub fn orthographic_transform(center: Vec3, scene_center: Vec3, half_extents: Vec3, yaw: f32, pitch: f32) -> Transform {
    orthographic_transform_with_margin(center, scene_center, half_extents, yaw, pitch, 64.0)
}

fn orthographic_transform_with_margin(center: Vec3, scene_center: Vec3, half_extents: Vec3, yaw: f32, pitch: f32, margin: f32) -> Transform {
    let rotation = rotation(yaw, pitch);
    let direction = rotation * Vec3::Z;
    let depth = half_depth(yaw, pitch, half_extents);
    let distance = (scene_center - center).dot(direction) + depth + margin;
    Transform { translation: center + direction * distance, rotation, ..default() }
}

pub fn navigation_axes(yaw: f32, pitch: f32) -> (Vec3, Vec3) {
    let rotation = rotation(yaw, pitch);
    (rotation * Vec3::X, rotation * Vec3::Y)
}

/// 固定八角投影取景；正交和透视使用同一焦点平面比例。
pub fn framing_extent(half_extents: Vec3, yaw: f32, pitch: f32, render_size: UVec2, orthographic: bool) -> f32 {
    let half_extents = half_extents.abs();
    let inverse = rotation(yaw, pitch).inverse();
    let tangent = (PERSPECTIVE_FOV_RADIANS * 0.5).tan();
    let aspect = render_size.x.max(1) as f32 / render_size.y.max(1) as f32;
    let mut extent = minimum_distance(half_extents);
    for x in [-1.0, 1.0] {
        for y in [-1.0, 1.0] {
            for z in [-1.0, 1.0] {
                let corner = inverse * (half_extents * Vec3::new(x, y, z));
                let screen = (corner.y.abs() / tangent).max(corner.x.abs() / (tangent * aspect));
                extent = extent.max(screen + if orthographic { 0.0 } else { corner.z });
            }
        }
    }
    extent * 1.12
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn all_bounds_fit_for_small_models_and_large_scenes() {
        for half in [Vec3::new(0.001, 0.002, 0.0005), Vec3::new(4096.0, 160.0, 4096.0)] {
            for size in [UVec2::new(320, 800), UVec2::new(1920, 1080)] {
                for orthographic in [false, true] {
                    for direction in [EditorView::Perspective, EditorView::Top, EditorView::Front, EditorView::Side] {
                        let mut view = ViewportView { orthographic, ..default() };
                        view.set_direction(direction, 0.0);
                        view.set_bounds(Vec3::ZERO, half);
                        view.frame(Vec3::ZERO, half, size);
                        let mut transform = Transform::default();
                        let mut projection = Projection::Perspective(PerspectiveProjection::default());
                        view.apply(size.x as f32 / size.y as f32, &mut transform, &mut projection);
                        if half.x > 1_000.0 && let Projection::Perspective(ref p) = projection {
                            assert!(p.near <= 0.2); // 大场景不能把原可见的近处对象裁掉。
                        }
                        let clip = match projection {
                            Projection::Perspective(ref p) => p.get_clip_from_view(),
                            Projection::Orthographic(ref p) => p.get_clip_from_view(),
                            _ => unreachable!(),
                        };
                        let view_from_world = transform.compute_affine().inverse();
                        for x in [-1.0, 1.0] {
                            for y in [-1.0, 1.0] {
                                for z in [-1.0, 1.0] {
                                    let point = view_from_world.transform_point3(half * Vec3::new(x, y, z));
                                    let projected = clip * point.extend(1.0);
                                    let ndc = projected.truncate() / projected.w;
                                    assert!(projected.w > 0.0 && ndc.x.abs() < 1.0 && ndc.y.abs() < 1.0
                                        && (0.0..=1.0).contains(&ndc.z), "{half:?} {direction:?} {orthographic} {ndc:?}");
                                }
                            }
                        }
                        if half.x < 0.01 { assert!(view.extent < 1.0); }
                    }
                }
            }
        }
    }

    #[test]
    fn projection_switch_keeps_focus_plane_size_and_small_clip() {
        let mut view = ViewportView::default();
        view.set_bounds(Vec3::ZERO, Vec3::splat(0.001));
        view.frame(Vec3::ZERO, Vec3::splat(0.001), UVec2::splat(512));
        let mut transform = Transform::default();
        let mut projection = Projection::Perspective(PerspectiveProjection::default());
        view.apply(1.0, &mut transform, &mut projection);
        let Projection::Perspective(ref perspective) = projection else { panic!("应为透视") };
        assert!(perspective.near > 0.0 && perspective.near < 0.001);
        view.orthographic = true;
        view.apply(1.0, &mut transform, &mut projection);
        let Projection::Orthographic(orthographic) = projection else { panic!("应为正交") };
        assert!((orthographic.area.height() - focus_plane_height(view.extent)).abs() < 1e-6);
        assert!(orthographic.near > 0.0 && orthographic.far <= 1.001);
    }

    #[test]
    fn projection_switch_uses_the_same_content_scaled_minimum() {
        let mut view = ViewportView { yaw: 0.0, pitch: 0.0, extent: f32::EPSILON, ..default() };
        view.set_bounds(Vec3::ZERO, Vec3::splat(500.0));
        let effective = minimum_distance(view.scene_half_extents);
        assert!(effective > view.extent);
        let mut transform = Transform::default();
        let mut projection = Projection::Perspective(PerspectiveProjection::default());
        view.apply(1.0, &mut transform, &mut projection);
        let distance = transform.translation.z;
        assert!((distance - effective).abs() < effective * 1e-5);
        view.orthographic = true;
        view.apply(1.0, &mut transform, &mut projection);
        let Projection::Orthographic(orthographic) = projection else { panic!("应为正交") };
        assert!((orthographic.area.height() - focus_plane_height(distance)).abs() < effective * 1e-5);
    }

    #[test]
    fn orbit_crosses_both_poles_without_flipping() {
        for pole in [-std::f32::consts::FRAC_PI_2, std::f32::consts::FRAC_PI_2] {
            let mut view = ViewportView { pitch: pole - 0.001, ..default() };
            let before = view.rotation();
            view.orbit(Vec2::new(0.0, 0.4));
            assert!(view.pitch > pole && before.dot(view.rotation()).abs() > 0.99999);
            view.orbit(Vec2::new(0.0, -0.4));
            assert!((view.pitch - pole + 0.001).abs() < 1e-5);
        }
    }

    #[test]
    fn stationary_orbit_preserves_negative_angles() {
        let mut view = ViewportView { yaw: -1.0, pitch: -0.5, ..default() };
        let before = view;
        view.orbit(Vec2::ZERO);
        assert_eq!(view, before);
    }

    #[test]
    fn zoom_and_pan_preserve_content_bounds_and_reject_invalid_input() {
        let mut view = ViewportView::default();
        view.set_bounds(Vec3::new(2.0, 3.0, 4.0), Vec3::splat(0.001));
        view.frame(view.scene_center, view.scene_half_extents, UVec2::splat(512));
        let before = view;
        view.zoom(2.0);
        assert!(view.extent < before.extent);
        view.zoom(-2.0);
        assert!((view.extent - before.extent).abs() < 1e-6);
        view.pan(Vec2::new(20.0, 10.0), 512.0);
        assert_ne!(view.center, before.center);
        assert_eq!((view.scene_center, view.scene_half_extents), (before.scene_center, before.scene_half_extents));
        let moved = view;
        view.zoom(f32::NAN);
        view.orbit(Vec2::splat(f32::NAN));
        view.pan(Vec2::splat(f32::NAN), 512.0);
        assert_eq!(view, moved);
    }

    #[test]
    fn scene_projection_preserves_terrain_extra_depth_and_long_range() {
        let mut view = ViewportView { profile: ViewportProfile::Scene, orthographic: true, ..default() };
        view.set_direction(EditorView::Top, 0.0);
        view.set_bounds(Vec3::ZERO, Vec3::new(1000.0, 5.0, 1000.0));
        view.frame(Vec3::ZERO, view.scene_half_extents, UVec2::splat(512));
        let mut transform = Transform::default();
        let mut projection = Projection::Perspective(PerspectiveProjection::default());
        view.apply(1.0, &mut transform, &mut projection);
        let Projection::Orthographic(ref ortho) = projection else { panic!("应为正交") };
        for point in [Vec3::new(0.0, 65.0, 0.0), Vec3::new(0.0, -65.0, 0.0)] {
            let distance = -(transform.rotation.inverse() * (point - transform.translation)).z;
            assert!(distance > ortho.near && distance < ortho.far, "场景范围外的树冠或辅助图形被裁剪");
        }
        view.orthographic = false;
        view.apply(1.0, &mut transform, &mut projection);
        let Projection::Perspective(perspective) = projection else { panic!("应为透视") };
        assert!(perspective.near <= 0.2);
        assert!(perspective.far >= 10_000.0 && perspective.far >= view.extent * 12.0);
    }

    #[test]
    fn model_animation_outside_cached_bounds_keeps_depth_in_both_projections() {
        let mut view = ViewportView { yaw: 0.0, pitch: 0.0, extent: 3.0, ..default() };
        view.set_bounds(Vec3::ZERO, Vec3::splat(0.5));
        let mut transform = Transform::default();
        for orthographic in [false, true] {
            view.orthographic = orthographic;
            let mut projection = Projection::Perspective(PerspectiveProjection::default());
            view.apply(1.0, &mut transform, &mut projection);
            let (near, far) = match projection {
                Projection::Orthographic(camera) => (camera.near, camera.far),
                Projection::Perspective(camera) => (camera.near, camera.far),
                _ => unreachable!(),
            };
            for z in [-3.0, 3.0] {
                let distance = -(transform.rotation.inverse() * (Vec3::new(0.0, 0.0, z) - transform.translation)).z;
                // 透视观察点正好在 +3m；相机背后的点自然不应显示。
                if distance > 0.0 { assert!(distance > near && distance < far, "动画超出静态包围盒后被裁剪"); }
            }
        }
        // 原模型裁剪还保证至少 1m 深度，微小模型的动作不能被紧贴静态范围截断。
        view.set_bounds(Vec3::ZERO, Vec3::splat(0.001));
        view.extent = 0.01;
        for orthographic in [false, true] {
            view.orthographic = orthographic;
            let mut projection = Projection::Perspective(PerspectiveProjection::default());
            view.apply(1.0, &mut transform, &mut projection);
            let (near, far) = match projection {
                Projection::Orthographic(camera) => (camera.near, camera.far),
                Projection::Perspective(camera) => (camera.near, camera.far),
                _ => unreachable!(),
            };
            let distance = -(transform.rotation.inverse() * (Vec3::new(0.0, 0.0, -0.4) - transform.translation)).z;
            assert!(distance > near && distance < far);
        }
    }

    #[test]
    fn zoom_limits_keep_scene_framing_and_small_model_legacy_range() {
        let mut scene = ViewportView { profile: ViewportProfile::Scene, ..default() };
        scene.set_bounds(Vec3::ZERO, Vec3::new(50_000.0, 10.0, 50_000.0));
        scene.frame(Vec3::ZERO, scene.scene_half_extents, UVec2::new(320, 800));
        let fitted = scene.extent;
        scene.zoom(8.0);
        scene.zoom(-8.0);
        assert!((scene.extent - fitted).abs() < fitted * 1e-5);
        for _ in 0..10 { scene.zoom(-64.0); }
        assert!(scene.extent <= fitted * 1.00001);

        let mut model = ViewportView::default();
        model.set_bounds(Vec3::ZERO, Vec3::splat(0.001));
        model.frame(Vec3::ZERO, model.scene_half_extents, UVec2::splat(512));
        for _ in 0..10 { model.zoom(-64.0); }
        let original_maximum = 0.05 / (21.0_f32.to_radians().tan()) * 1.18 * 10.0;
        assert!(model.extent >= original_maximum * 0.99999 && model.extent <= original_maximum * 1.00001);
        for _ in 0..3 { model.zoom(64.0); }
        assert!(model.extent < 0.001 && model.extent > 0.0);
    }
}
