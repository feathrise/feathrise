//! 全局LOD设置只写偏好；数值收口、隐藏取消和同帧鼠标所有权沿用正式模态协议。

use feathrise_editor_ui::UiInteraction;
use crate::ui::editor_settings::numeric::{self, SettingFields};
use feathrise_editor_ui::{EditorButtonClick, localization::EditorLocale};
use super::components::*;
use bevy::prelude::*;
use crate::resources::{SceneEditorSettingsState, SceneEditorState};
use feathrise_editor_core::EditorSettings;
use feathrise_settings::{ MeshLodSettings};
use feathrise_editor_ui::{
    ActiveNumericInput, ActiveNumericInputScrub, NumericInputCommitOutcome, NumericInputCommitted, NumericProperty,
};
use crate::ui::theme as colors;

impl MeshLodField {
    pub(super) fn mount(self, parent: &mut ChildSpawnerCommands, font: Handle<Font>, settings: MeshLodSettings) {
        let (label, unit, min, max, step) = self.config();
        let property = NumericProperty::linear(label, unit, 4, (min, max), step, step);
        numeric::mount(parent, self, font, property, self.value(settings));
    }
}

pub(crate) fn setup_mesh_lod_inputs(
    mut commands: Commands, server: Res<AssetServer>, settings: Res<EditorSettings>,
    slots: Query<(Entity, &Slot), Added<Slot>>,
) {
    for (entity, slot) in &slots {
        let font = feathrise_editor_core::editor_font(&server, crate::ui::scene::FONT_PATH);
        commands.entity(entity).with_children(|parent| {
            slot.0.mount(parent, font, settings.render.mesh_lod.sanitized());
        });
    }
}

pub(crate) fn handle_mesh_lod_inputs(
    editor: Res<SceneEditorState>, mut modal: ResMut<SceneEditorSettingsState>,
    mut settings: ResMut<EditorSettings>, fields: Query<&MeshLodField>,
    mut commits: MessageReader<NumericInputCommitted>,
    buttons: Query<(&EditorButtonClick, &ActionButton), Changed<EditorButtonClick>>,
    numeric: Res<ActiveNumericInput>, scrub: Res<ActiveNumericInputScrub>,
    access: Option<Res<crate::workbench::WorkbenchSettingsAccess>>,
) {
    let visible = numeric::editable(&editor, &modal, access.as_deref());
    for event in commits.read() {
        let Ok(field) = fields.get(event.entity) else { continue; };
        if !visible { continue; }
        modal.owns_mouse_this_frame = true;
        if event.outcome != NumericInputCommitOutcome::Accepted || !event.edited { continue; }
        let (_, _, min, max, _) = field.config();
        let Some(value) = event.value.as_f32().filter(|value| value.is_finite() && (min..=max).contains(value)) else { continue; };
        let mut next = settings.render.mesh_lod.sanitized();
        field.set(&mut next, value);
        if settings.render.mesh_lod != next { settings.render.mesh_lod = next; }
    }
    if !visible || numeric.entity.is_some() || scrub.entity.is_some() { return; }
    for (interaction, button) in &buttons {
        if !interaction.is_clicked() { continue; }
        let mut next = settings.render.mesh_lod.sanitized();
        match button.0 {
            Action::Display => next.display_enabled = !next.display_enabled,
            Action::Collision => next.collision_enabled = !next.collision_enabled,
            Action::Reset => next = MeshLodSettings::default(),
        }
        if settings.render.mesh_lod != next { settings.render.mesh_lod = next; }
        modal.owns_mouse_this_frame = true;
        break;
    }
}

pub(crate) fn sync_mesh_lod_inputs(
    mut fields: SettingFields<MeshLodField>,
    settings: Res<EditorSettings>,
    mut labels: Query<(&ActionLabel, &mut Text)>,
    mut buttons: Query<(&ActionButton, &UiInteraction, &mut BackgroundColor, &mut BorderColor)>,
    locale: Option<Res<EditorLocale>>,
) {
    let policy = settings.render.mesh_lod.sanitized();
    fields.sync(|field| field.value(policy));
    let locale = locale.as_deref().copied().unwrap_or_default();
    for (label, mut text) in &mut labels {
        let key = match label.0 {
            Action::Display if policy.display_enabled => "label.display-lod-on",
            Action::Display => "label.display-lod-original",
            Action::Collision if policy.collision_enabled => "label.collision-lod-on",
            Action::Collision => "label.collision-lod-original",
            Action::Reset => "label.reset-mesh-lod",
        };
        let value = locale.text(key);
        if text.0 != value { text.0 = value.into(); }
    }
    for (button, interaction, mut background, mut border) in &mut buttons {
        let selected = match button.0 { Action::Display => policy.display_enabled, Action::Collision => policy.collision_enabled, Action::Reset => false };
        let color = match (*interaction, selected) {
            (UiInteraction::Pressed, _) => colors::SELECT_BG_PRESSED,
            (UiInteraction::Hovered, _) => colors::BUTTON_DEV_SMALL_HOVERED,
            (UiInteraction::None, true) => colors::SELECT_BG,
            _ => colors::BUTTON_DEV_SMALL_NORMAL,
        };
        if background.0 != color { background.0 = color; }
        let wanted = BorderColor::all(if selected { colors::COPPER_BORDER } else { colors::COPPER_BORDER_WEAK });
        if *border != wanted { *border = wanted; }
    }
}
