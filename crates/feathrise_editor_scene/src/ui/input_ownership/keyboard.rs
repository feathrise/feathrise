//! 键盘输入优先交给模态、组合输入和当前字段。业务快捷键只消费允许的动作。

use super::EditorModals;
use crate::{
    authoring::WaterNetworkEditState,
    game_authoring::scene_interaction::SceneInteractionState,
    resources::{EditorTextInputGuard, SceneEditorNumericScrubMouseGuard, SceneEditorState},
    ui::{
        building_presets::BuildingPresetEditorState,
        file_manager::FileManagerState,
        surface_preset_editor::SurfacePresetEditorState,
        text_input::EditorTextInput,
        vegetation_preset_editor::VegetationPresetEditorState,
        water_preset_editor::{WaterNumericField, WaterPresetButton, WaterPresetEditorState},
    },
};
use bevy::{ecs::system::SystemParam, input_focus::InputFocus, prelude::*, text::EditableText};
use feathrise_editor_core::{EditorShortcutAction, PresetWorkspaceTab};
use feathrise_editor_ui::ActiveNumericInput;

/// Bevy 在分发 Esc 时先清除文本焦点。仅为这次按键保留原接收者，避免其他输入区认领它。
#[derive(Resource, Default, PartialEq)]
pub(crate) struct TextEscape(Option<Entity>);

impl TextEscape {
    pub(crate) fn install(app: &mut App) {
        app.init_resource::<Self>().add_systems(PreUpdate, Self::capture
            .after(bevy::input::InputSystems)
            .before(bevy::input_focus::InputFocusSystems::Dispatch));
    }

    fn capture(
        keys: Option<Res<ButtonInput<KeyCode>>>, focus: Option<Res<InputFocus>>,
        inputs: Query<&EditableText>, mut escape: ResMut<Self>,
    ) {
        let owner = keys.filter(|keys| keys.just_pressed(KeyCode::Escape))
            .and_then(|_| focus?.get())
            .filter(|&entity| inputs.get(entity).is_ok_and(|text| !text.is_composing()));
        escape.set_if_neq(Self(owner));
    }

    // 同帧焦点若已交给另一个控件，旧控件不能再靠这次 Esc 抢回焦点。
    pub(crate) fn owner(focus: &InputFocus, escape: Option<&Self>) -> Option<Entity> {
        let Some(original) = escape.and_then(|escape| escape.0) else { return focus.get(); };
        focus.get().is_none_or(|current| current == original).then_some(original)
    }
}

/// 原生文本、公共数值框和领域编辑器都能拥有输入。只查询当前焦点实体，不遍历表单。
#[derive(SystemParam)]
pub(crate) struct FieldFocus<'w, 's> {
    focus: Option<Res<'w, InputFocus>>,
    text: Query<'w, 's, (), Or<(With<EditorTextInput>, With<EditableText>)>>,
    ime: Option<Res<'w, EditorTextInputGuard>>,
    escape: Option<Res<'w, TextEscape>>,
    numeric: Option<Res<'w, ActiveNumericInput>>,
    domain: Option<Res<'w, SceneInteractionState>>,
    vegetation: Option<Res<'w, VegetationPresetEditorState>>,
    surface: Option<Res<'w, SurfacePresetEditorState>>,
    water: Option<Res<'w, WaterPresetEditorState>>,
    building: Option<Res<'w, BuildingPresetEditorState>>,
}

impl FieldFocus<'_, '_> {
    fn owner(&self) -> FieldOwner {
        if self.ime.as_ref().is_some_and(|ime| ime.block_shortcuts)
            || self.escape.as_ref().is_some_and(|escape| escape.0.is_some())
            || self.domain.as_ref().is_some_and(|state| state.text_input_active)
            || self.vegetation.as_ref().is_some_and(|state| state.text_input_active())
            || self.surface.as_ref().is_some_and(|state| state.text_input_active())
            || self.building.as_ref().is_some_and(|state| state.text_input_active())
        {
            return FieldOwner::Other;
        }
        let focus = self.focus.as_ref().and_then(|focus| focus.get());
        if let Some(root) = self.numeric.as_ref().and_then(|active| active.entity) {
            return FieldOwner::Number(root);
        }
        if self.water.as_ref().is_some_and(|state| state.text_input_active()) {
            return FieldOwner::Water(focus);
        }
        if focus.is_some_and(|id| self.text.contains(id)) {
            return FieldOwner::Other;
        }
        FieldOwner::Free
    }

    pub(crate) fn occupied(&self) -> bool {
        !matches!(self.owner(), FieldOwner::Free)
    }
}

enum FieldOwner {
    Free,
    Number(Entity),
    Water(Option<Entity>),
    Other,
}

#[derive(SystemParam)]
pub(crate) struct ShortcutGate<'w, 's> {
    modals: EditorModals<'w>,
    fields: FieldFocus<'w, 's>,
    mouse: Res<'w, SceneEditorNumericScrubMouseGuard>,
    files: Option<Res<'w, FileManagerState>>,
    documents: Option<Res<'w, crate::ui::asset_preview::DocumentState>>,
    tool_labels: Option<Res<'w, crate::game_authoring::DomainToolLabels>>,
    sidebar: Option<Res<'w, crate::ui::sidebars::SceneEditorSidebarState>>,
    network: Option<Res<'w, WaterNetworkEditState>>,
    water_numbers: Query<'w, 's, &'static WaterNumericField>,
    water_fields: Query<'w, 's, (), With<WaterPresetButton>>,
}

pub(crate) enum Shortcuts {
    Editor,
    SaveOnly,
}

impl Shortcuts {
    pub(crate) fn allows(&self, action: EditorShortcutAction) -> bool {
        matches!(self, Self::Editor) || action == EditorShortcutAction::Save
    }
}

impl ShortcutGate<'_, '_> {
    pub(crate) fn document_owns_shortcuts(&self) -> bool {
        self.documents.as_ref().is_some_and(|state| state.owns_shortcuts())
    }

    pub(crate) fn local_owner(&self) -> bool {
        self.document_owns_shortcuts()
            || self.sidebar.as_ref().zip(self.tool_labels.as_ref()).is_some_and(|(sidebar, labels)| {
                matches!(sidebar.left, crate::ui::sidebars::EditorLeftSidebarTab::Domain(id)
                    if labels.0.contains_key(id) && sidebar.tool_page_visible(sidebar.left))
            })
    }

    pub(crate) fn allowed(&self, editor: &SceneEditorState, tab: PresetWorkspaceTab) -> Option<Shortcuts> {
        if self.modals.blocks_background(editor) || self.modals.deletion_busy()
            || self.files.as_ref().is_some_and(|state| state.owns_keyboard())
            || self.network.as_ref().is_some_and(|state| state.dragging())
            || editor.water_level_input_target.is_some()
        {
            return None;
        }
        // 水体预设允许直接保存本标签正在输入的值。鼠标捕获时只放行保存意图，
        // 是否为可提交的环境拖动仍由公共命令分派核实，不能绕开可用性检查。
        match self.fields.owner() {
            FieldOwner::Free if !self.mouse.blocked() => Some(Shortcuts::Editor),
            FieldOwner::Free => Some(Shortcuts::SaveOnly),
            FieldOwner::Number(entity) if self.water_numbers.get(entity)
                .is_ok_and(|binding| tab == PresetWorkspaceTab::Water(binding.tab)) => Some(Shortcuts::SaveOnly),
            FieldOwner::Water(focus) if matches!(tab, PresetWorkspaceTab::Water(_))
                && focus.is_none_or(|id| self.water_fields.contains(id)) => Some(Shortcuts::SaveOnly),
            _ => None,
        }
    }
}

#[cfg(test)]
#[test]
fn escape_from_a_blurred_field_expires_without_transferring_to_another_panel() {
    let mut app = App::new();
    TextEscape::install(&mut app);
    let original = app.world_mut().spawn(EditableText::default()).id();
    let other = app.world_mut().spawn(EditableText::default()).id();
    let mut keys = ButtonInput::default();
    keys.press(KeyCode::Escape);
    app.insert_resource(InputFocus::from_entity(original)).insert_resource(keys);
    app.update();
    let owner = |app: &App| TextEscape::owner(app.world().resource(), app.world().get_resource());

    // 模拟原生文本框处理 Esc 后清空焦点，以及同帧另一窗口主动获取焦点。
    app.world_mut().resource_mut::<InputFocus>().clear();
    assert_eq!(owner(&app), Some(original));
    app.insert_resource(InputFocus::from_entity(other));
    assert_eq!(owner(&app), None);
    app.world_mut().resource_mut::<InputFocus>().clear();
    app.world_mut().resource_mut::<ButtonInput<KeyCode>>().clear();
    app.update();
    assert_eq!(owner(&app), None);
}
