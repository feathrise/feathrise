//! 设置弹窗是当前输入所有者。首页与工程通过同一处约束字段显示、提交和偏好交接。
use crate::{
    resources::{SceneEditorSettingsState, SceneEditorState},
    workbench::WorkbenchSettingsAccess,
};
use bevy::{ecs::system::SystemParam, prelude::*};
use feathrise_editor_ui::{
    NumericBindings, NumericProperty, NumericRefresh,
    NumericScrubFieldStyle, NumericSlot, NumericValue, metrics, spawn_numeric_property,
};

pub(super) fn editable(editor: &SceneEditorState, modal: &SceneEditorSettingsState,
    access: Option<&WorkbenchSettingsAccess>) -> bool {
    editor.open && !editor.close_requested && modal.open && !modal.shortcuts
        && !editor.scene_transition_in_progress && !editor.unsaved_changes_confirmation_open()
        && access.is_none_or(|access| access.editable)
}

pub(super) fn mount(parent: &mut ChildSpawnerCommands, marker: impl Component, font: Handle<Font>,
    property: NumericProperty, value: f32) -> Entity {
    let options = property.options(NumericValue::F32(value)).with_style(NumericScrubFieldStyle {
        width: 300.0, height: 26.0, label_font_size: metrics::FONT_HINT,
        value_font_size: 12.0, unit_font_size: 10.0, ..default()
    });
    spawn_numeric_property(parent, marker, font, options, true, NumericSlot::Automatic)
}

#[derive(SystemParam)]
pub(crate) struct SettingFields<'w, 's, M: Component> {
    editor: Res<'w, SceneEditorState>,
    modal: Res<'w, SceneEditorSettingsState>,
    access: Option<Res<'w, WorkbenchSettingsAccess>>,
    bindings: NumericBindings<'w, 's, M>,
}

impl<M: Component> SettingFields<'_, '_, M> {
    pub(super) fn sync(&mut self, read: impl Fn(&M) -> f32) {
        let enabled = editable(&self.editor, &self.modal, self.access.as_deref());
        self.bindings.sync(enabled, NumericRefresh::CancelOnDisable, |field| Some(NumericValue::F32(read(field))));
    }
}
