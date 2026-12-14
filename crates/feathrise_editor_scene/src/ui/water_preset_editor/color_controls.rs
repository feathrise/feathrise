//! 「资料与水色」的调色控件。滑杆沿用编辑器公共轨道和 Bevy 指针、拖拽、键盘逻辑。
use bevy::{
    input_focus::InputFocus,
    prelude::*,
    text::EditableText,
    ui_widgets::ValueChange,
    window::PrimaryWindow,
};
use crate::ui::color_picker::{ColorSlider, Picker, PickerUi};

use super::{
    components::WaterButtonKind,
    fields::commit_field,
    interaction::commit_pending_input,
    live_preview::WaterPresetLivePreview,
    types::*,
    widgets::{field, row, text_font},
};
use crate::{
    resources::SceneEditorState,
    ui::{
        text_input::EditorTextInputGuard,
        theme as colors,
        vegetation_preset_editor::{PresetWorkspaceTab, VegetationPresetEditorState},
    },
};

pub(super) fn spawn(
    parent: &mut ChildSpawnerCommands,
    font: &Handle<Font>,
    state: &WaterPresetEditorState,
    tab: &WaterTab,
) {
    let descriptor = &tab.draft.descriptor;
    let [r, g, b, _] = descriptor.base_color_srgba;
    let rgb = Srgba::rgb(r, g, b);
    let picker = Picker::Water(tab.id);
    row(parent, |fields| {
        picker.button(fields, font, rgb, (
            WaterPresetButton(WaterPresetAction::ToggleColorPicker), WaterButtonKind::Ordinary,
        ), None);
        for (channel, label) in ["水色 R", "水色 G", "水色 B"].into_iter().enumerate() {
            field(fields, font, state, tab, label, WaterPresetField::BaseColor(channel));
        }
    });
    picker.channels(parent, font, rgb, tab.color_picker_open, |_, _| {});
    row(parent, |alpha| {
        alpha.spawn((
            feathrise_editor_ui::localization::editor_label("透明度 A"),
            text_font(font, 11.0),
            TextColor(colors::TEXT_MUTED),
        ));
        alpha
            .spawn(Node {
                flex_basis: px(125),
                flex_grow: 1.0,
                min_width: px(0),
                align_items: AlignItems::Center,
                ..default()
            })
            .with_children(|bar| picker.slider(bar, font, 3, descriptor.base_color_srgba[3]));
        alpha
            .spawn(Node {
                width: px(130),
                min_width: px(0),
                ..default()
            })
            .with_children(|value| {
                super::numeric::spawn(value, font, tab, WaterPresetField::BaseColor(3), "");
            });
    });
}

/// 控件只接受所属活动标签的输入。键入的数值与拖动走同一字段校验，随后由原样品系统采用。
pub(super) fn change(
    event: On<ValueChange<f32>>,
    controls: Query<&ColorSlider>,
    mut state: ResMut<WaterPresetEditorState>,
    workspace: Res<VegetationPresetEditorState>,
    editor: Res<SceneEditorState>,
    guard: Res<EditorTextInputGuard>,
    names: Query<(Entity, &EditableText), With<WaterPresetButton>>,
    mut focus: ResMut<InputFocus>,
    mut windows: Query<&mut Window, With<PrimaryWindow>>,
) {
    let Ok(slider) = controls.get(event.source) else {
        return;
    };
    let Picker::Water(tab) = slider.target else { return; };
    let active = workspace.active_tab;
    if !editor.open
        || active != PresetWorkspaceTab::Water(tab)
        || state.busy()
        || guard.block_shortcuts
    {
        return;
    }
    let field = WaterPresetField::BaseColor(slider.channel);
    let name = names.single().ok();
    if state.active_field == Some(WaterPresetField::Label)
        && let Some((_, input)) = name
    {
        if input.is_composing() {
            return;
        }
        state.input_buffer = input.value().to_string();
    }
    if state.active_field == Some(field) {
        state.input_buffer = event.value.to_string(); // 拖动当前分量也可直接修正半个数值。
    }
    let result = commit_pending_input(&mut state, active, &mut windows).and_then(|()| {
        let draft = state.active_draft_mut(active).ok_or("水体标签已关闭")?;
        commit_field(&mut draft.descriptor, field, &event.value.to_string())
    });
    if let Err(error) = result {
        state.status = error;
        return;
    }
    if name.is_some_and(|(entity, _)| focus.get() == Some(entity)) {
        focus.clear();
    }
    state.touch_ui();
}

pub(super) fn sync(
    state: Res<WaterPresetEditorState>,
    workspace: Res<VegetationPresetEditorState>,
    sample: Res<WaterPresetLivePreview>,
    mut seen: Local<Option<(u64, u64)>>,
    mut picker: PickerUi,
) {
    let key = (state.ui_revision, workspace.ui_revision);
    if *seen == Some(key) {
        return;
    }
    let Some(tab) = state.active_water_tab(workspace.active_tab) else {
        return;
    };
    let rgba = sample
        .color(&tab.draft.descriptor.id)
        .unwrap_or(tab.draft.descriptor.base_color_srgba);
    if picker.sync(Picker::Water(tab.id), rgba, tab.color_picker_open) {
        *seen = Some(key);
    }
}
