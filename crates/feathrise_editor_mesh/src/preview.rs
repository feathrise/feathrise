//! 从冻结的手势和独立工作网格计算一次候选，不直接改文档、实例或画布。
use bevy::prelude::*;
use feathrise_editor_animation_model::gizmo::{
    MoveAxis, MoveConstraint, MeshEditTool, TransformDelta, constraint_point, drag_delta,
    handles::{MoveSample, handle_point, scale_drag_factor}, scale::{self, ScaleGesture},
};
use feathrise_editor_mesh_model::{
    ElementTransform, MeshElementKind, NativePositionTransform, ShapeEdit,
    brush::{BrushOperations, Stroke}, check_cancel, geometry::WorldMesh,
    gesture::{Gesture, merge_distance, slide_factor}, preview::{PreviewChange, PreviewSource},
    selection::MeshSelection, tools::{SculptBrush, TopologyOperation},
};
use std::sync::atomic::AtomicBool;

mod snapping;

fn loop_factor(movement: &Gesture, cursor: Vec2) -> f32 {
    let pixels = (cursor - movement.start_cursor.unwrap_or(cursor)) * movement.camera.size * movement.camera.inverse_scale;
    (0.5 + pixels.x / 200.0).clamp(0.05, 0.95)
}


/// 场景与原生面共用同一个屏幕手势、世界距离和吸附规则。
fn extrusion_distance(movement: &Gesture, cursor: Vec2, control: bool, normal: Vec3) -> Result<f32, String> {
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

fn topology_width(movement: &Gesture, mesh: &WorldMesh, cursor: Vec2, control: bool) -> Result<f32, String> {
    let start = movement.start_cursor.unwrap_or(cursor);
    let pixels = (cursor - start) * movement.camera.size * movement.camera.inverse_scale;
    let handle = movement.camera.handle_length(movement.origin).ok_or("操作中心不在有效视口内")?;
    let edge = mesh
        .edges()
        .iter()
        .map(|&[a, b]| mesh.vertices[a].distance(mesh.vertices[b]))
        .fold(f32::INFINITY, f32::min);
    let base = (edge * 0.12).min(1.0);
    let mut width = base + pixels.x / 80.0 * handle;
    if movement.snapping.active(control) {
        let step = movement.snapping.translation_meters;
        width = (width / step).round() * step;
    }
    Ok(width)
}

fn knife_plane(movement: &Gesture, cursor: Vec2) -> Result<(Vec3, Vec3), String> {
    let start = movement.start_cursor.unwrap_or(cursor);
    let pixels = (cursor - start) * movement.camera.size * movement.camera.inverse_scale;
    if pixels.length() < 8.0 { return Err("在视口拖出切割线，再确认；Esc取消".into()); }
    let a = constraint_point(*movement.camera, start, movement.origin, MoveConstraint::View)
        .ok_or("切割起点无效")?;
    let b = constraint_point(*movement.camera, cursor, movement.origin, MoveConstraint::View)
        .ok_or("切割终点无效")?;
    let ray = movement.camera.ray(start).ok_or("切割视图无效")?;
    let normal = (b - a).cross(*ray.direction).try_normalize().ok_or("切割线退化")?;
    Ok((a, normal))
}

fn pointer_transform(
    movement: &Gesture,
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
        let factors = Vec3::select(axes.cmpeq(Vec3::ONE), Vec3::splat(factor), Vec3::ONE);
        return Ok(ElementTransform::Scale { origin, factors });
    }
    match drag_delta(movement.tool, *camera, start, cursor, origin, constraint, snapping, control)? {
        TransformDelta::Rotate { axis, radians } => Ok(ElementTransform::Rotate { origin, axis, radians }),
        _ => unreachable!("移动和缩放已通过公共手柄采样"),
    }
}

fn gizmo_translation(movement: &Gesture, start: Vec2, cursor: Vec2, control: bool) -> Result<Vec3, String> {
    let TransformDelta::Move(delta) = drag_delta(movement.tool, *movement.camera, start, cursor,
        movement.origin, movement.constraint, movement.snapping, control)? else {
        unreachable!("平移仅用于移动工具");
    };
    Ok(delta)
}

pub(super) fn pointer_preview(
    source: &PreviewSource<'_>,
    movement: &Gesture,
    mesh: &WorldMesh,
    kind: MeshElementKind,
    cursor: Vec2,
    control: bool,
    cancel: &std::sync::atomic::AtomicBool,
) -> Result<PreviewChange, String> {
    let ops = crate::OPERATIONS;
    if let Some(operation) = movement.topology {
        if let TopologyOperation::Slide = operation {
            let factor = slide_factor(movement, cursor, control);
            let (affected, delta) = (ops.brush.slide)(mesh, &movement.selected_elements, factor, cancel)?;
            return displaced_draft(source, movement, mesh, &affected, &delta, cancel);
        }
        if let TopologyOperation::Sculpt(brush) = operation {
            return preview(ops.brush, source, movement, mesh, kind, brush, cursor, cancel);
        }
        let morph_offsets = source.geometry.offsets;
        let result = match operation {
            TopologyOperation::Shape(edit) => {
                let distance = if edit == ShapeEdit::MergeByDistance { merge_distance(movement, cursor, control)? } else { 0.0 };
                let mut result = (ops.topology.shape)(source.geometry.primitives, mesh, source.world, edit, kind,
                    &movement.selected_elements, distance, morph_offsets, cancel)?;
                if edit == ShapeEdit::SubdivisionSurface {
                    result.selected = MeshSelection::all_checked(result.mesh.count(kind), cancel)?;
                }
                Some(result)
            }
            TopologyOperation::Extrude { normal } => (ops.topology.extrude)(
                source.geometry.primitives, mesh, source.world, &crate::symmetry::extrusion_selection(source, movement, mesh, cancel)?,
                extrusion_distance(movement, cursor, control, normal)?,
                morph_offsets, cancel)?,
            TopologyOperation::Knife => {
                let (origin, normal) = knife_plane(movement, cursor)?;
                (ops.topology.knife)(source.geometry.primitives, mesh, source.world, origin, normal, morph_offsets, cancel)?
            }
            TopologyOperation::Inset => (ops.topology.inset)(source.geometry.primitives, mesh, source.world,
                kind, &movement.selected_elements, topology_width(movement, mesh, cursor, control)?, morph_offsets, cancel)?,
            TopologyOperation::Bevel => (ops.topology.bevel)(source.geometry.primitives, mesh, source.world,
                kind, &movement.selected_elements, topology_width(movement, mesh, cursor, control)?, morph_offsets, cancel)?,
            TopologyOperation::LoopCut => (ops.topology.loop_cut)(source.geometry.primitives, mesh, source.world, kind,
                &movement.selected_elements, loop_factor(movement, cursor), morph_offsets, cancel)?,
            _ => return Err("当前 GLB 拓扑操作尚未接入".into()),
        };
        return Ok(result.map_or(PreviewChange::Unchanged, PreviewChange::Topology));
    }
    let (mask, weights) = movement.proportional.influence(ops.brush, mesh, &movement.selected_vertices, cancel)?;
    let hit = snapping::hit(source, movement, mesh, &mask, cursor, cancel)?;
    let transform = if let Some(exact) = movement.exact { exact }
        else if let Some(point) = hit { snapping::translation(movement, point) }
        else { pointer_transform(movement, cursor, control)? };
    // 每次都从手势起点的原始图元计算，拖动中不累计舍入误差。
    let (positions, transforms) = (ops.transform)(source.geometry.primitives, mesh, &mask, source.world, transform, &weights, cancel)?;
    positions_change(source, positions, transforms, movement.symmetry_x, hit, cancel)
}

fn positions_change(
    source: &PreviewSource<'_>, mut positions: Vec<Vec<Vec3>>,
    mut transforms: Vec<NativePositionTransform>, symmetry_x: bool, hit: Option<Vec3>, cancel: &AtomicBool,
) -> Result<PreviewChange, String> {
    if symmetry_x {
        crate::symmetry::sync_native(source, &mut positions, &mut transforms, cancel)?;
    }
    // 在计算候选的后台任务中判断空操作，避免为没有变化的草稿增加一笔历史。
    let changed = positions.iter().zip(source.geometry.primitives.iter()).any(|(after, (before, _))| after != before)
        || transforms.iter().enumerate().any(|(p, part)| part.edit(p).changes_frames());
    check_cancel(cancel)?;
    Ok(if changed { PreviewChange::Positions(positions, transforms, hit) } else { PreviewChange::Unchanged })
}

fn preview(
    operations: &BrushOperations,
    source: &PreviewSource<'_>,
    movement: &Gesture,
    mesh: &WorldMesh,
    kind: MeshElementKind,
    brush: SculptBrush,
    cursor: Vec2,
    cancel: &AtomicBool,
) -> Result<PreviewChange, String> {
    let stroke = Stroke {
        camera: *movement.camera,
        tip: brush.active.ok_or("没有选择雕刻工具")?,
        start: movement.start_cursor.ok_or("缺少笔触起点")?,
        cursor, radius: brush.radius, strength: brush.strength,
        mask: brush.mask.then_some((kind, &movement.selected_elements)),
    };
    let (affected, delta) = (operations.stroke)(mesh, stroke, cancel)?;
    if affected.is_empty() {
        // 离开轮廓时保留这一笔已经画出的部分，不能把此前的有效采样误当作空操作丢弃。
        return if movement.valid {
            Ok(PreviewChange::KeepPrevious)
        } else {
            Err("笔刷内没有可见顶点，请加大半径、检查选区或先细分".into())
        };
    }
    displaced_draft(source, movement, mesh, &affected, &delta, cancel)
}

/// 雕刻和边环滑移都只提交世界空间位移。冻结稿由手势决定，连续笔触累积，滑移从按下时重算。
fn displaced_draft(
    source: &PreviewSource<'_>,
    movement: &Gesture,
    mesh: &WorldMesh,
    affected: &MeshSelection,
    delta: &[Vec3],
    cancel: &AtomicBool,
) -> Result<PreviewChange, String> {
    if affected.is_empty() {
        return Ok(PreviewChange::KeepPrevious);
    }
    if delta.len() != mesh.vertices.len() || !affected.fits(delta.len()) {
        return Err("位移与当前网格的顶点不匹配".into());
    }
    let inverse = source.world.inverse();
    if !inverse.is_finite() {
        return Err("网格节点变换不可逆".into());
    }
    let mapping = mesh.source_vertices();
    let mut base = 0;
    let mut output = Vec::new();
    let mut transforms = Vec::new();
    for (part, (original, _)) in source.geometry.primitives.iter().enumerate() {
        let mut points = match source.previous {
            Some(edits) => edits[part].positions.to_vec(),
            _ => original.clone(),
        };
        let mut ids = Vec::new();
        for (i, point) in points.iter_mut().enumerate() {
            check_cancel(cancel)?;
            let vertex = mapping[base + i];
            if affected.contains(vertex) {
                *point += inverse.transform_vector3(delta[vertex]);
                if !point.is_finite() {
                    return Err("网格位移超出坐标范围".into());
                }
                ids.push(i as u32);
            }
        }
        base += points.len();
        output.push(points);
        // 局部平移不改变形态差分与切线空间。UV 接缝两边共享位移，仍保留各自属性角。
        transforms.push(NativePositionTransform {
            local_linear: Mat3::IDENTITY,
            affected: ids,
            mirrored: Vec::new(),
            weighted: Vec::new(),
        });
    }
    positions_change(source, output, transforms, movement.symmetry_x, None, cancel)
}
