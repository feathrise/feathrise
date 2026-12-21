//! 源节点属性控件的展示、手势失效和数值同步。选区换代后先撤销旧字段的编辑捕获。
use bevy::{prelude::*, ui::InteractionDisabled};
use feathrise_editor_scene_model::{
    source_glbs::inspector::{GeometrySummary, Mode, NumericSlot, PropertyView, ReadStatus, ValueField},
    viewport::property_button_visual,
};
use feathrise_editor_ui::{
    ActiveNumericInput, ActiveNumericInputScrub, EditorButtonClick, NumericInputDisabled,
    NumericInputSetValue, NumericInputValue, NumericValue, UiInteraction, round_to_decimals,
};

pub fn sync(
    state: Res<PropertyView>,
    active: Res<ActiveNumericInput>,
    scrub: Res<ActiveNumericInputScrub>,
    mut commands: Commands,
    mut buttons: Query<(
        Entity,
        &Mode,
        &UiInteraction,
        Has<InteractionDisabled>,
        &mut BackgroundColor,
        &mut BorderColor,
        &mut EditorButtonClick,
    )>,
    mut slots: Query<(&NumericSlot, &mut Node), Without<ReadStatus>>,
    mut status: Query<(&mut Text, &mut Node), With<ReadStatus>>,
    mut geometry: Query<(&mut Text, &mut GeometrySummary), Without<ReadStatus>>,
    fields: Query<(
        Entity,
        &ValueField,
        &NumericInputValue,
        Has<NumericInputDisabled>,
    )>,
    mut values: MessageWriter<NumericInputSetValue>,
) {
    let properties = state.mesh_properties;
    let enabled = state.enabled;
    for (entity, mode, hover, disabled, mut background, mut border, mut click) in &mut buttons {
        if state.selection_changed {
            click.invalidate(); // 固定面板重绑节点时，按在旧节点上的按钮不能在新节点上松手生效。
        }
        if enabled == disabled {
            if enabled {
                commands.entity(entity).remove::<InteractionDisabled>();
            } else {
                commands.entity(entity).insert(InteractionDisabled);
            }
        }
        let selected = properties.is_some_and(|properties| mode.selected(properties));
        let interaction = if enabled { *hover } else { UiInteraction::None };
        let (next_background, next_border) = property_button_visual(interaction, selected);
        background.set_if_neq(next_background);
        border.set_if_neq(next_border);
    }
    for (slot, mut node) in &mut slots {
        let has_value = properties
            .and_then(|properties| slot.0.value(properties))
            .is_some();
        let display = if has_value {
            Display::Flex
        } else {
            Display::None
        };
        if node.display != display {
            node.display = display;
        }
    }
    for (entity, field, current, disabled) in &fields {
        let value = properties.and_then(|properties| field.value(properties));
        let field_enabled = enabled && value.is_some() && !state.selection_changed
            && (!disabled || scrub.entity != Some(entity));
        if field_enabled == disabled {
            if field_enabled {
                commands.entity(entity).remove::<NumericInputDisabled>();
            } else {
                commands.entity(entity).insert(NumericInputDisabled);
            }
        }
        // 待加载或继承时保留显示值，也要撤销旧字段尚未提交的文本。
        let next = value.map_or(current.0, |value| NumericValue::F32(round_to_decimals(value, field.decimals)));
        if state.selection_changed
            || (value.is_some()
                && active.entity != Some(entity)
                && scrub.entity != Some(entity)
                && current.0 != next)
        {
            values.write(NumericInputSetValue {
                entity,
                value: next,
                cancel_edit: true,
            });
        }
    }
    let notice = state.notice.as_str();
    for (mut text, mut summary) in &mut geometry {
        if !summary.set_if_neq(GeometrySummary(state.geometry)) {
            continue; // 数据随后台快照换代，不在稳定帧重复格式化尺寸。
        }
        text.0 = state.geometry.map_or_else(|| "暂无几何数据".to_owned(), |mesh| {
            let mut summary = format!("顶点 {} · 三角面 {}", mesh.vertices, mesh.triangles);
            if let Some(size) = mesh.size {
                use std::fmt::Write;
                let _ = write!(summary, "\n尺寸  X {:.3} m  Y {:.3} m  Z {:.3} m", size.x, size.y, size.z);
            }
            summary
        });
    }
    for (mut text, mut node) in &mut status {
        if text.as_str() != notice {
            text.0 = notice.to_owned();
        }
        let display = if notice.is_empty() {
            Display::None
        } else {
            Display::Flex
        };
        if node.display != display {
            node.display = display;
        }
    }
}
