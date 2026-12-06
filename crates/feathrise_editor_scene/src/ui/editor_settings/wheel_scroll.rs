//! 滚轮步幅沿用专业数值框；仅在当前工程的常规设置页提交倍率。

use crate::resources::{SceneEditorSettingsState, SceneEditorState};
use crate::workbench::WorkbenchSettingsAccess;
use bevy::prelude::*;
use feathrise_editor_core::{
    DEFAULT_WHEEL_SCROLL_MULTIPLIER, MAX_WHEEL_SCROLL_MULTIPLIER, MIN_WHEEL_SCROLL_MULTIPLIER,
    ProjectInputSettings, sanitize_wheel_scroll_multiplier,
};
use feathrise_editor_ui::{
    ActiveNumericInput, ActiveNumericInputScrub, NumericInputCommitOutcome, NumericInputCommitted,
    NumericInputDisabled, NumericInputScrubConfig, NumericInputSetValue, NumericInputSpec,
    NumericInputValue, NumericScrubFieldOptions, NumericScrubFieldStyle, NumericValue,
    spawn_localized_numeric_scrub_field,
};

#[derive(Component)]
pub(crate) struct WheelScrollField;

#[derive(Component, Clone, Default)]
pub(crate) struct WheelScrollSlot;

pub(super) fn slot() -> impl Scene {
    bsn! { WheelScrollSlot Node { width: percent(100), height: px(26), flex_shrink: 0.0 } }
}

pub(super) fn current_value(project: Option<&ProjectInputSettings>) -> f32 {
    project.map_or(DEFAULT_WHEEL_SCROLL_MULTIPLIER, |project| {
        sanitize_wheel_scroll_multiplier(project.wheel_scroll_multiplier)
    })
}

pub(crate) fn setup_wheel_scroll_input(
    mut commands: Commands,
    assets: Res<AssetServer>,
    project: Option<Res<ProjectInputSettings>>,
    slots: Query<Entity, Added<WheelScrollSlot>>,
) {
    for entity in &slots {
        let min = MIN_WHEEL_SCROLL_MULTIPLIER;
        let max = MAX_WHEEL_SCROLL_MULTIPLIER;
        let spec = NumericInputSpec::f32(3)
            .with_min(NumericValue::F32(min))
            .with_max(NumericValue::F32(max))
            .with_replace_on_first_key(true);
        let options = NumericScrubFieldOptions::new(
            "",
            "倍率",
            NumericValue::F32(current_value(project.as_deref())),
            spec,
            // 倍率跨两个数量级，指数拖动让低倍率也有足够的微调行程。
            NumericInputScrubConfig::exponential(0.01, 0.01, min, max, 1.0),
        )
        .with_style(NumericScrubFieldStyle {
            width: 300.0,
            height: 26.0,
            ..default()
        });
        let font = feathrise_editor_core::editor_font(&assets, super::FONT_PATH);
        commands.entity(entity).with_children(|parent| {
            let field =
                spawn_localized_numeric_scrub_field(parent, WheelScrollField, font, options);
            // 呈现阶段根据实时工程和模态所有权开放。
            parent
                .commands()
                .entity(field)
                .insert(NumericInputDisabled)
                .entry::<Node>()
                .and_modify(|mut node| node.width = percent(100));
        });
    }
}

fn editable(
    editor: &SceneEditorState,
    modal: &SceneEditorSettingsState,
    access: Option<&WorkbenchSettingsAccess>,
) -> bool {
    editor.open
        && !editor.close_requested
        && modal.open
        && !modal.shortcuts
        && !editor.scene_transition_in_progress
        && editor.scene_switch_confirmation.is_none()
        && access.is_none_or(|access| access.editable)
}

pub(crate) fn handle_wheel_scroll_input(
    mut commits: MessageReader<NumericInputCommitted>,
    fields: Query<(), With<WheelScrollField>>,
    editor: Res<SceneEditorState>,
    mut modal: ResMut<SceneEditorSettingsState>,
    project: Option<ResMut<ProjectInputSettings>>,
    access: Option<Res<WorkbenchSettingsAccess>>,
) {
    let Some(mut project) = project.filter(|_| editable(&editor, &modal, access.as_deref())) else {
        commits.clear(); // 换页、关闭或工程切换时丢弃已失效的提交。
        return;
    };
    for event in commits.read().filter(|event| fields.contains(event.entity)) {
        modal.owns_mouse_this_frame = true;
        if event.outcome == NumericInputCommitOutcome::Accepted
            && event.edited
            && let Some(value) = event.value.as_f32().filter(|value| value.is_finite())
        {
            let value = sanitize_wheel_scroll_multiplier(value);
            if project.wheel_scroll_multiplier != value {
                project.wheel_scroll_multiplier = value; // 拖动只在松手后触发工程偏好保存。
            }
        }
    }
}

pub(crate) fn sync_wheel_scroll_input(
    mut commands: Commands,
    editor: Res<SceneEditorState>,
    modal: Res<SceneEditorSettingsState>,
    project: Option<Res<ProjectInputSettings>>,
    active: Res<ActiveNumericInput>,
    scrub: Res<ActiveNumericInputScrub>,
    fields: Query<(Entity, &NumericInputValue, Has<NumericInputDisabled>), With<WheelScrollField>>,
    mut values: MessageWriter<NumericInputSetValue>,
    access: Option<Res<WorkbenchSettingsAccess>>,
) {
    let available = project.is_some() && editable(&editor, &modal, access.as_deref());
    let value = NumericValue::F32(current_value(project.as_deref()));
    for (entity, current, disabled) in &fields {
        if available && disabled {
            commands.entity(entity).remove::<NumericInputDisabled>();
        } else if !available && !disabled {
            commands.entity(entity).insert(NumericInputDisabled);
        }
        let editing = active.entity == Some(entity) || scrub.entity == Some(entity);
        if editing && available {
            continue;
        }
        if editing || current.0 != value {
            // 工程值作回显来源。关闭或切页时取消控件缓冲，避免迟到释放覆盖新状态。
            values.write(NumericInputSetValue {
                entity,
                value,
                cancel_edit: true,
            });
        }
    }
}
