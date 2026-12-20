//! 建筑字段与公共数值框之间的适配。字符、拖动、灵敏度和提交时机均由公共控件处理。

use feathrise_editor_building_model::BuildingOperations;
use super::{
    fields::{MAX_LOCAL_DISTANCE, number},
    interaction::commit_pending_input,
    types::*,
};
use crate::resources::SceneEditorState;
use crate::ui::preset_numeric::{self, Fields, InputGate};
use bevy::{prelude::*, window::PrimaryWindow};
use feathrise_editor_core::{PresetWorkspaceState, PresetWorkspaceTab};
use feathrise_editor_ui::{
    ActiveNumericInput, ActiveNumericInputScrub, NumericInputCommitOutcome, NumericInputCommitted,
    NumericInputDisabled, NumericInputDisplayText, NumericInputEditState, NumericInputScrubConfig,
    NumericInputSetValue, NumericInputValue, NumericProperty, NumericValue,
    exact_float_input_spec,
};

/// 提交必须仍指向控件创建时的标签，尤其不能把旧连接点的索引带到另一个建筑。
#[derive(Component)]
pub(super) struct BuildingNumericField {
    pub(super) tab: u64,
    pub(super) field: BuildingPresetField,
}

pub(super) fn spawn(
    parent: &mut ChildSpawnerCommands,
    font: &Handle<Font>,
    tab: &BuildingTab,
    field: BuildingPresetField,
    label: &str,
    height: f32,
) {
    use BuildingPresetField::*;
    // 拖动按几何语义步进。键入时保留原值交给建筑校验，避免自动夹紧掩盖输入错误。
    let (speed, step, min, max) = match field {
        ConnectionYaw(_) => (1.0, 90.0, -360.0, 360.0),
        EntranceYaw => (1.0, 1.0, -360.0, 360.0),
        FootprintHalfX | FootprintHalfZ | EntranceHalfWidth | EntranceHalfDepth
        | VegetationHalfX | VegetationHalfZ => (0.01, 0.001, 0.001, MAX_LOCAL_DISTANCE),
        FoundationMaxDelta => (0.01, 0.001, 0.0, MAX_LOCAL_DISTANCE),
        _ => (0.01, 0.001, -MAX_LOCAL_DISTANCE, MAX_LOCAL_DISTANCE),
    };
    let property = NumericProperty::new(
        label,
        "",
        exact_float_input_spec(),
        NumericInputScrubConfig::linear(speed, step, min, max, 1.0),
    );
    preset_numeric::spawn(
        parent,
        BuildingNumericField { tab: tab.id, field },
        font,
        property,
        NumericValue::F32(number(&tab.draft.descriptor, field)),
        height,
        200.0,
    );
}

pub(super) fn read_inputs(
    ops: Res<BuildingOperations>,
    mut commits: MessageReader<NumericInputCommitted>,
    mut fields: Query<
        (
            &BuildingNumericField,
            &mut NumericInputEditState,
            &mut NumericInputValue,
        ),
        Without<NumericInputDisabled>,
    >,
    mut active: ResMut<ActiveNumericInput>,
    scrub: Res<ActiveNumericInputScrub>,
    children: Query<&Children>,
    mut displays: Query<&mut Text, With<NumericInputDisplayText>>,
    mut resets: MessageWriter<NumericInputSetValue>,
    mut state: ResMut<BuildingPresetEditorState>,
    mut workspace: ResMut<PresetWorkspaceState>,
    gate: InputGate,
    editor: Res<SceneEditorState>,
    mut windows: Query<&mut Window, With<PrimaryWindow>>,
) {
    let tab = workspace.active_tab;
    let pending = state
        .active_field
        .is_some_and(|field| !field.accepts_text());
    let open = state.active_draft(tab).is_some();
    if !open || gate.blocked(&editor, state.busy()) {
        commits.clear();
        if pending && (!open || active.entity.is_none() && scrub.entity.is_none()) {
            state.active_field = None;
            state.input_buffer.clear();
        }
        return;
    }
    let mut events = commits.read().peekable();
    // 从连接标识进入数值框时，旧文本校验也必须通过。拒绝后不能让后续拖动绕过它。
    if state
        .active_field
        .is_some_and(BuildingPresetField::accepts_text)
    {
        let target = active
            .entity
            .or(scrub.entity)
            .or_else(|| events.peek().map(|event| event.entity));
        if let Some(entity) = target
            && let Ok((binding, _, _)) = fields.get(entity)
            && tab == PresetWorkspaceTab::Building(binding.tab)
            && let Err(error) = commit_pending_input(&ops, &mut state, &mut workspace, &mut windows)
        {
            state.status = error;
            if let Some(draft) = state.active_draft(tab) {
                let value = NumericValue::F32(number(&draft.descriptor, binding.field));
                resets.write(NumericInputSetValue {
                    entity,
                    value,
                    cancel_edit: true,
                });
            }
            events.for_each(drop);
            return;
        }
    }
    for event in events {
        let Ok((binding, mut edit, mut value)) = fields.get_mut(event.entity) else {
            continue;
        };
        if tab != PresetWorkspaceTab::Building(binding.tab) {
            continue;
        }
        let NumericValue::F32(input) = event.value else {
            continue;
        };
        if event.outcome == NumericInputCommitOutcome::Canceled {
            state.status = "已放弃本次建筑字段修改".to_owned();
            continue;
        }
        let Some(draft) = state.active_draft_mut(tab) else {
            continue;
        };
        let previous = number(&draft.descriptor, binding.field);
        let result = match event.outcome {
            NumericInputCommitOutcome::Accepted if event.edited || event.changed => {
                (ops.commit_number)(&mut draft.descriptor, binding.field, input)
            }
            NumericInputCommitOutcome::Rejected => {
                Err("建筑参数数值格式无效，请修正或按 Esc 取消".to_owned())
            }
            _ => continue,
        };
        if let Err(error) = result {
            // 公共控件失焦会清空缓冲。恢复原编辑会话，让无效值阻止本次导航，并允许继续修正或 Esc。
            state.status = error;
            if event.outcome == NumericInputCommitOutcome::Accepted {
                state.input_buffer = input.to_string();
            }
            state.active_field = Some(binding.field);
            value.0 = NumericValue::F32(previous);
            edit.previous_value = value.0;
            edit.buffer.clone_from(&state.input_buffer);
            edit.editing = true;
            edit.edited = true;
            edit.replace_on_next_input = true;
            active.entity = Some(event.entity);
            for child in children.iter_descendants(event.entity) {
                if let Ok(mut text) = displays.get_mut(child) {
                    text.0.clone_from(&edit.buffer);
                    break;
                }
            }
            return;
        }
        if number(&draft.descriptor, binding.field) != previous {
            state.touch_ui();
            workspace.touch_ui();
        }
        state.status = "建筑字段已提交到当前草稿".to_owned();
    }

    let owner = active
        .entity
        .or(scrub.entity)
        .and_then(|id| fields.get(id).ok())
        .filter(|(binding, _, _)| tab == PresetWorkspaceTab::Building(binding.tab));
    let Some((binding, edit, _)) = owner else {
        if pending {
            state.active_field = None;
            state.input_buffer.clear();
        }
        return;
    };
    if state.active_field != Some(binding.field) || state.input_buffer != edit.buffer {
        state.active_field = Some(binding.field);
        state.input_buffer.clone_from(&edit.buffer);
    }
}

/// 只同步当前分区。拖动、编辑中的值归控件所有，松手后回显规范化角度。
pub(super) fn sync_fields(
    state: Res<BuildingPresetEditorState>,
    workspace: Res<PresetWorkspaceState>,
    mut fields: Fields<BuildingNumericField>,
) {
    let Some(tab) = state.active_tab(workspace.active_tab) else {
        return;
    };
    fields.sync(state.busy(), |binding| {
        (tab.id == binding.tab).then(|| NumericValue::F32(number(&tab.draft.descriptor, binding.field)))
    });
}
