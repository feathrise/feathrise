//! 建模手势的屏幕参数到受检拓扑配方；每次从冻结的before求完整结果，避免累计舍入。

use super::{geometry::*, selection::MeshSelection, types::*};
use crate::viewport::placement_move::{MoveAxis, MoveSample, handle_point, scale_drag_factor};
use bevy::prelude::*;
use feathrise_editor_mesh_model::{ElementTransform, NativePositionTransform};
use feathrise_editor_animation_model::gizmo::{drag_delta, scale::{self, ScaleGesture}, TransformDelta};

pub(super) fn operation_label(movement: &ElementMove) -> &'static str {
    movement
        .topology
        .map_or_else(|| movement.tool.label(), TopologyOperation::label)
}

type PointerPreview = (MeshDraft, Option<(std::sync::Arc<WorldMesh>, MeshSelection)>);

fn loop_factor(movement: &ElementMove, cursor: Vec2) -> f32 {
    let pixels = (cursor - movement.start_cursor.unwrap_or(cursor)) * movement.camera.size * movement.camera.inverse_scale;
    (0.5 + pixels.x / 200.0).clamp(0.05, 0.95)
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
    let base = (edge * 0.12).min(1.0);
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
    ops: feathrise_editor_mesh_model::MeshOperations,
    movement: &ElementMove,
    mesh: &WorldMesh,
    kind: MeshElementKind,
    cursor: Vec2,
    control: bool,
    cancel: &std::sync::atomic::AtomicBool,
) -> Result<PointerPreview, String> {
    if let Some(operation) = movement.topology {
        if let TopologyOperation::Slide = operation {
            let factor = slide_factor(movement, cursor, control);
            let (affected, delta) = (ops.brush.slide)(mesh, &movement.selected_elements, factor, cancel)?;
            return super::sculpt::displaced_draft(movement, mesh, &affected, &delta, cancel).map(|draft| (draft, None));
        }
        if let TopologyOperation::Sculpt(brush) = operation {
            return super::sculpt::preview(ops.brush, movement, mesh, kind, brush, cursor, cancel).map(|draft| (draft, None));
        }
        let source = &movement.before.source;
        let morph_offsets = source.morph_offsets.as_deref().map(Vec::as_slice);
        let result = match operation {
            TopologyOperation::Shape(edit) => {
                let distance = if edit == ShapeEdit::MergeByDistance { merge_distance(movement, cursor, control)? } else { 0.0 };
                let mut result = (ops.topology.shape)(&source.primitives, mesh, source.world, edit, kind,
                    &movement.selected_elements, distance, morph_offsets, cancel)?;
                if edit == ShapeEdit::SubdivisionSurface {
                    result.selected = MeshSelection::all_checked(result.mesh.count(kind), cancel)?;
                }
                Some(result)
            }
            TopologyOperation::Extrude { normal } => (ops.topology.extrude)(
                &source.primitives, mesh, source.world, &super::symmetry::extrusion_selection(movement, mesh, cancel)?,
                extrusion_distance(movement, cursor, control, normal)?,
                morph_offsets, cancel)?,
            TopologyOperation::Knife => {
                let (origin, normal) = knife_plane(movement, cursor)?;
                (ops.topology.knife)(&source.primitives, mesh, source.world, origin, normal, morph_offsets, cancel)?
            }
            TopologyOperation::Inset => (ops.topology.inset)(&source.primitives, mesh, source.world,
                kind, &movement.selected_elements, topology_width(movement, mesh, cursor, control)?, morph_offsets, cancel)?,
            TopologyOperation::Bevel => (ops.topology.bevel)(&source.primitives, mesh, source.world,
                kind, &movement.selected_elements, topology_width(movement, mesh, cursor, control)?, morph_offsets, cancel)?,
            TopologyOperation::LoopCut => (ops.topology.loop_cut)(&source.primitives, mesh, source.world, kind,
                &movement.selected_elements, loop_factor(movement, cursor), morph_offsets, cancel)?,
            _ => return Err("当前 GLB 拓扑操作尚未接入".into()),
        };
        let Some(result) = result else {
            return Ok((movement.before.clone(), None));
        };
        let change = source.topology_change(result.primitives)?;
        return Ok((MeshDraft::new(source.clone(), Some(change)), Some((result.mesh, result.selected))));
    }
    let (mask, weights) = movement.proportional.influence(ops.brush, mesh, &movement.selected_vertices, cancel)?;
    let transform = pointer_transform(movement, cursor, control)?;
    let source = &movement.before.source;
    // 每次都从手势起点的原始图元计算，拖动中不累计舍入误差。
    let (positions, transforms) = (ops.transform)(&source.primitives, mesh, &mask, source.world, transform, &weights, cancel)?;
    native_draft(source, positions, transforms, movement.symmetry_x, cancel).map(|draft| (draft, None))
}

pub(super) fn native_draft(
    source: &std::sync::Arc<super::native_source::NativeSource>, mut positions: Vec<Vec<Vec3>>,
    mut transforms: Vec<NativePositionTransform>, symmetry_x: bool, cancel: &std::sync::atomic::AtomicBool,
) -> Result<MeshDraft, String> {
    if symmetry_x {
        super::symmetry::sync_native(source, &mut positions, &mut transforms, cancel)?;
    }
    // 在计算候选的后台任务中判断空操作，避免为没有变化的草稿增加一笔历史。
    let changed = positions.iter().zip(source.primitives.iter()).any(|(after, (before, _))| after != before)
        || transforms.iter().enumerate().any(|(p, part)| part.edit(p).changes_frames());
    super::jobs::check_cancel(cancel)?;
    let change = changed.then(|| source.position_change(positions, transforms)).transpose()?;
    Ok(MeshDraft::new(source.clone(), change))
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
