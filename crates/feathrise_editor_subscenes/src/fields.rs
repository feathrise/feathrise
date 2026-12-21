//! 所有子场景属性共用同一套数值框和拖动配置。
use bevy::prelude::*;
use feathrise_editor_core::FONT_PATH;
use feathrise_editor_scene_model::subscenes::components::{Field, Slot};
use feathrise_editor_ui::metrics as ui_metrics;
use feathrise_editor_ui::{NumericInputSpec, NumericInputScrubConfig, NumericScrubFieldOptions,
    NumericScrubFieldStyle, NumericValue, spawn_numeric_scrub_field};

pub(super) fn setup(mut commands: Commands, slots: Query<(Entity, &Slot), Added<Slot>>, server: Res<AssetServer>) {
    for (entity, slot) in &slots {
        let yaw = slot.0 == 3;
        let (min, max, step) = if yaw { (0.0, 360.0, 0.1) } else { (-1_000_000.0, 1_000_000.0, 0.001) };
        let spec = NumericInputSpec::f32(if yaw { 1 } else { 3 })
            .with_min(NumericValue::F32(min)).with_max(NumericValue::F32(max))
            .with_step(NumericValue::F32(step)).with_wrap(yaw).with_live_update(false)
            .with_step_buttons(false).with_replace_on_first_key(true);
        let options = NumericScrubFieldOptions::new(["位置 X", "位置 Y", "位置 Z", "朝向 Y"][slot.0],
            if yaw { "°" } else { "m" }, NumericValue::F32(0.0), spec,
            NumericInputScrubConfig::linear(if yaw { 0.5 } else { 0.1 }, step, min, max, 1.0))
            .with_style(NumericScrubFieldStyle { width: 164.0, height: 24.0, border_radius: 2.0,
                column_gap: 3.0, label_font_size: ui_metrics::FONT_HINT, value_font_size: ui_metrics::FONT_CONTROL, unit_font_size: 9.0 });
        commands.entity(entity).with_children(|parent| {
            let root = spawn_numeric_scrub_field(parent, Field(slot.0), feathrise_editor_core::editor_font(&server, FONT_PATH), options);
            parent.commands().entity(root).entry::<Node>().and_modify(|mut node| node.width = percent(100));
        });
    }
}
