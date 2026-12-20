//! 布局工具栏和属性表单。交互模式切换只改本地状态，文档写入交回原工作区。
use bevy::{input_focus::InputFocus, prelude::*, text::EditableText};
use feathrise_editor_documents_model::ui_layout::{Action, Edit, Field, LayoutInput, Request, UiLayouts, input_pending};
use feathrise_editor_ui::EditorButtonClick;
use feathrise_ui_bsn::UiLayoutAction;

pub(super) fn buttons(
    mut input: ResMut<LayoutInput>,
    mut state: ResMut<UiLayouts>,
    buttons: Query<(&Action, &EditorButtonClick), Changed<EditorButtonClick>>,
    inputs: Query<(&Field, &EditableText)>,
    mut focus: ResMut<InputFocus>,
    mut preview: MessageReader<UiLayoutAction>,
) {
    if !input.active {
        preview.clear();
        return;
    }
    if let Some(action) = preview.read().filter(|action| action.preview).last() {
        state.notice = format!("预览触发 {}", action.name);
    }
    let Some(action) = buttons
        .iter()
        .find_map(|(action, click)| click.is_clicked().then(|| action.clone()))
    else {
        return;
    };
    if state.edit_pending() {
        state.notice = "正在采用上一笔界面编辑".into();
        return;
    }
    if inputs.iter().any(|(_, text)| input_pending(text)) {
        return;
    }
    focus.clear();
    let edit = match action {
        Action::KeepDraft | Action::Reload | Action::Source => {
            input.request = Some(match action {
                Action::KeepDraft => Request::KeepDraft,
                Action::Reload => Request::Reload,
                _ => Request::Source,
            });
            return;
        }
        Action::Preview(interactive) => {
            state.interactive = interactive;
            return;
        }
        Action::Narrow(narrow) => {
            state.narrow = narrow;
            state.design = false;
            return;
        }
        Action::Design => {
            state.design = true;
            state.narrow = false;
            return;
        }
        _ if state.interactive => return,
        Action::Select(id) => {
            state.selected = id;
            return;
        }
        Action::Insert(kind) => Edit::Insert(kind),
        Action::Remove => Edit::Remove,
        Action::Shift(delta) => Edit::Shift(delta),
        Action::Direction => Edit::Direction,
        Action::Properties => Edit::Properties(
            inputs
                .iter()
                .map(|(field, input)| (*field, input.value().to_string()))
                .collect(),
        ),
    };
    if input.editable { input.request = Some(Request::Edit(edit)); }
}
