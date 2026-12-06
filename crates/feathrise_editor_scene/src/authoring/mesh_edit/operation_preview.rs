//! 建模手势的屏幕参数到受检拓扑配方；每次从冻结的before求完整结果，避免累计舍入。

use super::{geometry::*, topology_ops, types::*};
use crate::viewport::placement_move::{MoveAxis, MoveSample, handle_point, scale_drag_factor};
use bevy::prelude::*;
use feathrise_editor_animation_model::gizmo::{drag_delta, scale::{self, ScaleGesture}, TransformDelta};
use feathrise_scene_content::ScenePlacementRecord;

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
    let before = movement.before.placement().ok_or("只支持网格面操作")?;
    let start = movement.start_cursor.unwrap_or(cursor);
    let pixels = (cursor - start) * movement.camera.size * movement.camera.inverse_scale;
    let handle = movement
        .camera
        .handle_length(movement.origin)
        .ok_or("操作中心不在有效视口内")?;
    let edge = mesh
        .edges()
        .iter()
        .map(|&[a, b]| mesh.vertices[a].distance(mesh.vertices[b]))
        .fold(f32::INFINITY, f32::min);
    let base = (edge * 0.12).clamp(0.001, 1.0);
    let mut width = base + pixels.x / 80.0 * handle;
    if movement.snapping.active(control) {
        let step = movement.snapping.translation_meters;
        width = (width / step).round() * step;
    }
    match operation {
        TopologyOperation::Extrude { face, normal } => {
            let mut distance = if let (Some(a), Some(b)) = (
                movement.camera.project(movement.origin),
                movement.camera.project(movement.origin + normal * handle),
            ) {
                let axis = (b - a) * movement.camera.size * movement.camera.inverse_scale;
                if axis.length() >= 12.0 {
                    pixels.dot(axis.normalize()) / axis.length() * handle
                } else {
                    pixels.x / 80.0 * handle
                }
            } else {
                return Err("挤出方向越过相机裁剪面".into());
            };
            if movement.snapping.active(control) {
                distance = (distance / movement.snapping.translation_meters).round()
                    * movement.snapping.translation_meters;
            }
            feathrise_scene_content::extruded_placement_record(before, face, distance)
        }
        TopologyOperation::Inset => {
            topology_ops::inset_record(before, kind, &movement.selected_elements, width)
        }
        TopologyOperation::Bevel => {
            topology_ops::bevel_record(before, kind, &movement.selected_elements, width)
        }
        TopologyOperation::LoopCut => topology_ops::loop_cut_record(
            before,
            kind,
            &movement.selected_elements,
            (0.5 + pixels.x / 200.0).clamp(0.05, 0.95),
        ),
        TopologyOperation::Knife => {
            if pixels.length() < 8.0 {
                return Err("在视口拖出切割线，再确认；Esc取消".into());
            }
            let a = constraint_point(
                movement.camera,
                start,
                movement.origin,
                MoveConstraint::View,
            )
            .ok_or("切割起点无效")?;
            let b = constraint_point(
                movement.camera,
                cursor,
                movement.origin,
                MoveConstraint::View,
            )
            .ok_or("切割终点无效")?;
            let ray = movement.camera.ray(start).ok_or("切割视图无效")?;
            let normal = (b - a)
                .cross(*ray.direction)
                .try_normalize()
                .ok_or("切割线退化")?;
            topology_ops::knife_record(before, a, normal)
        }
        TopologyOperation::Subdivide(_) => unreachable!("细分由参数面板刷新"),
    }
}

pub(super) fn pointer_preview(
    movement: &ElementMove,
    mesh: &WorldMesh,
    kind: MeshElementKind,
    cursor: Vec2,
    control: bool,
) -> Result<EditRecord, String> {
    let start = movement.start_cursor.ok_or("操作起点无效")?;
    let camera = movement.camera;
    let origin = movement.origin;
    let constraint = movement.constraint;
    let snapping = movement.snapping;
    let before = &movement.before;
    let selected = &movement.selected_vertices;
    if movement.topology.is_some() {
        return topology_preview(movement, mesh, kind, cursor, control).map(EditRecord::Placement);
    }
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
    if let Some(path) = before.wall() {
        return super::wall::translate(path, selected, translation()?.xz());
    }
    let before = before.placement().ok_or("对象没有可编辑网格")?;
    if movement.tool == MeshEditTool::Move {
        return translated_record(before, selected, translation()?).map(EditRecord::Placement);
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
        return scaled_record(before, selected, origin, axes, factor).map(EditRecord::Placement);
    }
    match drag_delta(movement.tool, *camera, start, cursor, origin, constraint, snapping, control)? {
        TransformDelta::Rotate { axis, radians } => rotated_record(before, selected, origin, axis, radians),
        _ => unreachable!("移动和缩放已通过公共手柄采样"),
    }.map(EditRecord::Placement)
}

fn gizmo_translation(movement: &ElementMove, start: Vec2, cursor: Vec2, control: bool) -> Result<Vec3, String> {
    let TransformDelta::Move(delta) = drag_delta(movement.tool, *movement.camera, start, cursor,
        movement.origin, movement.constraint, movement.snapping, control)? else {
        unreachable!("平移仅用于移动工具");
    };
    Ok(delta)
}
