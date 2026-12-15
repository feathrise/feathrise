//! 建模手势的屏幕参数到受检拓扑配方；每次从冻结的before求完整结果，避免累计舍入。

use super::{geometry::*, selection::MeshSelection, topology_ops, types::*};
use crate::viewport::placement_move::{MoveAxis, MoveSample, handle_point, scale_drag_factor};
use bevy::{math::{DQuat, DVec3}, prelude::*};
use feathrise_editor_animation_model::gizmo::{drag_delta, scale::{self, ScaleGesture}, TransformDelta};
use feathrise_scene_content::ScenePlacementRecord;

/// 指针与手柄先求世界空间变换，再由场景或原生网格各自回写，保证两种入口手感一致。
#[derive(Clone, Copy)]
pub(super) enum ElementTransform {
    Move(Vec3),
    Rotate { origin: Vec3, axis: Vec3, radians: f32 },
    Scale { origin: Vec3, axes: Vec3, factor: f32 },
}

/// 来源图元中实际受手势影响的顶点，以及同一个局部线性变换。
#[derive(Clone)]
pub(super) struct NativePositionTransform {
    pub local_linear: Mat3,
    pub affected: Vec<u32>,
    pub mirrored: Vec<u32>,
    pub weighted: Vec<(u32, Mat3)>,
}

impl NativePositionTransform {
    pub(super) fn edit(&self, primitive: usize) -> feathrise_editor_animation_model::data::PrimitivePositionTransform<'_> {
        feathrise_editor_animation_model::data::PrimitivePositionTransform {
            primitive, local_linear: self.local_linear, affected: &self.affected, mirrored: &self.mirrored, weighted: &self.weighted,
        }
    }
}

/// 原生源顶点保持图元/角身份，几何选区通过映射传播到接缝两侧。
/// 只将世界位移逆变换为局部增量，未选点原样保留，避免无意义的浮点往返。
pub(super) fn native_positions(
    primitives: &[(Vec<Vec3>, Vec<u32>)],
    mesh: &WorldMesh,
    selected: &MeshSelection,
    world: Mat4,
    transform: ElementTransform,
    weights: &[f32],
) -> Result<(Vec<Vec<Vec3>>, Vec<NativePositionTransform>), String> {
    let source = mesh.source_vertices().ok_or("当前工作网格不是原生图元")?;
    let count = primitives.iter().try_fold(0_usize, |count, (points, _)| count.checked_add(points.len()))
        .ok_or("原生顶点数量超出范围")?;
    if source.len() != count { return Err("原生图元与工作网格的来源不一致".into()); }
    if selected.iter().any(|index| index >= mesh.vertices.len()) { return Err("顶点选择已经超出当前拓扑".into()); }
    if !world.is_finite() { return Err("网格节点的世界变换无效".into()); }
    let inverse = world.inverse();
    if !inverse.is_finite() { return Err("网格节点变换不可逆".into()); }
    let world_linear = Mat3::from_mat4(world);
    let inverse_linear = Mat3::from_mat4(inverse);
    let linear = match transform {
        ElementTransform::Move(_) => Mat3::IDENTITY,
        ElementTransform::Rotate { axis, radians, .. } => {
            Mat3::from_quat(Quat::from_axis_angle(axis.try_normalize().ok_or("旋转轴无效")?, radians))
        }
        ElementTransform::Scale { axes, factor, .. } => Mat3::from_diagonal(Vec3::ONE + axes * (factor - 1.0)),
    };
    // 局部方向不能从点位差猜测，尤其缩放轴垂直于基础平面时点位完全不变。
    let local_linear = if linear == Mat3::IDENTITY { Mat3::IDENTITY }
        else { inverse_linear * linear * world_linear };
    if !local_linear.is_finite() || !local_linear.inverse().is_finite() { return Err("元素方向变换无效".into()); }
    enum PreparedTransform {
        Move(DVec3),
        Rotate { origin: DVec3, axis: Vec3, radians: f32, rotation: DQuat },
        Scale { origin: DVec3, factors: DVec3 },
    }
    let transform = match transform {
        ElementTransform::Move(delta) if delta.is_finite() => PreparedTransform::Move(delta.as_dvec3()),
        ElementTransform::Rotate { origin, axis, radians } if origin.is_finite() && radians.is_finite() => {
            let axis = axis.try_normalize().ok_or("旋转轴无效")?;
            PreparedTransform::Rotate { origin: origin.as_dvec3(), axis, radians,
                rotation: DQuat::from_axis_angle(axis.as_dvec3(), f64::from(radians)) }
        }
        ElementTransform::Scale { origin, axes, factor }
            if origin.is_finite() && axes.is_finite() && factor.is_finite() && factor > 0.0 => {
            PreparedTransform::Scale { origin: origin.as_dvec3(), factors: DVec3::ONE + axes.as_dvec3() * f64::from(factor - 1.0) }
        }
        _ => return Err("元素变换不是有效有限值".into()),
    };
    let mut offset = 0;
    let mut result = Vec::with_capacity(primitives.len());
    let mut transforms = Vec::with_capacity(primitives.len());
    for (points, _) in primitives {
        let mut output = Vec::with_capacity(points.len());
        let mut affected = Vec::new();
        let mut weighted = Vec::new();
        for (index, &point) in points.iter().enumerate() {
            let vertex = source[offset + index];
            let after = if selected.contains(vertex) {
                let id = u32::try_from(index).map_err(|_| "原顶点索引超出 GLB 范围")?;
                let weight = super::proportional::factor(weights, vertex);
                let w = f64::from(weight);
                if weight == 1.0 { affected.push(id); }
                // 手柄中心来自静置显示点，但写入的 POSITION 必须变换基础点；形态方向由同一事务另行变换。
                let position = world.transform_point3(point).as_dvec3();
                let delta = match &transform {
                    PreparedTransform::Move(delta) if weight != 1.0 => {
                        weighted.push((id, Mat3::IDENTITY));
                        *delta * w
                    }
                    PreparedTransform::Rotate { origin, axis, radians, .. } if weight != 1.0 => {
                        // 衰减旋转角而不是在旋转前后两点间线性插值，避免大角度旋转时塌陷。
                        let q = DQuat::from_axis_angle(axis.as_dvec3(), f64::from(*radians) * w);
                        weighted.push((id, inverse_linear * Mat3::from_quat(q.as_quat()) * world_linear));
                        q * (position - *origin) - (position - *origin)
                    }
                    PreparedTransform::Scale { origin, factors } if weight != 1.0 => {
                        let change = (*factors - DVec3::ONE) * w;
                        weighted.push((id, inverse_linear * Mat3::from_diagonal((DVec3::ONE + change).as_vec3()) * world_linear));
                        (position - *origin) * change
                    }
                    PreparedTransform::Move(delta) => *delta,
                    PreparedTransform::Rotate { origin, rotation, .. } => *rotation * (position - *origin) - (position - *origin),
                    PreparedTransform::Scale { origin, factors } => (position - *origin) * (*factors - DVec3::ONE),
                };
                if delta == DVec3::ZERO { point } else { point + inverse.transform_vector3(delta.as_vec3()) }
            } else {
                point
            };
            if !after.is_finite() { return Err("元素变换产生了无效坐标".into()); }
            output.push(after);
        }
        result.push(output);
        transforms.push(NativePositionTransform { local_linear, affected, mirrored: Vec::new(), weighted });
        offset += points.len();
    }
    Ok((result, transforms))
}

pub(super) fn operation_label(movement: &ElementMove) -> &'static str {
    movement
        .topology
        .map_or_else(|| movement.tool.label(), TopologyOperation::label)
}

pub(super) fn topology_preview(
    movement: &ElementMove,
    mesh: &WorldMesh,
    kind: MeshElementKind,
    cursor: Vec2,
    control: bool,
) -> Result<ScenePlacementRecord, String> {
    let operation = movement.topology.ok_or("当前不是拓扑操作")?;
    let before = movement.before.scene()?;
    if let TopologyOperation::Shape(edit) = operation {
        let distance = if edit == ShapeEdit::MergeByDistance { merge_distance(movement, cursor, control)? } else { 0.0 };
        return topology_ops::shape_record(before, edit, kind, &movement.selected_elements, distance, movement.author_world);
    }
    let start = movement.start_cursor.unwrap_or(cursor);
    let pixels = (cursor - start) * movement.camera.size * movement.camera.inverse_scale;
    match operation {
        TopologyOperation::Shape(_) | TopologyOperation::Sculpt(_) | TopologyOperation::Slide => unreachable!("固定命令和笔刷已在前面处理"),
        TopologyOperation::Extrude { normal } => {
            let distance = extrusion_distance(movement, cursor, control, normal)?;
            let faces = super::symmetry::extrusion_selection(movement, mesh)?;
            topology_ops::extrude_record(before, &faces, distance, movement.author_world)
        }
        TopologyOperation::Inset => {
            topology_ops::inset_record_in(before, kind, &movement.selected_elements,
                topology_width(movement, mesh, cursor, control)?, movement.author_world)
        }
        TopologyOperation::Bevel => {
            topology_ops::bevel_record_in(before, kind, &movement.selected_elements,
                topology_width(movement, mesh, cursor, control)?, movement.author_world)
        }
        TopologyOperation::LoopCut => topology_ops::loop_cut_record_in(
            before,
            kind,
            &movement.selected_elements,
            (0.5 + pixels.x / 200.0).clamp(0.05, 0.95),
            movement.author_world,
        ),
        TopologyOperation::Knife => {
            let (a, normal) = knife_plane(movement, cursor)?;
            topology_ops::knife_record_in(before, a, normal, movement.author_world)
        }
        TopologyOperation::Subdivide(_) | TopologyOperation::JoinTriangles(_) => unreachable!("由拓扑参数面板刷新"),
    }
}

/// 场景与原生面共用同一个屏幕手势、世界距离和吸附规则。
fn extrusion_distance(movement: &ElementMove, cursor: Vec2, control: bool, normal: Vec3) -> Result<f32, String> {
    let start = movement.start_cursor.unwrap_or(cursor);
    let pixels = (cursor - start) * movement.camera.size * movement.camera.inverse_scale;
    let handle = movement.camera.handle_length(movement.origin).ok_or("操作中心不在有效视口内")?;
    let mut distance = if let (Some(a), Some(b)) = (
        movement.camera.project(movement.origin), movement.camera.project(movement.origin + normal * handle),
    ) {
        let axis = (b - a) * movement.camera.size * movement.camera.inverse_scale;
        if axis.length() >= 12.0 { pixels.dot(axis.normalize()) / axis.length() * handle }
        else { pixels.x / 80.0 * handle }
    } else { return Err("挤出方向越过相机裁剪面".into()); };
    if movement.snapping.active(control) {
        distance = (distance / movement.snapping.translation_meters).round() * movement.snapping.translation_meters;
    }
    Ok(distance)
}

/// 与环切共用逻辑像素。Ctrl 按 10% 吸附，终点留在相邻边内，防止整圈塌缩。
pub(super) fn slide_factor(movement: &ElementMove, cursor: Vec2, control: bool) -> f32 {
    if let Some(factor) = movement.parameter { return factor; }
    let pixels = (cursor - movement.start_cursor.unwrap_or(cursor)) * movement.camera.size * movement.camera.inverse_scale;
    let factor = pixels.x / 100.;
    (if control { (factor * 10.).round() / 10. } else { factor }).clamp(-0.99, 0.99)
}

/// 焊接容差按世界米制调节。起点只处理重合点，水平移动与现有建模手柄同尺度。
pub(super) fn merge_distance(movement: &ElementMove, cursor: Vec2, control: bool) -> Result<f32, String> {
    if let Some(distance) = movement.parameter { return Ok(distance); }
    let start = movement.start_cursor.unwrap_or(cursor);
    let pixels = (cursor - start) * movement.camera.size * movement.camera.inverse_scale;
    let handle = movement.camera.handle_length(movement.origin).ok_or("合并中心不在有效视口内")?;
    let mut distance = (pixels.x / 80.0 * handle).max(0.0);
    if movement.snapping.active(control) {
        let step = movement.snapping.translation_meters;
        distance = (distance / step).round() * step;
    }
    Ok(distance)
}

fn topology_width(movement: &ElementMove, mesh: &WorldMesh, cursor: Vec2, control: bool) -> Result<f32, String> {
    let start = movement.start_cursor.unwrap_or(cursor);
    let pixels = (cursor - start) * movement.camera.size * movement.camera.inverse_scale;
    let handle = movement.camera.handle_length(movement.origin).ok_or("操作中心不在有效视口内")?;
    let edge = mesh
        .edges()
        .iter()
        .map(|&[a, b]| mesh.vertices[a].distance(mesh.vertices[b]))
        .fold(f32::INFINITY, f32::min);
    // 场景存档按半毫米量化；GLB 允许更小尺寸，默认宽度不能强行抬到一毫米。
    let base = (edge * 0.12).min(1.0);
    let base = if matches!(movement.before, MeshDraft::Scene(_)) { base.max(0.001) } else { base };
    let mut width = base + pixels.x / 80.0 * handle;
    if movement.snapping.active(control) {
        let step = movement.snapping.translation_meters;
        width = (width / step).round() * step;
    }
    Ok(width)
}

fn knife_plane(movement: &ElementMove, cursor: Vec2) -> Result<(Vec3, Vec3), String> {
    let start = movement.start_cursor.unwrap_or(cursor);
    let pixels = (cursor - start) * movement.camera.size * movement.camera.inverse_scale;
    if pixels.length() < 8.0 { return Err("在视口拖出切割线，再确认；Esc取消".into()); }
    let a = constraint_point(movement.camera, start, movement.origin, MoveConstraint::View)
        .ok_or("切割起点无效")?;
    let b = constraint_point(movement.camera, cursor, movement.origin, MoveConstraint::View)
        .ok_or("切割终点无效")?;
    let ray = movement.camera.ray(start).ok_or("切割视图无效")?;
    let normal = (b - a).cross(*ray.direction).try_normalize().ok_or("切割线退化")?;
    Ok((a, normal))
}

pub(super) fn pointer_preview(
    movement: &ElementMove,
    mesh: &WorldMesh,
    kind: MeshElementKind,
    cursor: Vec2,
    control: bool,
    cancel: &std::sync::atomic::AtomicBool,
) -> Result<(MeshDraft, Option<(std::sync::Arc<WorldMesh>, MeshSelection)>), String> {
    if let Some(operation) = movement.topology {
        if let TopologyOperation::Slide = operation {
            let factor = slide_factor(movement, cursor, control);
            let (affected, delta) = super::loops::slide(mesh, &movement.selected_elements, factor, cancel)?;
            return super::sculpt::displaced_draft(movement, mesh, &affected, &delta).map(|draft| (draft, None));
        }
        if let TopologyOperation::Sculpt(brush) = operation {
            return super::sculpt::preview(movement, mesh, kind, brush, cursor).map(|draft| (draft, None));
        }
        if let MeshDraft::Native { source, .. } = &movement.before {
            let morph_offsets = source.morph_offsets.as_deref().map(Vec::as_slice);
            let result = match operation {
                TopologyOperation::Shape(edit) => {
                    let distance = if edit == ShapeEdit::MergeByDistance { merge_distance(movement, cursor, control)? } else { 0.0 };
                    let mut result = topology_ops::shape_native_checked(&source.primitives, mesh, source.world, edit, kind,
                        &movement.selected_elements, distance, morph_offsets, cancel)?;
                    if edit == ShapeEdit::SubdivisionSurface { result.selected = result.mesh.all(kind); }
                    Some(result)
                }
                TopologyOperation::Extrude { normal } => topology_ops::extrude_native(
                    &source.primitives, mesh, source.world, &super::symmetry::extrusion_selection(movement, mesh)?,
                    extrusion_distance(movement, cursor, control, normal)?,
                    morph_offsets)?,
                TopologyOperation::Knife => {
                    let (origin, normal) = knife_plane(movement, cursor)?;
                    topology_ops::knife_native(&source.primitives, mesh, source.world, origin, normal, morph_offsets)?
                }
                TopologyOperation::Inset => topology_ops::inset_native(&source.primitives, mesh, source.world,
                    kind, &movement.selected_elements, topology_width(movement, mesh, cursor, control)?, morph_offsets)?,
                TopologyOperation::Bevel => topology_ops::bevel_native(&source.primitives, mesh, source.world,
                    kind, &movement.selected_elements, topology_width(movement, mesh, cursor, control)?, morph_offsets)?,
                TopologyOperation::LoopCut => {
                    let start = movement.start_cursor.unwrap_or(cursor);
                    let pixels = (cursor - start) * movement.camera.size * movement.camera.inverse_scale;
                    topology_ops::loop_cut_native(&source.primitives, mesh, source.world, kind,
                        &movement.selected_elements, (0.5 + pixels.x / 200.0).clamp(0.05, 0.95), morph_offsets)?
                }
                _ => return Err("当前 GLB 拓扑操作尚未接入".into()),
            };
            let Some(result) = result else {
                return Ok((movement.before.clone(), None));
            };
            let scene_topology_edits = source.scene_topology_edits(&result.primitives)?;
            return Ok((MeshDraft::Native { source: source.clone(), positions: None, transforms: None,
                scene_edits: None, topology: Some(result.primitives), scene_topology_edits },
                Some((result.mesh, result.selected))));
        }
        return topology_preview(movement, mesh, kind, cursor, control).map(|draft| (MeshDraft::Scene(draft), None));
    }
    let (mask, weights) = movement.proportional.influence(mesh, &movement.selected_vertices)?;
    let selected = &mask;
    let transform = pointer_transform(movement, cursor, control)?;
    match &movement.before {
        MeshDraft::Scene(before) => match transform {
            ElementTransform::Move(delta) => translated_record_in(before, selected, delta, movement.author_world, &weights),
            ElementTransform::Rotate { origin, axis, radians } => rotated_record_in(before, selected, origin, axis, radians, movement.author_world, &weights),
            ElementTransform::Scale { origin, axes, factor } => scaled_record_in(before, selected, origin, axes, factor, movement.author_world, &weights),
        }.and_then(|draft| super::symmetry::sync_scene(movement, before, draft, selected))
            .map(|draft| (MeshDraft::Scene(draft), None)),
        MeshDraft::Native { source, .. } => {
            let (positions, transforms) = source.transform(mesh, selected, transform, &weights)?;
            native_draft(source, positions, transforms, movement.symmetry_x).map(|draft| (draft, None))
        }
    }
}

pub(super) fn native_draft(
    source: &std::sync::Arc<super::native_source::NativeSource>, mut positions: Vec<Vec<Vec3>>,
    mut transforms: Vec<NativePositionTransform>, symmetry_x: bool,
) -> Result<MeshDraft, String> {
    if symmetry_x {
        super::symmetry::sync_native(source, &mut positions, &mut transforms)?;
    }
    // 在计算候选的后台任务中判断空操作，避免为没有变化的草稿增加一笔历史。
    let changed = positions.iter().zip(source.primitives.iter()).any(|(after, (before, _))| after != before)
        || transforms.iter().enumerate().any(|(p, part)| part.edit(p).changes_frames());
    let scene_edits = if changed { source.scene_edits(&positions, &transforms)? } else { None };
    Ok(MeshDraft::Native { source: source.clone(), positions: changed.then(|| std::sync::Arc::new(positions)),
        transforms: changed.then(|| std::sync::Arc::new(transforms)),
        scene_edits, topology: None, scene_topology_edits: None })
}

pub(super) fn pointer_transform(
    movement: &ElementMove,
    cursor: Vec2,
    control: bool,
) -> Result<ElementTransform, String> {
    let start = movement.start_cursor.ok_or("操作起点无效")?;
    let camera = movement.camera;
    let origin = movement.origin;
    let constraint = movement.constraint;
    let snapping = movement.snapping;
    let handle = movement.active_handle();
    let translation = || -> Result<Vec3, String> {
        if let Some(handle) = handle {
            let point = camera.ray(start).and_then(|ray| handle_point(ray, origin, handle));
            let snap = snapping.translation_snap(control, origin.to_array());
            return point.and_then(|point| MoveSample::new(camera, origin, handle, start, cursor)?
                .translation(origin, point, handle, snap))
                .map(|position| position - origin).ok_or_else(|| "无法投影到移动手柄".into());
        }
        gizmo_translation(movement, start, cursor, control)
    };
    if movement.tool == MeshEditTool::Move {
        return Ok(ElementTransform::Move(translation()?));
    }
    if movement.tool == MeshEditTool::Scale {
        let step = if snapping.active(control) { snapping.scale_factor } else { 0.0 };
        let bounds = (0.0001, 10000.0);
        let (axes, factor) = if let Some(handle) = handle {
            let axes = Vec3::from_array(MoveAxis::ALL.map(|axis| u8::from(handle.scales_axis(axis)) as f32));
            (axes, scale_drag_factor(camera, origin, Mat3::IDENTITY, start, cursor, handle, step, bounds))
        } else {
            (constraint.axis().unwrap_or(Vec3::ONE),
                scale::drag_factor(*camera, origin, Mat3::IDENTITY, start, cursor,
                    ScaleGesture::ScreenDelta(constraint), step, bounds))
        };
        let factor = factor.ok_or("当前视角或缩放倍率无效")?;
        return Ok(ElementTransform::Scale { origin, axes, factor });
    }
    match drag_delta(movement.tool, *camera, start, cursor, origin, constraint, snapping, control)? {
        TransformDelta::Rotate { axis, radians } => Ok(ElementTransform::Rotate { origin, axis, radians }),
        _ => unreachable!("移动和缩放已通过公共手柄采样"),
    }
}

fn gizmo_translation(movement: &ElementMove, start: Vec2, cursor: Vec2, control: bool) -> Result<Vec3, String> {
    let TransformDelta::Move(delta) = drag_delta(movement.tool, *movement.camera, start, cursor,
        movement.origin, movement.constraint, movement.snapping, control)? else {
        unreachable!("平移仅用于移动工具");
    };
    Ok(delta)
}

#[cfg(test)]
mod native_tests {
    use super::*;

    #[test]
    fn world_transform_updates_each_source_corner_of_the_selected_seam() {
        let primitives = vec![
            (vec![Vec3::ZERO, Vec3::X, Vec3::Y], vec![0, 1, 2]),
            (vec![Vec3::X, Vec3::new(1.0, 1.0, 0.0), Vec3::Y], vec![0, 1, 2]),
        ];
        let world = Mat4::from_scale_rotation_translation(
            Vec3::new(2.0, 3.0, 1.0), Quat::from_rotation_z(0.4), Vec3::new(5.0, 6.0, 7.0),
        );
        let mesh = native_world_mesh(&primitives, world).unwrap();
        let vertex = mesh.source_vertices().unwrap()[1];
        assert_eq!(vertex, mesh.source_vertices().unwrap()[3]);
        let selected = MeshSelection::single(vertex);
        let delta = Vec3::new(0.25, -0.125, 0.5);
        let result = native_positions(&primitives, &mesh, &selected, world, ElementTransform::Move(delta), &[]).unwrap();
        let expected = Vec3::X + world.inverse().transform_vector3(delta);
        assert!(result.0[0][1].distance(expected) < 1e-6);
        assert_eq!(result.0[0][1], result.0[1][0], "接缝两侧必须一起移动");
        assert_eq!(result.0[0][0], primitives[0].0[0]);
        assert_eq!(result.0[1][2], primitives[1].0[2]);
    }

    #[test]
    fn zero_motion_preserves_exact_source_floats_and_invalid_transform_fails() {
        let primitive = (vec![Vec3::new(0.000_123, 0.2, 0.3), Vec3::X, Vec3::Y], vec![0, 1, 2]);
        let world = Mat4::from_scale_rotation_translation(Vec3::splat(0.5), Quat::from_rotation_x(0.7), Vec3::splat(20.0));
        let mesh = native_world_mesh(std::slice::from_ref(&primitive), world).unwrap();
        let selected = MeshSelection::all(3);
        let result = native_positions(std::slice::from_ref(&primitive), &mesh, &selected, world,
            ElementTransform::Move(Vec3::ZERO), &[]).unwrap();
        assert_eq!(result.0[0], primitive.0);
        assert!(native_positions(&[primitive], &mesh, &selected, Mat4::ZERO,
            ElementTransform::Move(Vec3::X), &[]).is_err());
    }

    #[test]
    fn proportional_rotation_preserves_radius_and_supplies_the_same_morph_matrix() {
        let primitive = (vec![Vec3::ZERO, Vec3::X, Vec3::Y], vec![0, 1, 2]);
        let mesh = native_world_mesh(std::slice::from_ref(&primitive), Mat4::IDENTITY).unwrap();
        let (positions, transforms) = native_positions(std::slice::from_ref(&primitive), &mesh,
            &MeshSelection::all(3), Mat4::IDENTITY,
            ElementTransform::Rotate { origin: Vec3::ZERO, axis: Vec3::Z, radians: std::f32::consts::FRAC_PI_2 },
            &[1.0, 0.5, 1.0]).unwrap();
        let expected = Vec3::new(1.0, 1.0, 0.0).normalize();
        assert!(positions[0][1].distance(expected) < 1e-6);
        assert_eq!(transforms[0].affected, [0, 2]);
        let [(index, matrix)] = transforms[0].weighted.as_slice() else { panic!("缺失衰减方向矩阵"); };
        assert_eq!(*index, 1);
        assert!((*matrix * Vec3::X).distance(expected) < 1e-6);
    }

    #[test]
    fn normal_axis_scale_preserves_positions_but_reports_morph_direction_transform() {
        let primitive = (vec![Vec3::ZERO, Vec3::X, Vec3::Y], vec![0, 1, 2]);
        let mesh = native_world_mesh(std::slice::from_ref(&primitive), Mat4::IDENTITY).unwrap();
        let (positions, transforms) = native_positions(std::slice::from_ref(&primitive), &mesh,
            &MeshSelection::all(3), Mat4::IDENTITY,
            ElementTransform::Scale { origin: Vec3::ZERO, axes: Vec3::Z, factor: 2.0 }, &[]).unwrap();
        assert_eq!(positions[0], primitive.0);
        assert_eq!(transforms[0].affected, [0, 1, 2]);
        assert_eq!(transforms[0].local_linear * Vec3::Z, Vec3::Z * 2.0);
    }
}
