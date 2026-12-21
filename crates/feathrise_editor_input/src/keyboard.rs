//! 只读取焦点实体，统一分配文本、数值、候选和普通快捷键的所有权。

use bevy::{ecs::system::SystemParam, input_focus::InputFocus, prelude::*, text::EditableText};
use feathrise_editor_core::{EditorShortcutAction, EditorTextInput, EditorTextInputGuard};
use feathrise_editor_scene_model::input::TextEscape;
use feathrise_editor_ui::ActiveNumericInput;

#[derive(SystemParam)]
pub struct NativeFocus<'w, 's> {
    focus: Option<Res<'w, InputFocus>>,
    text: Query<'w, 's, (), Or<(With<EditorTextInput>, With<EditableText>)>>,
    ime: Option<Res<'w, EditorTextInputGuard>>,
    escape: Option<Res<'w, TextEscape>>,
    numeric: Option<Res<'w, ActiveNumericInput>>,
}

impl NativeFocus<'_, '_> {
    pub fn owner(&self, domain: bool, water: bool) -> FieldOwner {
        if self.ime.as_ref().is_some_and(|ime| ime.block_shortcuts)
            || self.escape.as_ref().is_some_and(|escape| escape.captured())
            || domain
        {
            return FieldOwner::Other;
        }
        let focus = self.focus.as_ref().and_then(|focus| focus.get());
        if let Some(root) = self.numeric.as_ref().and_then(|active| active.entity) {
            return FieldOwner::Number(root);
        }
        if water {
            return FieldOwner::Water(focus);
        }
        if focus.is_some_and(|id| self.text.contains(id)) {
            return FieldOwner::Other;
        }
        FieldOwner::Free
    }
}

pub enum FieldOwner {
    Free,
    Number(Entity),
    Water(Option<Entity>),
    Other,
}

pub enum Shortcuts {
    Editor,
    SaveOnly,
}

impl Shortcuts {
    pub fn allows(&self, action: EditorShortcutAction) -> bool {
        matches!(self, Self::Editor) || action == EditorShortcutAction::Save
    }
}

impl FieldOwner {
    pub fn shortcuts(
        self,
        mouse_blocked: bool,
        water_number: impl Fn(Entity) -> bool,
        water_field: impl Fn(Option<Entity>) -> bool,
    ) -> Option<Shortcuts> {
        // 水体预设允许直接保存本标签正在输入的值。鼠标捕获时只放行保存意图，
        // 是否为可提交的环境拖动仍由公共命令分派核实，不能绕开可用性检查。
        match self {
            FieldOwner::Free if !mouse_blocked => Some(Shortcuts::Editor),
            FieldOwner::Free => Some(Shortcuts::SaveOnly),
            FieldOwner::Number(entity) if water_number(entity) => Some(Shortcuts::SaveOnly),
            FieldOwner::Water(focus) if water_field(focus) => Some(Shortcuts::SaveOnly),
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
