//! 动画触发区域复用场景相机投射和公共数值控件，当前姿态与编辑框同帧更新。

use bevy::prelude::*;
use feathrise_editor_core::FONT_PATH;
use feathrise_editor_scene_model::{
    motion::{MotionRegion, trigger::{Dimension, FieldSlot, Handle, Summary, TriggerStage, TriggerView}},
    viewport::plane_pointer::{PlanePointer as Pointer, SceneEditorBrushGizmos},
};
use feathrise_editor_ui::{
    ActiveNumericInput, ActiveNumericInputScrub, NumericInputScrubConfig, NumericInputSetValue,
    NumericInputSpec, NumericInputValue, NumericScrubFieldOptions, NumericValue, spawn_numeric_scrub_field,
};

pub(super) fn install(app: &mut App) {
    app.add_systems(Update, setup.in_set(TriggerStage::Setup).run_if(resource_exists::<TriggerView>))
        .add_systems(Update, (sync, draw).chain()
            .in_set(TriggerStage::Present)
            .in_set(TriggerStage::Paint)
            .run_if(resource_exists::<TriggerView>));
}

fn setup(
    mut commands: Commands,
    assets: Res<AssetServer>,
    slots: Query<(Entity, &FieldSlot), Added<FieldSlot>>,
) {
    for (entity, slot) in &slots {
        let field = slot.0;
        let (label, value, minimum) = match field {
            Dimension::Floor => ("底面高度", 0.0, f32::MIN),
            Dimension::Height => ("区域高度", 2.0, f32::MIN_POSITIVE),
        };
        let spec = NumericInputSpec::f32(3)
            .with_min(NumericValue::F32(minimum))
            .with_step_buttons(false)
            .with_live_update(false)
            .with_replace_on_first_key(true);
        let options = NumericScrubFieldOptions::new(
            label,
            "m",
            NumericValue::F32(value),
            spec,
            NumericInputScrubConfig::linear(4.0, 0.1, minimum, f32::MAX, 1.0),
        );
        commands.entity(entity).with_children(|children| {
            spawn_numeric_scrub_field(
                children,
                field,
                feathrise_editor_core::editor_font(&assets, FONT_PATH),
                options,
            );
        });
    }
}

fn sync(
    view: Res<TriggerView>,
    mut summaries: Query<&mut Text, With<Summary>>,
    fields: Query<(Entity, &Dimension, &NumericInputValue)>,
    active: Res<ActiveNumericInput>,
    scrub: Res<ActiveNumericInputScrub>,
    mut set: MessageWriter<NumericInputSetValue>,
) {
    if let Some(caption) = &view.caption {
        for mut text in &mut summaries {
            if text.as_str() != caption { caption.clone_into(&mut text.0); }
        }
    }
    for (entity, field, current) in &fields {
        if !view.rebound && (active.entity == Some(entity) || scrub.entity == Some(entity)) {
            continue;
        }
        let value = match field {
            Dimension::Floor => view.floor,
            Dimension::Height => view.height,
        };
        if view.rebound || current.0.as_f32() != Some(value) {
            set.write(NumericInputSetValue {
                entity,
                value: NumericValue::F32(value),
                cancel_edit: true,
            });
        }
    }
}

fn draw(
    view: Res<TriggerView>,
    pointer: Pointer,
    mut gizmos: Gizmos<SceneEditorBrushGizmos>,
) {
    if let Some(area) = view.area {
        if view.adjusting {
            draw_handles(area, &pointer, &mut gizmos);
        }
        gizmos.cube(
            Transform::from_translation(area.center).with_scale(area.half_extents * 2.0),
            Color::srgb(0.20, 0.86, 0.85),
        );
    }
}

fn draw_handles(
    area: MotionRegion,
    pointer: &Pointer,
    gizmos: &mut Gizmos<SceneEditorBrushGizmos>,
) {
    let Some(view) = pointer.viewport.as_ref() else {
        return;
    };
    let Ok((camera, pose)) = pointer.cameras.get(view.camera) else {
        return;
    };
    let pose = GlobalTransform::from(*pose);
    for handle in Handle::ALL {
        let world = handle.position(area);
        let Ok(pixel) = camera.world_to_viewport(&pose, world) else {
            continue;
        };
        let Ok(a) = camera.viewport_to_world(&pose, pixel + Vec2::X * 6.0) else {
            continue;
        };
        let normal = InfinitePlane3d::new(pose.forward());
        let Some(t) = a.intersect_plane(world, normal) else {
            continue;
        };
        let radius = world.distance(a.get_point(t));
        gizmos.sphere(
            Isometry3d::from_translation(world),
            radius,
            Color::srgb(1.0, 0.78, 0.28),
        );
    }
}
