//! 设置模态中的手柄吸附字段；复用专业数值控件、取消协议与已有自动保存链。

use super::numeric::{self, SettingFields};
use feathrise_editor_scene_model::workbench::{SceneEditorSettingsState};
use bevy::prelude::*;
use feathrise_editor_ui::{NumericInputCommitOutcome, NumericInputCommitted, NumericProperty};
use feathrise_editor_core::EditorSettings;
use feathrise_editor_core::EditorSnapSettings;

#[derive(Component, Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum SnapField {
    #[default]
    Translation,
    Rotation,
    Scale,
}
#[derive(Component, Clone, Default)]
pub struct SnapInputSlot(SnapField);

impl SnapField {
    pub(super) fn value(self, snap: EditorSnapSettings) -> f32 {
        match self {
            Self::Translation => snap.translation_meters,
            Self::Rotation => snap.rotation_degrees,
            Self::Scale => snap.scale_factor,
        }
    }
    fn set(self, snap: &mut EditorSnapSettings, value: f32) {
        match self {
            Self::Translation => snap.translation_meters = value,
            Self::Rotation => snap.rotation_degrees = value,
            Self::Scale => snap.scale_factor = value,
        }
    }
    pub fn mount(self, parent: &mut ChildSpawnerCommands, font: Handle<Font>, settings: EditorSnapSettings) {
        let (label, unit, min, max, step) = self.config();
        // 首键覆盖回显，避免把 2.5 追加到原来的 1.000 后。拖动和键入共用同一范围。
        let property = NumericProperty::linear(label, unit, 3, (min, max), step, step);
        numeric::mount(parent, self, font, property, self.value(settings));
    }

    fn config(self) -> (&'static str, &'static str, f32, f32, f32) {
        match self {
            Self::Translation => ("移动步长", "米", 0.001, 1000.0, 0.01),
            Self::Rotation => ("旋转步长", "°", 0.1, 180.0, 1.0),
            Self::Scale => ("缩放步长", "倍率", 0.001, 1.0, 0.01),
        }
    }
}

pub(super) fn input_slot(field: SnapField) -> impl Scene {
    bsn! { SnapInputSlot(field) Node { width: percent(100), height: px(26), flex_shrink: 0.0 } }
}

pub fn setup_snap_inputs(
    mut commands: Commands,
    assets: Res<AssetServer>,
    settings: Res<EditorSettings>,
    slots: Query<(Entity, &SnapInputSlot), Added<SnapInputSlot>>,
) {
    for (entity, slot) in &slots {
        let font = feathrise_editor_core::editor_font(&assets, super::FONT_PATH);
        commands.entity(entity).with_children(|parent| {
            slot.0.mount(parent, font, settings.editor_snapping.sanitized());
        });
    }
}

#[derive(bevy::ecs::system::SystemParam)]
pub struct SnapInput<'w, 's> {
    commits: MessageReader<'w, 's, NumericInputCommitted>,
    fields: Query<'w, 's, &'static SnapField>,
    modal: ResMut<'w, SceneEditorSettingsState>,
    settings: ResMut<'w, EditorSettings>,
    access: Option<Res<'w, feathrise_editor_scene_model::workbench::WorkbenchSettingsAccess>>,
}

pub fn handle_snap_inputs(editor: crate::WorkbenchState, params: SnapInput) {
    let SnapInput { mut commits, fields, mut modal, mut settings, access } = params;
    // 消息游标始终推进；交接时丢弃旧提交，恢复后不能把同一条消息写进新偏好。
    for event in commits.read() {
        let Ok(field) = fields.get(event.entity) else {
            continue;
        };
        if !numeric::editable(&editor, &modal, access.as_deref()) {
            continue;
        }
        modal.owns_mouse_this_frame = true; // 数值提交/取消不能同帧点透模态或改作者选择。
        if event.outcome != NumericInputCommitOutcome::Accepted {
            continue;
        }
        let Some(value) = event
            .value
            .as_f32()
            .filter(|value| value.is_finite() && *value > 0.0)
        else {
            continue;
        };
        let mut next = settings.editor_snapping.sanitized();
        field.set(&mut next, value);
        let next = next.sanitized();
        if settings.editor_snapping != next {
            settings.editor_snapping = next;
        }
    }
}

#[derive(bevy::ecs::system::SystemParam)]
pub struct SnapPresentation<'w, 's> {
    fields: SettingFields<'w, 's, SnapField>, settings: Res<'w, EditorSettings>
}

pub fn sync_snap_inputs(editor: crate::WorkbenchState, params: SnapPresentation) {
    let SnapPresentation { mut fields, settings } = params;
    let snap = settings.editor_snapping.sanitized();
    fields.sync(&editor, |field| field.value(snap));
}
