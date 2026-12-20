//! 水体标量接入编辑器多功能数值框。公共控件负责键盘、左右拖动与灵敏度，本文只适配草稿。
use feathrise_editor_water_model::WaterOperations;
use super::{WaterNumericField, fields::{number, range}, types::*};
use feathrise_editor_core::{PresetWorkspaceTab, PresetWorkspaceState};
use crate::resources::SceneEditorState;
use crate::ui::preset_numeric::{self, Fields, InputGate};
use bevy::prelude::*;
use feathrise_editor_ui::{ActiveNumericInput, ActiveNumericInputScrub, NumericInputCommitted, NumericInputCommitOutcome,
    NumericInputDisabled, NumericInputEditState, NumericInputScrubConfig, NumericInputValue,
    NumericProperty, NumericValue, exact_float_input_spec};

pub(super) fn spawn(parent: &mut ChildSpawnerCommands, font: &Handle<Font>, tab: &WaterTab, field: WaterPresetField, label: &str) {
    let Some(value) = number(&tab.draft.descriptor, field) else { return; };
    let (min, max) = range(field);
    let speed = if matches!(field, WaterPresetField::WaveWavelength(_) | WaterPresetField::NormalTile(_)) { 0.1 } else { 0.01 };
    let spec = exact_float_input_spec()
        .with_min(NumericValue::F32(min)).with_max(NumericValue::F32(max));
    let property = NumericProperty::new(label, "", spec,
        NumericInputScrubConfig::linear(speed, speed / 10.0, min, max, 1.0));
    let basis = if matches!(field, WaterPresetField::BaseColor(_)) { 138.0 } else { 185.0 };
    preset_numeric::spawn(parent, WaterNumericField { tab: tab.id, field }, font,
        property, NumericValue::F32(value), 24.0, basis);
}

/// 松手/回车只提交所属标签的字段。手势中读取公共控件的候选，让样品即时更新，Esc 恢复原稿。
pub(super) fn read_inputs(
    ops: Res<WaterOperations>,
    mut commits: MessageReader<NumericInputCommitted>,
    fields: Query<(&WaterNumericField, &NumericInputEditState, &NumericInputValue), Without<NumericInputDisabled>>,
    owners: (Res<ActiveNumericInput>, Res<ActiveNumericInputScrub>),
    gate: InputGate,
    editor: Res<SceneEditorState>,
    workspace: Res<PresetWorkspaceState>,
    mut state: ResMut<WaterPresetEditorState>,
) {
    let active = workspace.active_tab;
    if state.active_draft(active).is_none() && state.active_field.is_some_and(|f| !f.accepts_text()) {
        state.active_field = None;
        state.input_buffer.clear();
        state.touch_ui();
    }
    if gate.blocked(&editor, state.busy()) {
        commits.clear();
        return;
    }
    for event in commits.read() {
        let Ok((binding, _, _)) = fields.get(event.entity) else { continue; };
        if active != PresetWorkspaceTab::Water(binding.tab) { continue; }
        if event.outcome == NumericInputCommitOutcome::Accepted && (event.changed || event.edited)
            && let NumericValue::F32(value) = event.value && let Some(draft) = state.active_draft_mut(active)
            && let Err(error) = (ops.commit_field)(&mut draft.descriptor, binding.field, &value.to_string()) {
            state.status = error;
        }
        if state.active_field == Some(binding.field) {
            state.active_field = None;
            state.input_buffer.clear();
        }
        state.touch_ui();
    }
    let Some((binding, edit, value)) = owners.0.entity.or(owners.1.entity).and_then(|id| fields.get(id).ok())
        .filter(|(binding, _, _)| active == PresetWorkspaceTab::Water(binding.tab)) else { return; };
    let NumericValue::F32(value) = value.0 else { return; };
    if state.active_field == Some(binding.field) && (if edit.editing { state.input_buffer == edit.buffer }
        else { state.input_buffer.parse::<f32>() == Ok(value) }) { return; }
    let buffer = if edit.editing { edit.buffer.clone() } else { value.to_string() };
    if state.active_field == Some(WaterPresetField::Label) {
        let name = state.input_buffer.clone();
        if let Some(draft) = state.active_draft_mut(active)
            && let Err(error) = (ops.commit_field)(&mut draft.descriptor, WaterPresetField::Label, &name) {
            state.status = error;
            return;
        }
    }
    state.active_field = Some(binding.field);
    state.input_buffer = buffer;
    state.touch_ui();
}

/// 外部调色或保存后只同步空闲数值框；拖动期间保留公共控件持有的实体、基准值与位置。
pub(super) fn sync_values(
    state: Res<WaterPresetEditorState>,
    workspace: Res<PresetWorkspaceState>,
    mut fields: Fields<WaterNumericField>,
) {
    let Some(tab) = state.active_water_tab(workspace.active_tab) else { return; };
    fields.sync(state.busy(), |binding| {
        if tab.id != binding.tab { return None; }
        number(&tab.draft.descriptor, binding.field).map(NumericValue::F32)
    });
}
