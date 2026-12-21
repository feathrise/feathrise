//! 所有预设数值属性共用首键替换、字段拖动规格和响应式排版。
use bevy::prelude::*;
use feathrise_editor_ui::{NumericProperty, NumericSlot, NumericValue, spawn_numeric_property};

pub fn spawn(
    parent: &mut ChildSpawnerCommands,
    binding: impl Component,
    font: &Handle<Font>,
    mut property: NumericProperty<'_>,
    value: NumericValue,
    height: f32,
    basis: f32,
) {
    // 所有预设都允许首键直接替换，并保留按字段规格生成的拖动倍率设置键。
    property.input = property.input.with_replace_on_first_key(true);
    let mut options = property.options(value);
    options.style.height = height;
    spawn_numeric_property(
        parent,
        binding,
        font.clone(),
        options,
        true,
        NumericSlot::Flow(basis),
    );
}
