//! 建筑预设表单的只读回显。输入校验由建筑插件统一处理。

pub(super) use feathrise_editor_building_model::fields::MAX_LOCAL_DISTANCE;
use feathrise_scene_content::BuildingPresetDescriptor;

use super::types::BuildingPresetField; // 强类型字段避免用字符串路径误写相邻几何参数。

/// 把一个正式字段格式化为当前输入缓冲的初始文本。
pub(super) fn text_value(
    descriptor: &BuildingPresetDescriptor,
    field: BuildingPresetField,
) -> String {
    match field {
        BuildingPresetField::Label => descriptor.label.clone(), // 中文名称保留原 UTF-8 内容。
        BuildingPresetField::ConnectionId(index) => {
            descriptor
                .connections
                .get(index)
                .map(|connection| connection.id.clone())
                .unwrap_or_default()
        }
        BuildingPresetField::ConnectionKind(index) => {
            descriptor
                .connections
                .get(index)
                .map(|connection| connection.kind.clone())
                .unwrap_or_default()
        }
        _ => unreachable!("数值字段由公共数值框读取"),
    }
}

pub(super) fn number(descriptor: &BuildingPresetDescriptor, field: BuildingPresetField) -> f32 {
    match field {
        BuildingPresetField::Label | BuildingPresetField::ConnectionId(_) | BuildingPresetField::ConnectionKind(_) => {
            unreachable!("文本字段由 EditableText 读取")
        }
        BuildingPresetField::ConnectionX(index) => descriptor
            .connections
            .get(index)
            .map_or(0.0, |connection| connection.position[0]),
        BuildingPresetField::ConnectionZ(index) => descriptor
            .connections
            .get(index)
            .map_or(0.0, |connection| connection.position[1]),
        BuildingPresetField::ConnectionYaw(index) => descriptor
            .connections
            .get(index)
            .map_or(0.0, |connection| connection.outward_yaw_degrees),
        BuildingPresetField::FootprintCenterX => descriptor.footprint.center[0],
        BuildingPresetField::FootprintCenterZ => descriptor.footprint.center[1],
        BuildingPresetField::FootprintHalfX => descriptor.footprint.half_extents[0],
        BuildingPresetField::FootprintHalfZ => descriptor.footprint.half_extents[1],
        BuildingPresetField::EntranceX => descriptor.entrance.position[0],
        BuildingPresetField::EntranceY => descriptor.entrance.position[1],
        BuildingPresetField::EntranceZ => descriptor.entrance.position[2],
        BuildingPresetField::EntranceYaw => descriptor.entrance.outward_yaw_degrees,
        BuildingPresetField::EntranceHalfWidth => descriptor.entrance.clearance_half_extents[0],
        BuildingPresetField::EntranceHalfDepth => descriptor.entrance.clearance_half_extents[1],
        BuildingPresetField::FoundationBaseY => descriptor.foundation.model_base_y,
        BuildingPresetField::FoundationMaxDelta => descriptor.foundation.max_ground_height_delta,
        BuildingPresetField::VegetationCenterX => descriptor.vegetation_clearance.center[0],
        BuildingPresetField::VegetationCenterZ => descriptor.vegetation_clearance.center[1],
        BuildingPresetField::VegetationHalfX => descriptor.vegetation_clearance.half_extents[0],
        BuildingPresetField::VegetationHalfZ => descriptor.vegetation_clearance.half_extents[1],
    } // Rust 的有限浮点格式可无损回读当前 f32 值。
}
