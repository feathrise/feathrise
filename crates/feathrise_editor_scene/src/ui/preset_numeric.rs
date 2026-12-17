//! 预设表单把布局、模态保护和空闲值回显交给同一处。输入和拖动由编辑器公共数值框处理。

use super::{input_ownership::EditorModals, text_input::EditorTextInputGuard};
use crate::resources::SceneEditorState;
use bevy::{ecs::system::SystemParam, prelude::*};
use feathrise_editor_ui::{
    NumericBindings, NumericProperty, NumericRefresh,
    NumericSlot, NumericValue, spawn_numeric_property,
};

pub(super) fn spawn(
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

#[derive(SystemParam)]
pub(super) struct InputGate<'w> {
    modals: EditorModals<'w>,
    guard: Res<'w, EditorTextInputGuard>,
}

impl InputGate<'_> {
    pub(super) fn blocked(&self, editor: &SceneEditorState, busy: bool) -> bool {
        busy || self.modals.blocks_background(editor) || self.guard.block_shortcuts
    }
}

#[derive(SystemParam)]
pub(super) struct Fields<'w, 's, M: Component> {
    editor: Res<'w, SceneEditorState>,
    controls: NumericBindings<'w, 's, M>,
    gate: InputGate<'w>,
}

impl<M: Component> Fields<'_, '_, M> {
    /// 只回显当前标签的正式值。由正文重建更新数值的表单可返回 None，仅同步禁用。
    pub(super) fn sync(&mut self, busy: bool, read: impl Fn(&M) -> Option<NumericValue>) {
        let enabled = !self.gate.blocked(&self.editor, busy);
        self.controls.sync(enabled, NumericRefresh::Display, read);
    }
}
