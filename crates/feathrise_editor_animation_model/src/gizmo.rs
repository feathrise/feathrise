//! 场景摆放、网格元素与动画骨骼共用的手柄几何、命中与冻结视角约束。

pub mod scale;
pub use scale::{MovePlane, ScaleHandle};

use bevy::prelude::*;
use feathrise_editor_core::{EditorSnapMode, EditorSnapSettings};
use feathrise_editor_core::view_projection::ViewProjection;

const HANDLE_LOGICAL_PIXELS: f32 = 80.0;
const MIN_AXIS_PIXELS: f32 = 16.0;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MoveAxis {
    X,
    Y,
    Z,
}

impl MoveAxis {
    pub const ALL: [Self; 3] = [Self::X, Self::Y, Self::Z];
    pub fn index(self) -> usize {
        match self {
            Self::X => 0,
            Self::Y => 1,
            Self::Z => 2,
        }
    }
    pub fn direction(self) -> Vec3 {
        match self {
            Self::X => Vec3::X,
            Self::Y => Vec3::Y,
            Self::Z => Vec3::Z,
        }
    }
    pub fn label(self) -> &'static str {
        match self {
            Self::X => "X",
            Self::Y => "Y",
            Self::Z => "Z",
        }
    }
    pub fn color(self) -> Color {
        match self {
            Self::X => Color::srgb(0.91, 0.22, 0.31),
            Self::Y => Color::srgb(0.46, 0.72, 0.16),
            Self::Z => Color::srgb(0.20, 0.48, 0.86),
        } // 与视口方向轴采用同一三色约定，悬停和拖动再以铜色强调。
    }
}

/// 工具只决定怎样变换，实际编辑的骨骼或网格元素由各自的选区提供。
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum MeshEditTool {
    #[default]
    Select,
    Move,
    Rotate,
    Scale,
}

impl MeshEditTool {
    pub fn label(self) -> &'static str {
        match self {
            Self::Select => "选择",
            Self::Move => "移动",
            Self::Rotate => "旋转",
            Self::Scale => "缩放",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MoveConstraint {
    View,
    X,
    Y,
    Z,
}

impl MoveConstraint {
    pub fn axis(self) -> Option<Vec3> {
        self.world_axis().map(MoveAxis::direction)
    }
    pub fn world_axis(self) -> Option<MoveAxis> {
        match self {
            Self::View => None,
            Self::X => Some(MoveAxis::X),
            Self::Y => Some(MoveAxis::Y),
            Self::Z => Some(MoveAxis::Z),
        }
    }
    pub fn label(self) -> &'static str {
        match self {
            Self::View => "视图平面",
            Self::X => "世界 X",
            Self::Y => "世界 Y",
            Self::Z => "世界 Z",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct GizmoCamera(ViewProjection);

impl std::ops::Deref for GizmoCamera {
    type Target = ViewProjection;

    fn deref(&self) -> &ViewProjection {
        &self.0
    }
}

impl GizmoCamera {
    pub fn from_projection(
        projection: &Projection,
        transform: &GlobalTransform,
        size: Vec2,
        inverse_scale: f32,
    ) -> Option<Self> {
        ViewProjection::from_projection(projection, transform, size, inverse_scale).map(Self)
    }

    pub fn from_view(
        projection: Projection,
        view: Mat4,
        size: Vec2,
        inverse_scale: f32,
    ) -> Option<Self> {
        ViewProjection::from_view(projection, view, size, inverse_scale).map(Self)
    }

    pub fn projection(self) -> ViewProjection {
        self.0
    }

    pub fn logical_point(self, point: Vec3) -> Option<Vec2> {
        Some(self.project(point)? * self.size * self.inverse_scale)
    }

    /// 平面绘制与命中都使用这四个投影点，侧视下不足八个逻辑像素的方块隐藏。
    pub fn project_quad(self, corners: [Vec3; 4]) -> Option<[Vec2; 4]> {
        let mut quad = [Vec2::ZERO; 4];
        for (point, corner) in quad.iter_mut().zip(corners) {
            *point = self.logical_point(corner)?;
        }
        let mut twice_area = 0.0_f32;
        let mut longest_edge = 0.0_f32;
        for i in 0..4 {
            twice_area += quad[i].perp_dot(quad[(i + 1) % 4]);
            longest_edge = longest_edge.max(quad[i].distance(quad[(i + 1) % 4]));
        }
        (longest_edge >= 8.0 && twice_area.abs() * 0.5 / longest_edge >= 8.0).then_some(quad) // 面积/最长边近似可点击厚度，按逻辑像素固定下限，兼容正交和DPI。
    }

    pub fn handle_length(self, origin: Vec3) -> Option<f32> {
        let point = self.project(origin)?;
        let clip = self.clip(origin);
        let other = self.unproject(Vec3::new(
            point.x * 2.0 + 2.0 / self.size.x / self.inverse_scale,
            -point.y * 2.0,
            clip.z / clip.w,
        ))?;
        let length = other.distance(origin) * HANDLE_LOGICAL_PIXELS;
        (length.is_finite() && length > 0.0).then_some(length)
    }

    /// 在模型根的深度平面构造屏幕朝向方框，缩放手柄不因观察方向或模型倍率变难点击。
    pub fn screen_square(self, origin: Vec3, half_pixels: f32) -> Option<[Vec3; 4]> {
        let center = self.project(origin)?;
        let clip = self.clip(origin);
        let mut corners = [Vec3::ZERO; 4];
        for (corner, offset) in corners.iter_mut().zip([
            Vec2::new(-1.0, -1.0),
            Vec2::new(1.0, -1.0),
            Vec2::new(1.0, 1.0),
            Vec2::new(-1.0, 1.0),
        ]) {
            let point = center + offset * half_pixels / self.size / self.inverse_scale;
            *corner = self.unproject(Vec3::new(point.x * 2.0, -point.y * 2.0, clip.z / clip.w))?;
        }
        Some(corners)
    }

    pub fn axis_segment(
        self,
        origin: Vec3,
        axis: MoveAxis,
        length: f32,
    ) -> Option<(Vec2, Vec2)> {
        let start = self.project(origin)? * self.size * self.inverse_scale;
        let end =
            self.project(origin + axis.direction() * length)? * self.size * self.inverse_scale;
        ((end - start).length() >= MIN_AXIS_PIXELS).then_some((start, end)) // 端视方向投影退化时不显示难以拖动的轴。
    }
}

pub fn plane_corners_along(origin: Vec3, [first, second]: [Vec3; 2], inner: f32, outer: f32) -> [Vec3; 4] {
    [
        origin + first * inner + second * inner,
        origin + first * outer + second * inner,
        origin + first * outer + second * outer,
        origin + first * inner + second * outer,
    ]
}

pub fn quad_contains(quad: [Vec2; 4], cursor: Vec2) -> bool {
    let mut positive = false;
    let mut negative = false;
    for index in 0..4 {
        let side = (quad[(index + 1) % 4] - quad[index]).perp_dot(cursor - quad[index]);
        positive |= side > 0.001;
        negative |= side < -0.001;
    }
    !(positive && negative)
}

pub const RING_SEGMENTS: usize = 64; // 四个圆环最多256段，不跟随场景规模或模型面数增长。
const PICK_PIXELS: f32 = 8.0;

pub struct MoveArrow {
    pub constraint: MoveConstraint,
    pub world: [Vec3; 4], // 起点、轴末端及两条箭翼端点；world和screen同时通过退化门。
    pub screen: [Vec2; 4],
}

impl MoveArrow {
    /// 实心和线框渲染均使用同一对箭翼；屏幕宽度保持四个逻辑像素，斜视也可命中箭头。
    pub fn new(camera: GizmoCamera, origin: Vec3, axis: MoveAxis, length: f32) -> Option<Self> {
        let (start, end) = camera.axis_segment(origin, axis, length)?;
        let direction = axis.direction();
        let tip = origin + direction * length;
        let base = origin + direction * (length * 0.8);
        let logical = camera.size * camera.inverse_scale;
        let base_screen = camera.project(base)? * logical;
        let side = (end - start).perp().normalize() * 4.0;
        let screen = [start, end, base_screen + side, base_screen - side];
        let clip = camera.clip(base);
        let at_base_depth = |point: Vec2| camera.unproject((point / logical * Vec2::new(2.0, -2.0)).extend(clip.z / clip.w));
        let world = [origin, tip, at_base_depth(screen[2])?, at_base_depth(screen[3])?];
        Some(Self { constraint: constraint(axis), world, screen })
    }

    fn hit_distance(&self, point: Vec2) -> Option<f32> {
        let [start, tip, left, right] = self.screen;
        if (point - start).dot((tip - start).normalize()) < 12.0 {
            return None; // 轴心留给宿主的自由移动或普通选择。
        }
        let distance = segment_distance(point, start, tip)
            .min(segment_distance(point, tip, left)).min(segment_distance(point, tip, right));
        (distance <= PICK_PIXELS).then_some(distance)
    }
}

pub struct RotationRing {
    pub constraint: MoveConstraint,
    pub world: [Vec3; RING_SEGMENTS + 1],
    pub screen: [Vec2; RING_SEGMENTS + 1],
    pub edge_on: bool,
}

pub fn scale_handles(camera: GizmoCamera, origin: Vec3) -> [Option<ScaleHandle>; 3] {
    scale::ScaleGizmo::new(camera, origin, Mat3::IDENTITY, scale::ScaleMode::Axes)
        .map_or_else(|| std::array::from_fn(|_| None), |gizmo| gizmo.axes)
}

/// 摆放、骨骼和网格都用鼠标射线在世界轴上的最近点；端视轴拒绝放大浮点误差。
pub fn axis_scalar(ray: Ray3d, origin: Vec3, axis: MoveAxis) -> Option<f32> {
    let direction = axis.direction();
    let projection = direction.dot(*ray.direction);
    let denominator = 1.0 - projection * projection;
    if denominator <= 0.0001 {
        return None;
    }
    let relative = ray.origin - origin;
    let scalar = (direction.dot(relative) - projection * ray.direction.dot(relative)) / denominator;
    scalar.is_finite().then_some(scalar)
}

pub fn point_on_axis(ray: Ray3d, origin: Vec3, axis: MoveAxis) -> Option<Vec3> {
    Some(origin + axis.direction() * axis_scalar(ray, origin, axis)?)
}

/// 所有手柄都以按下时的平面求交；近平行或相机后方的落点不可采用。
pub fn point_on_plane(ray: Ray3d, origin: Vec3, normal: Vec3, min_cosine: f32) -> Option<Vec3> {
    let denominator = ray.direction.dot(normal);
    if denominator.abs() <= min_cosine { return None; }
    let distance = (origin - ray.origin).dot(normal) / denominator;
    (distance.is_finite() && distance >= 0.0).then(|| ray.get_point(distance))
}

/// 网格元素和骨骼可在轴心抓取视图平面，场景摆放另行提供坐标平面选择。
pub fn constraint_point(
    camera: GizmoCamera,
    cursor: Vec2,
    origin: Vec3,
    constraint: MoveConstraint,
) -> Option<Vec3> {
    let ray = camera.ray(cursor)?;
    if let Some(axis) = constraint.world_axis() {
        return point_on_axis(ray, origin, axis);
    }
    let normal = *camera.ray(Vec2::ZERO)?.direction;
    point_on_plane(ray, origin, normal, 0.0001)
}

/// 位移按宿主允许的轴吸附，建筑可传自己的网格步长，未参与的分量始终逐位保留。
pub fn translation_position(
    origin: Vec3, delta: Vec3, allows: impl Fn(MoveAxis) -> bool, mode: EditorSnapMode, step: f32,
) -> Option<Vec3> {
    let mut target = origin;
    for axis in MoveAxis::ALL.into_iter().filter(|&axis| allows(axis)) {
        let index = axis.index();
        target[index] = mode.coordinate(origin[index], origin[index] + delta[index], step)?;
    }
    target.is_finite().then_some(target)
}

fn translation_delta(
    camera: GizmoCamera, start: Vec2, current: Vec2, origin: Vec3, constraint: MoveConstraint,
    snapping: EditorSnapSettings, control: bool,
) -> Result<Vec3, String> {
    let point = |cursor| constraint_point(camera, cursor, origin, constraint);
    let (a, b) = point(start).zip(point(current)).ok_or("当前视角与约束轴平行，请调整视角")?;
    let delta = b - a;
    let snap = snapping.translation_snap(control, origin.to_array());
    if !snap.active() || delta == Vec3::ZERO { return Ok(delta); }
    translation_position(origin, delta, |axis| constraint.world_axis().is_none_or(|selected| axis == selected),
        snap.mode, snap.step()).map(|point| point - origin).ok_or_else(|| "移动坐标无效".into())
}

pub enum TransformDelta {
    Move(Vec3),
    Rotate { axis: Vec3, radians: f32 },
    Scale(f32),
}

/// 两个宿主以同一冻结相机和吸附相位计算手势；调用方仅将世界增量写回骨骼或所选顶点。
pub fn drag_delta(
    tool: MeshEditTool, camera: GizmoCamera, start: Vec2, cursor: Vec2, origin: Vec3,
    constraint: MoveConstraint, snapping: EditorSnapSettings, control: bool,
) -> Result<TransformDelta, String> {
    match tool {
        MeshEditTool::Move => translation_delta(camera, start, cursor, origin, constraint, snapping, control)
            .map(TransformDelta::Move),
        MeshEditTool::Scale => scale_factor(camera, start, cursor, origin, constraint, snapping, control)
            .map(TransformDelta::Scale),
        MeshEditTool::Rotate => {
            let (axis, radians) = rotation_delta(camera, start, cursor, origin, constraint)?;
            let step = if snapping.active(control) { snapping.rotation_degrees.to_radians() } else { 0.0 };
            let radians = snapped_rotation_delta(radians, 0.0, step);
            Ok(TransformDelta::Rotate { axis, radians })
        }
        MeshEditTool::Select => Err("选择工具没有变换手势".into()),
    }
}

/// 共用手柄线段与拾取几何；内容宿主只决定图层、悬停颜色和轮廓宽度。
pub fn handle_segments(
    tool: MeshEditTool,
    camera: GizmoCamera,
    origin: Vec3,
    mut line: impl FnMut(MoveConstraint, Vec3, Vec3),
) {
    match tool {
        MeshEditTool::Select => return,
        MeshEditTool::Move => {
            for arrow in move_arrows(camera, origin).into_iter().flatten() {
                let [start, tip, left, right] = arrow.world;
                for (a, b) in [(start, tip), (tip, left), (tip, right)] {
                    line(arrow.constraint, a, b);
                }
            }
        }
        MeshEditTool::Rotate => {
            for ring in rotation_rings(camera, origin).into_iter().flatten() {
                for points in ring.world.windows(2) {
                    line(ring.constraint, points[0], points[1]);
                }
            }
            return;
        }
        MeshEditTool::Scale => {
            if let Some(gizmo) = scale::ScaleGizmo::new(camera, origin, Mat3::IDENTITY, scale::ScaleMode::Axes) {
                gizmo.shapes(|target, shape| {
                    let Some(axis) = target.constraint() else { return };
                    match shape {
                        scale::ScaleShape::Center => if let Some([a, b, _, d]) = scale::center_frame(camera, origin) {
                            scale::center_segments(origin, (b - a) * 0.5, (d - a) * 0.5, |a, b| line(axis, a, b));
                        },
                        scale::ScaleShape::Line(a, b) => line(axis, a, b),
                        scale::ScaleShape::Quad(corners) => {
                            for i in 0..4 { line(axis, corners[i], corners[(i + 1) % 4]); }
                        }
                    }
                });
            }
            return;
        }
    }
    if let Some(corners) = camera.screen_square(origin, 6.0) {
        for side in 0..4 {
            line(MoveConstraint::View, corners[side], corners[(side + 1) % 4]);
        }
    }
}

/// 沿用对象缩放的指数拖动手感；单轴只取屏幕上的轴向分量，起点在中心也能立即操作。
pub fn scale_factor(
    camera: GizmoCamera,
    start: Vec2,
    current: Vec2,
    origin: Vec3,
    constraint: MoveConstraint,
    snapping: feathrise_editor_core::EditorSnapSettings,
    control: bool,
) -> Result<f32, String> {
    let step = if snapping.active(control) { snapping.scale_factor } else { 0.0 };
    let gesture = match constraint {
        MoveConstraint::View => scale::ScaleGesture::Handle(scale::ScaleTarget::Uniform),
        axis => scale::ScaleGesture::ScreenDelta(axis),
    };
    scale::drag_factor(camera, origin, Mat3::IDENTITY, start, current, gesture, step, (0.0001, 10000.0))
        .ok_or_else(|| "当前视角或缩放倍率无效".into())
}

fn constraint(axis: MoveAxis) -> MoveConstraint {
    match axis {
        MoveAxis::X => MoveConstraint::X,
        MoveAxis::Y => MoveConstraint::Y,
        MoveAxis::Z => MoveConstraint::Z,
    }
}

/// 三种内容在同一实际相机中使用相同长度、箭翼和端视退化门。
pub fn move_arrows(camera: GizmoCamera, origin: Vec3) -> [Option<MoveArrow>; 3] {
    let length = camera.handle_length(origin);
    MoveAxis::ALL.map(|axis| MoveArrow::new(camera, origin, axis, length?))
}

pub fn pick_move_axis(
    camera: GizmoCamera, origin: Vec3, cursor: Vec2, allows: impl Fn(MoveAxis) -> bool,
) -> Option<MoveAxis> {
    let length = camera.handle_length(origin)?;
    let point = cursor * camera.size * camera.inverse_scale;
    MoveAxis::ALL.into_iter().filter(|&axis| allows(axis)).filter_map(|axis| {
        Some((axis, MoveArrow::new(camera, origin, axis, length)?.hit_distance(point)?))
    }).min_by(|(_, a), (_, b)| a.total_cmp(b)).map(|(axis, _)| axis)
}

fn rotation_axis(camera: GizmoCamera, constraint: MoveConstraint) -> Option<Vec3> {
    constraint
        .axis()
        .or_else(|| camera.ray(Vec2::ZERO).map(|ray| *ray.direction))
}

impl RotationRing {
    /// 普通旋转保留侧视细环，只有水平朝向的对象则要求足够的投影厚度才能求得有效方向。
    pub fn new(camera: GizmoCamera, origin: Vec3, constraint: MoveConstraint, radius: f32, min_width: f32) -> Option<Self> {
        let axis = rotation_axis(camera, constraint)?;
        let seed = if axis.x.abs() < 0.9 { Vec3::X } else { Vec3::Y };
        let u = (seed - axis * axis.dot(seed)).try_normalize()?;
        let v = axis.cross(u).try_normalize()?;
        let logical = camera.size * camera.inverse_scale;
        let mut world = [Vec3::ZERO; RING_SEGMENTS + 1];
        let mut screen = [Vec2::ZERO; RING_SEGMENTS + 1];
        let mut min = Vec2::splat(f32::INFINITY);
        let mut max = Vec2::splat(f32::NEG_INFINITY);
        for index in 0..=RING_SEGMENTS {
            let angle = index as f32 / RING_SEGMENTS as f32 * std::f32::consts::TAU;
            world[index] = origin + (u * angle.cos() + v * angle.sin()) * radius;
            screen[index] = camera.project(world[index])? * logical;
            min = min.min(screen[index]);
            max = max.max(screen[index]);
        }
        // 面积/最长轴识别侧视，包括斜对角细线；只切换拖动算法，不能让整条轴突然消失。
        let center = camera.project(origin)? * logical;
        let twice_area: f32 = screen
            .windows(2)
            .map(|segment| (segment[0] - center).perp_dot(segment[1] - center))
            .sum();
        let major = (max - min).max_element();
        if major < 16.0 || (max - min).min_element() < min_width {
            return None;
        }
        Some(RotationRing {
            constraint,
            world,
            screen,
            edge_on: twice_area.abs() / major < 12.0,
        })
    }

    fn standard(camera: GizmoCamera, origin: Vec3, constraint: MoveConstraint, length: f32) -> Option<Self> {
        let radius = length * 0.9;
        let radius = if constraint == MoveConstraint::View { radius * 1.2 } else { radius };
        Self::new(camera, origin, constraint, radius, 0.0)
    }

    pub fn hit_distance(&self, point: Vec2, center: Vec2) -> Option<f32> {
        if !point.is_finite() || point.distance(center) < 12.0 { return None; }
        let distance = self.screen.windows(2).map(|edge| segment_distance(point, edge[0], edge[1]))
            .fold(f32::INFINITY, f32::min);
        (distance <= PICK_PIXELS).then_some(distance)
    }
}

/// XYZ环使用相同半径，视图环稍大；侧视收成细线时仍绘制和拾取，拖动改用屏幕切向。
pub fn rotation_rings(camera: GizmoCamera, origin: Vec3) -> [Option<RotationRing>; 4] {
    let length = camera.handle_length(origin);
    [MoveConstraint::X, MoveConstraint::Y, MoveConstraint::Z, MoveConstraint::View]
        .map(|constraint| RotationRing::standard(camera, origin, constraint, length?))
}

fn segment_distance(point: Vec2, a: Vec2, b: Vec2) -> f32 {
    let edge = b - a;
    if edge.length_squared() < 1e-6 {
        return f32::INFINITY;
    }
    point.distance(a + edge * ((point - a).dot(edge) / edge.length_squared()).clamp(0.0, 1.0))
}

/// 水平轮廓等编辑对象可以在同一套命中计算中排除不可移动的轴。
pub fn pick_move_handle(
    camera: GizmoCamera,
    origin: Vec3,
    cursor: Vec2,
    axis_enabled: impl Fn(MoveAxis) -> bool,
) -> Option<MoveConstraint> {
    if !cursor.is_finite() {
        return None;
    }
    let center = camera.project(origin)?;
    if ((cursor - center) * (camera.size * camera.inverse_scale)).abs().max_element() <= 7.0 {
        return Some(MoveConstraint::View);
    }
    pick_move_axis(camera, origin, cursor, axis_enabled).map(constraint)
}

pub fn pick_transform_handle(
    tool: MeshEditTool,
    camera: GizmoCamera,
    origin: Vec3,
    cursor: Vec2,
) -> Option<MoveConstraint> {
    if !cursor.is_finite() {
        return None;
    }
    match tool {
        MeshEditTool::Select => None,
        MeshEditTool::Move => pick_move_handle(camera, origin, cursor, |_| true),
        MeshEditTool::Rotate => {
            let point = cursor * (camera.size * camera.inverse_scale);
            let center = camera.logical_point(origin)?;
            rotation_rings(camera, origin).into_iter().flatten()
                .filter_map(|ring| Some((ring.constraint, ring.hit_distance(point, center)?)))
                .min_by(|(_, a), (_, b)| a.total_cmp(b)).map(|(axis, _)| axis)
        }
        MeshEditTool::Scale => scale::ScaleGizmo::new(camera, origin, Mat3::IDENTITY, scale::ScaleMode::Axes)?
            .pick(camera, cursor)?.constraint(),
    }
}

/// 正常视角在冻结的世界平面求有向角；侧视改用屏幕切向，避免求交退化。
pub fn rotation_delta(
    camera: GizmoCamera,
    start: Vec2,
    current: Vec2,
    origin: Vec3,
    constraint: MoveConstraint,
) -> Result<(Vec3, f32), String> {
    let length = camera.handle_length(origin).ok_or("无法计算旋转半径")?;
    let ring = RotationRing::standard(camera, origin, constraint, length)
        .ok_or("旋转环越过裁剪面，请调整视角后重试")?;
    let axis = rotation_axis(camera, constraint).ok_or("无法计算旋转轴")?;
    if !start.is_finite() || !current.is_finite() {
        return Err("旋转指针不在有效视口内".into());
    }
    let center = camera.project(origin).ok_or("旋转中心不在有效视口内")?;
    let logical = camera.size * camera.inverse_scale;
    if ((start - center) * logical).length() < 8.0 {
        return Err("指针过于接近旋转轴心".into());
    }
    if ring.edge_on {
        // 射线与旋转平面近平行时求交会失效或跳角。冻结相机前侧的切向，
        // 按72逻辑像素一弧度连续拖动；即使环完全重合为直线，也能操作该轴。
        let view = camera.ray(center).ok_or("无法计算旋转视线")?;
        let tangent = axis
            .cross(-*view.direction)
            .try_normalize()
            .ok_or("无法计算旋转切向")?;
        let radius = length * 0.9;
        let tip = camera
            .project(origin + tangent * radius)
            .ok_or("旋转切向越过裁剪面")?;
        let direction = ((tip - center) * logical)
            .try_normalize()
            .ok_or("无法计算旋转切向")?;
        let radians = ((current - start) * logical).dot(direction) / 72.0;
        return if radians.is_finite() {
            Ok((axis, radians))
        } else {
            Err("旋转角度不是有限数值".into())
        };
    }
    let point = |cursor| -> Result<Vec3, String> {
        let ray = camera.ray(cursor).ok_or("旋转指针不在有效视口内")?;
        point_on_plane(ray, origin, axis, 0.02).map(|point| point - origin)
            .ok_or_else(|| "旋转平面接近端视或位于相机后方".into())
    };
    if ((current - center) * logical).length() < 8.0 {
        return Err("指针过于接近旋转轴心".into());
    }
    let a = point(start)?;
    let b = point(current)?;
    let radians = angle_between_on_axis(axis, a, b).ok_or("指针过于接近旋转轴心")?;
    Ok((axis, radians))
}

/// 围绕实际旋转轴的有向角，水平朝向与任意姿势都使用右手定则。
pub fn angle_between_on_axis(axis: Vec3, from: Vec3, to: Vec3) -> Option<f32> {
    let from = (from - axis * from.dot(axis)).try_normalize()?;
    let to = (to - axis * to.dot(axis)).try_normalize()?;
    let angle = axis.dot(from.cross(to)).atan2(from.dot(to));
    angle.is_finite().then_some(angle)
}

/// 普通旋转按本笔转角吸附；需对齐绝对朝向的物体传入原角度作为基准。
pub fn snapped_rotation_delta(delta: f32, before: f32, step: f32) -> f32 {
    if step.is_finite() && step > 0.0 { ((before + delta) / step).round() * step - before } else { delta }
}

pub const SCALE_DOUBLE_LOGICAL_PIXELS: f32 = 120.0; // 拖动120逻辑像素翻倍，指数变化兼顾小模型精调。

pub fn group_scale_factor(logical_delta: Vec2, step: f32, minimum: f32, maximum: f32) -> Option<f32> {
    if !logical_delta.is_finite() { return None; }
    let exponent = ((logical_delta.x - logical_delta.y) / SCALE_DOUBLE_LOGICAL_PIXELS).clamp(-30.0, 30.0);
    constrain_scale_factor(2.0_f32.powf(exponent), step, minimum, maximum)
}

pub fn constrain_scale_factor(mut factor: f32, step: f32, minimum: f32, maximum: f32) -> Option<f32> {
    if !factor.is_finite() || !minimum.is_finite() || !maximum.is_finite()
        || minimum <= 0.0 || maximum < minimum { return None; }
    if step.is_finite() && step > 0.0 { factor = (factor / step).round() * step; }
    Some(factor.clamp(minimum, maximum))
}
