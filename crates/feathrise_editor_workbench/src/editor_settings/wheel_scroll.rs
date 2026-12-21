//! 滚轮步幅沿用公共数值框，作为编辑器个人偏好在首页与工程内共同使用。

use super::numeric::{self, SettingFields};
use feathrise_editor_scene_model::workbench::{SceneEditorSettingsState};
use feathrise_editor_scene_model::workbench::WorkbenchSettingsAccess;
use bevy::prelude::*;
use feathrise_editor_core::{
    MAX_WHEEL_SCROLL_MULTIPLIER, MIN_WHEEL_SCROLL_MULTIPLIER,
    EditorSettings, sanitize_wheel_scroll_multiplier,
};
use feathrise_editor_ui::{
    NumericInputCommitOutcome, NumericInputCommitted, NumericInputDisabled, NumericInputScrubConfig,
    NumericInputSpec, NumericProperty, NumericValue,
};

#[derive(Component)]
pub struct WheelScrollField;

#[derive(Component, Clone, Default)]
pub struct WheelScrollSlot;

pub(super) fn slot() -> impl Scene {
    bsn! { WheelScrollSlot Node { width: percent(100), height: px(26), flex_shrink: 0.0 } }
}

pub(super) fn current_value(settings: &EditorSettings) -> f32 {
    sanitize_wheel_scroll_multiplier(settings.wheel_scroll_multiplier)
}

pub fn setup_wheel_scroll_input(
    mut commands: Commands,
    assets: Res<AssetServer>,
    settings: Res<EditorSettings>,
    slots: Query<Entity, Added<WheelScrollSlot>>,
) {
    for entity in &slots {
        let min = MIN_WHEEL_SCROLL_MULTIPLIER;
        let max = MAX_WHEEL_SCROLL_MULTIPLIER;
        let spec = NumericInputSpec::f32(3)
            .with_min(NumericValue::F32(min))
            .with_max(NumericValue::F32(max))
            .with_replace_on_first_key(true);
        // 倍率跨两个数量级，保留低倍率的指数微调速度和工程倍率键。
        let property = NumericProperty::new("", "倍率", spec,
            NumericInputScrubConfig::exponential(0.01, 0.01, min, max, 1.0));
        let font = feathrise_editor_core::editor_font(&assets, super::FONT_PATH);
        commands.entity(entity).with_children(|parent| {
            let root = numeric::mount(parent, WheelScrollField, font, property, current_value(&settings));
            parent.commands().entity(root).insert(NumericInputDisabled);
        });
    }
}

#[derive(bevy::ecs::system::SystemParam)]
pub struct WheelInput<'w, 's> {
    commits: MessageReader<'w, 's, NumericInputCommitted>,
    fields: Query<'w, 's, (), With<WheelScrollField>>,
    modal: ResMut<'w, SceneEditorSettingsState>,
    settings: ResMut<'w, EditorSettings>,
    access: Option<Res<'w, WorkbenchSettingsAccess>>,
}

pub fn handle_wheel_scroll_input(editor: crate::WorkbenchState, params: WheelInput) {
    let WheelInput { mut commits, fields, mut modal, mut settings, access } = params;
    if !numeric::editable(&editor, &modal, access.as_deref()) {
        commits.clear(); // 换页、关闭或工程切换时丢弃已失效的提交。
        return;
    }
    for event in commits.read().filter(|event| fields.contains(event.entity)) {
        modal.owns_mouse_this_frame = true;
        if event.outcome == NumericInputCommitOutcome::Accepted
            && event.edited
            && let Some(value) = event.value.as_f32().filter(|value| value.is_finite())
        {
            let value = sanitize_wheel_scroll_multiplier(value);
            if settings.wheel_scroll_multiplier != value {
                settings.wheel_scroll_multiplier = value; // 拖动只在松手后触发个人偏好保存。
            }
        }
    }
}

#[derive(bevy::ecs::system::SystemParam)]
pub struct WheelPresentation<'w, 's> {
    fields: SettingFields<'w, 's, WheelScrollField>, settings: Res<'w, EditorSettings>
}

pub fn sync_wheel_scroll_input(editor: crate::WorkbenchState, params: WheelPresentation) {
    let WheelPresentation { mut fields, settings } = params;
    let value = current_value(&settings);
    fields.sync(&editor, |_| value);
}
