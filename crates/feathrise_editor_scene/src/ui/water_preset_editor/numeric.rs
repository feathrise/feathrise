//! 水体标量接入编辑器多功能数值框。公共控件负责键盘、左右拖动与灵敏度，本文只适配草稿。
use super::{WaterNumericField, fields::{commit_field, number, range}, types::*};
use crate::{resources::SceneEditorState, ui::{text_input::EditorTextInputGuard, vegetation_preset_editor::{PresetWorkspaceTab, VegetationPresetEditorState}}};
use bevy::prelude::*;
use feathrise_editor_ui::{ActiveNumericInput, ActiveNumericInputScrub, NumericInputCommitted, NumericInputCommitOutcome,
    NumericInputDisabled, NumericInputEditState, NumericInputScrubConfig, NumericInputSetValue, NumericInputValue,
    NumericScrubFieldOptions, NumericValue, exact_float_input_spec, spawn_localized_numeric_scrub_field};

pub(super) fn spawn(parent: &mut ChildSpawnerCommands, font: &Handle<Font>, tab: &WaterTab, field: WaterPresetField, label: &str) {
    let Some(value) = number(&tab.draft.descriptor, field) else { return; };
    let (min, max) = range(field);
    let speed = if matches!(field, WaterPresetField::WaveWavelength(_) | WaterPresetField::NormalTile(_)) { 0.1 } else { 0.01 };
    let spec = exact_float_input_spec().with_replace_on_first_key(true)
        .with_min(NumericValue::F32(min)).with_max(NumericValue::F32(max));
    let mut options = NumericScrubFieldOptions::new(label, "", NumericValue::F32(value), spec,
        NumericInputScrubConfig::linear(speed, speed / 10.0, min, max, 1.0));
    options.style.height = 24.0;
    let root = spawn_localized_numeric_scrub_field(parent, WaterNumericField { tab: tab.id, field }, font.clone(), options);
    parent.commands().entity(root).entry::<Node>().and_modify(move |mut node| {
        node.min_width = px(0);
        node.max_width = percent(100);
        node.flex_basis = px(if matches!(field, WaterPresetField::BaseColor(_)) { 138.0 } else { 185.0 });
        node.flex_grow = 1.0;
        node.flex_shrink = 1.0;
    });
}

/// 松手/回车只提交所属标签的字段。手势中读取公共控件的候选，让样品即时更新，Esc 恢复原稿。
pub(super) fn read_inputs(
    mut commits: MessageReader<NumericInputCommitted>,
    fields: Query<(&WaterNumericField, &NumericInputEditState, &NumericInputValue), Without<NumericInputDisabled>>,
    owners: (Res<ActiveNumericInput>, Res<ActiveNumericInputScrub>),
    browser: Option<Res<crate::resources::SceneBrowserState>>,
    editor: Res<SceneEditorState>,
    guard: Res<EditorTextInputGuard>,
    workspace: Res<VegetationPresetEditorState>,
    mut state: ResMut<WaterPresetEditorState>,
) {
    let active = workspace.active_tab;
    if state.active_draft(active).is_none() && state.active_field.is_some_and(|f| !f.accepts_text()) {
        state.active_field = None;
        state.input_buffer.clear();
        state.touch_ui();
    }
    if browser.is_some_and(|b| b.dialog.is_some()) || !editor.open || editor.close_requested || state.busy() || guard.block_shortcuts
        || editor.new_scene_dialog_open || editor.pending_scene_transition.is_some() {
        commits.clear();
        return;
    }
    for event in commits.read() {
        let Ok((binding, _, _)) = fields.get(event.entity) else { continue; };
        if active != PresetWorkspaceTab::Water(binding.tab) { continue; }
        if event.outcome == NumericInputCommitOutcome::Accepted && (event.changed || event.edited)
            && let NumericValue::F32(value) = event.value && let Some(draft) = state.active_draft_mut(active)
            && let Err(error) = commit_field(&mut draft.descriptor, binding.field, &value.to_string()) {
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
            && let Err(error) = commit_field(&mut draft.descriptor, WaterPresetField::Label, &name) {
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
    mut commands: Commands, state: Res<WaterPresetEditorState>, workspace: Res<VegetationPresetEditorState>,
    editor: Res<SceneEditorState>, guard: Res<EditorTextInputGuard>,
    browser: Option<Res<crate::resources::SceneBrowserState>>,
    fields: Query<(Entity, &WaterNumericField, &NumericInputValue, Has<NumericInputDisabled>)>,
    owners: (Res<ActiveNumericInput>, Res<ActiveNumericInputScrub>), mut values: MessageWriter<NumericInputSetValue>,
) {
    let active = workspace.active_tab;
    let Some(tab) = state.active_water_tab(active) else { return; };
    let disabled = state.busy() || !editor.open || editor.close_requested || editor.new_scene_dialog_open
        || editor.pending_scene_transition.is_some() || guard.block_shortcuts || browser.is_some_and(|b| b.dialog.is_some());
    for (entity, binding, value, was_disabled) in &fields {
        if binding.tab != tab.id { continue; }
        if disabled != was_disabled {
            if disabled { commands.entity(entity).insert(NumericInputDisabled); }
            else { commands.entity(entity).remove::<NumericInputDisabled>(); }
        }
        if owners.0.entity == Some(entity) || owners.1.entity == Some(entity) { continue; }
        if let Some(n) = number(&tab.draft.descriptor, binding.field) && value.0 != NumericValue::F32(n) {
            values.write(NumericInputSetValue { entity, value: NumericValue::F32(n), cancel_edit: false });
        }
    }
}
