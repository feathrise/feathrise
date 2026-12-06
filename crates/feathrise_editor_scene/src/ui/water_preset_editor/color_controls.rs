//! 「资料与水色」的调色控件。滑杆沿用编辑器公共轨道和 Bevy 指针、拖拽、键盘逻辑。
use bevy::{
    input_focus::InputFocus,
    prelude::*,
    text::EditableText,
    ui::FocusPolicy,
    ui_widgets::{
        Slider, SliderPrecision, SliderStep, SliderThumb, SliderValue, TrackClick, ValueChange,
    },
    window::PrimaryWindow,
};
use feathrise_editor_ui::{InteractionButton, SliderVisual, spawn_slider_with_visual};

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

#[derive(Component)]
#[require(Slider { track_click: TrackClick::Snap, ..default() }, SliderStep(0.01), SliderPrecision(3))]
pub(super) struct ColorSlider {
    pub(super) tab: u64,
    pub(super) channel: usize,
}
#[derive(Component)]
#[require(SliderThumb)]
pub(super) struct ColorThumb(usize);
#[derive(Component)]
pub(super) struct PickerBody;
#[derive(Component)]
pub(super) struct ColorChip;
#[derive(Component)]
pub(super) struct HexValue;

fn track_style() -> SliderVisual {
    SliderVisual {
        track_width: 145.0,
        track_height: 8.0,
        thumb_width: 10.0,
        thumb_height: 16.0,
        ..default()
    }
}

fn slider(parent: &mut ChildSpawnerCommands, font: &Handle<Font>, tab: &WaterTab, channel: usize) {
    let style = track_style();
    spawn_slider_with_visual(
        parent,
        ColorSlider {
            tab: tab.id,
            channel,
        },
        ColorThumb(channel),
        font.clone(),
        (style.track_width - style.thumb_width) * tab.draft.descriptor.base_color_srgba[channel],
        &[],
        style,
    );
}

pub(super) fn spawn(
    parent: &mut ChildSpawnerCommands,
    font: &Handle<Font>,
    state: &WaterPresetEditorState,
    tab: &WaterTab,
) {
    let descriptor = &tab.draft.descriptor;
    let [r, g, b, _] = descriptor.base_color_srgba;
    let rgb = Srgba::rgb(r, g, b);
    row(parent, |fields| {
        fields
            .spawn((
                InteractionButton,
                WaterPresetButton(WaterPresetAction::ToggleColorPicker),
                WaterButtonKind::Ordinary,
                FocusPolicy::Block,
                Node {
                    height: px(25),
                    align_items: AlignItems::Center,
                    padding: UiRect::horizontal(px(6)),
                    column_gap: px(6),
                    border: UiRect::all(px(1)),
                    ..default()
                },
                BackgroundColor(colors::INPUT_BG),
                BorderColor::all(colors::COPPER_BORDER_WEAK),
            ))
            .with_children(|button| {
                button.spawn((
                    ColorChip,
                    Node {
                        width: px(22),
                        height: px(15),
                        border: UiRect::all(px(1)),
                        ..default()
                    },
                    BackgroundColor(rgb.into()),
                    BorderColor::all(colors::COPPER_BORDER),
                    Pickable::IGNORE,
                ));
                button.spawn((
                    HexValue,
                    Text::new(rgb.to_hex()),
                    text_font(font, 11.0),
                    TextColor(colors::TEXT_VALUE),
                    Pickable::IGNORE,
                ));
            });
        for (channel, label) in ["水色 R", "水色 G", "水色 B"].into_iter().enumerate() {
            field(
                fields,
                font,
                state,
                tab,
                label,
                WaterPresetField::BaseColor(channel),
            );
        }
    });
    parent
        .spawn((
            PickerBody,
            Node {
                display: if tab.color_picker_open {
                    Display::Flex
                } else {
                    Display::None
                },
                width: percent(100),
                flex_wrap: FlexWrap::Wrap,
                column_gap: px(14),
                row_gap: px(4),
                padding: UiRect::vertical(px(5)),
                ..default()
            },
        ))
        .with_children(|picker| {
            for (channel, label) in ["R", "G", "B"].into_iter().enumerate() {
                picker
                    .spawn(Node {
                        align_items: AlignItems::Center,
                        column_gap: px(5),
                        min_height: px(24),
                        ..default()
                    })
                    .with_children(|pair| {
                        pair.spawn((
                            Text::new(label),
                            text_font(font, 11.0),
                            TextColor(colors::TEXT_MUTED),
                        ));
                        slider(pair, font, tab, channel);
                    });
            }
        });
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
            .with_children(|bar| slider(bar, font, tab, 3));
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
    let active = workspace.active_tab;
    if !editor.open
        || active != PresetWorkspaceTab::Water(slider.tab)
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
    mut commands: Commands,
    state: Res<WaterPresetEditorState>,
    workspace: Res<VegetationPresetEditorState>,
    sample: Res<WaterPresetLivePreview>,
    mut seen: Local<Option<(u64, u64)>>,
    mut chip: Query<&mut BackgroundColor, With<ColorChip>>,
    mut hex: Query<&mut Text, With<HexValue>>,
    mut picker: Query<&mut Node, (With<PickerBody>, Without<ColorThumb>, Without<ColorSlider>)>,
    mut sliders: Query<(Entity, &ColorSlider, &SliderValue, &mut Node), Without<ColorThumb>>,
    mut thumbs: Query<(&ColorThumb, &mut Node, &mut UiTransform)>,
) {
    let key = (state.ui_revision, workspace.ui_revision);
    if *seen == Some(key) {
        return;
    }
    let Some(tab) = state.active_water_tab(workspace.active_tab) else {
        return;
    };
    let Ok(mut chip) = chip.single_mut() else {
        return;
    };
    *seen = Some(key);
    let rgba = sample
        .color(&tab.draft.descriptor.id)
        .unwrap_or(tab.draft.descriptor.base_color_srgba);
    let rgb = Srgba::rgb(rgba[0], rgba[1], rgba[2]);
    chip.0 = rgb.into();
    if let Ok(mut hex) = hex.single_mut() {
        hex.0 = rgb.to_hex();
    }
    if let Ok(mut body) = picker.single_mut() {
        body.display = if tab.color_picker_open {
            Display::Flex
        } else {
            Display::None
        };
    }
    for (entity, slider, value, mut track) in &mut sliders {
        if slider.channel == 3 {
            track.width = percent(100);
        }
        let next = rgba[slider.channel];
        if value.0 != next {
            commands.entity(entity).insert(SliderValue(next));
        }
    }
    for (thumb, mut node, mut transform) in &mut thumbs {
        // 百分比按轨道与手柄各自宽度计算，两端在任何正文宽度下都对齐。
        let fraction = 100.0 * rgba[thumb.0];
        node.left = percent(fraction);
        transform.translation.x = percent(-fraction);
    }
}
