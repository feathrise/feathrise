//! 预设表单把布局、模态保护和空闲值回显交给同一处。输入和拖动由编辑器公共数值框处理。

use super::text_input::EditorTextInputGuard;
use crate::resources::{SceneBrowserState, SceneEditorState};
use bevy::{ecs::system::SystemParam, prelude::*};
use feathrise_editor_ui::{
    ActiveNumericInput, ActiveNumericInputScrub, NumericInputDisabled, NumericInputSetValue,
    NumericInputValue, NumericScrubFieldOptions, NumericValue, spawn_localized_numeric_scrub_field,
};

pub(super) fn spawn(
    parent: &mut ChildSpawnerCommands,
    binding: impl Component,
    font: &Handle<Font>,
    options: NumericScrubFieldOptions,
    basis: f32,
) {
    let root = spawn_localized_numeric_scrub_field(parent, binding, font.clone(), options);
    parent
        .commands()
        .entity(root)
        .entry::<Node>()
        .and_modify(move |mut node| {
            node.min_width = px(0);
            node.max_width = percent(100);
            node.flex_basis = px(basis);
            node.flex_grow = 1.0;
            node.flex_shrink = 1.0;
        });
}

#[derive(SystemParam)]
pub(super) struct InputGate<'w> {
    editor: Res<'w, SceneEditorState>,
    browser: Option<Res<'w, SceneBrowserState>>,
    guard: Res<'w, EditorTextInputGuard>,
}

impl InputGate<'_> {
    pub(super) fn blocked(&self, busy: bool) -> bool {
        busy || !self.editor.open
            || self.editor.close_requested
            || self.editor.new_scene_dialog_open
            || self.editor.pending_scene_transition.is_some()
            || self.guard.block_shortcuts
            || self.browser.as_ref().is_some_and(|b| b.dialog.is_some())
    }
}

#[derive(SystemParam)]
pub(super) struct Fields<'w, 's, M: Component> {
    commands: Commands<'w, 's>,
    gate: InputGate<'w>,
    roots: Query<
        'w,
        's,
        (
            Entity,
            &'static M,
            &'static NumericInputValue,
            Has<NumericInputDisabled>,
        ),
    >,
    active: Res<'w, ActiveNumericInput>,
    scrub: Res<'w, ActiveNumericInputScrub>,
    values: MessageWriter<'w, NumericInputSetValue>,
}

impl<M: Component> Fields<'_, '_, M> {
    /// 领域只为当前标签返回正式值。键入或拖动时保留控件持有的基准值和候选。
    pub(super) fn sync(&mut self, busy: bool, read: impl Fn(&M) -> Option<f32>) {
        let blocked = self.gate.blocked(busy);
        for (entity, binding, value, disabled) in &self.roots {
            let Some(expected) = read(binding).map(NumericValue::F32) else {
                continue;
            };
            if blocked != disabled {
                if blocked {
                    self.commands.entity(entity).insert(NumericInputDisabled);
                } else {
                    self.commands
                        .entity(entity)
                        .remove::<NumericInputDisabled>();
                }
            }
            if self.active.entity == Some(entity) || self.scrub.entity == Some(entity) {
                continue;
            }
            if value.0 != expected {
                self.values.write(NumericInputSetValue {
                    entity,
                    value: expected,
                    cancel_edit: false,
                });
            }
        }
    }
}
