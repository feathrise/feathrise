//! 灯具手势与属性数值共用普通摆放的草稿和提交边界。
use super::types::MoveDrag;
use crate::ui::placement_transform::LightField;
use bevy::prelude::*;
pub(crate) use feathrise_editor_animation_model::gizmo::handles::LightHandle;
use feathrise_editor_scene_model::placement::guides::{LightDrag, PlacementGuides};

impl From<LightHandle> for LightField {
    fn from(handle: LightHandle) -> Self {
        match handle {
            LightHandle::Range => Self::Range,
            LightHandle::Inner => Self::InnerAngle,
            LightHandle::Outer => Self::OuterAngle,
        }
    }
}

pub(super) fn update(
    guides: &PlacementGuides,
    drag: &mut MoveDrag,
    handle: LightHandle,
    cursor: Vec2,
    moved: bool,
) -> Result<(), String> {
    drag.preview.asset_target = if !moved {
        drag.before.asset_target.clone()
    } else {
        (guides.adjust_light)(
            LightDrag {
                target: &drag.before.asset_target,
                basis: super::input::placement_scale_basis(drag.frame, &drag.before),
                world_origin: drag.world_origin,
                start_point: drag.start_point,
                start_cursor: drag.start_cursor,
                camera: drag.camera,
            },
            handle,
            cursor,
        )?
    };
    Ok(())
}

#[cfg(any(test, feature = "validation"))]
#[path = "light_validation.rs"]
pub(super) mod validation;
