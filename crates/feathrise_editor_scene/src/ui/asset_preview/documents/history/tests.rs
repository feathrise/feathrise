//! 撤销保存点、中文字节选区、分组边界、内存上限与官方输入/多文件缓存回归。

use feathrise_editor_ui::UiInteraction;
use super::super::{
    components::DocumentSource,
    native,
    resources::{DocumentInputs, DocumentState},
    session,
    types::*,
};
use super::{Selection, control, resources::HistoryCapture};
use feathrise_editor_documents_model::session::history::fixture_document as document;
use bevy::{
    input_focus::{FocusCause, InputFocus},
    prelude::*,
    text::{EditableText, FontCx, LayoutCx, TextEdit},
};

fn app(source: &str) -> (App, Entity) {
    let doc = document(source);
    let key = doc.source_key();
    let mut font = FontCx::default();
    let bytes = feathrise_runtime::app::default_font::DEFAULT_FONT_BYTES.to_vec();
    let asset = Font::from_bytes(bytes);
    font.context.collection.register_fonts(asset.data, None);
    font.set_sans_serif_family("Noto Sans CJK SC").unwrap();
    let mut layout = LayoutCx::default();
    let mut text = EditableText::default();
    text.allow_newlines = true;
    text.editor.set_text(doc.source_text());
    text.editor
        .driver(&mut font.context, &mut layout.0)
        .move_to_text_end();
    let mut app = App::new();
    app.insert_resource(feathrise_editor_documents::content_operations());
    app.add_plugins(MinimalPlugins)
        .insert_resource(font)
        .insert_resource(layout)
        .init_resource::<bevy::clipboard::Clipboard>()
        .init_resource::<HistoryCapture>()
        .init_resource::<DocumentInputs>()
        .init_resource::<InputFocus>()
        .init_resource::<ButtonInput<KeyCode>>()
        .init_resource::<crate::resources::EditorTextInputGuard>()
        .init_resource::<crate::resources::SceneEditorNumericScrubMouseGuard>()
        .init_resource::<crate::resources::SceneEditorSettingsState>()
        .insert_resource(crate::resources::SceneEditorState {
            open: true,
            ..default()
        })
        .insert_resource(DocumentState {
            active: Some(doc.path.clone()),
            documents: vec![doc],
            visible: true,
            ..default()
        })
        .add_systems(
            Update,
            (
                control::prepare,
                bevy::text::apply_text_edits,
                session::capture_edits,
                control::input,
                native::bind,
            )
                .chain(),
        );
    let source = app
        .world_mut()
        .spawn((
            DocumentSource { key: Some(key) },
            text,
            ComputedNode::default(),
        ))
        .id();
    app.world_mut()
        .resource_mut::<InputFocus>()
        .set(source, FocusCause::Navigated);
    (app, source)
}

fn chord(app: &mut App, key: KeyCode, shift: bool) {
    let mut keys = app.world_mut().resource_mut::<ButtonInput<KeyCode>>();
    keys.press(KeyCode::ControlLeft);
    if shift {
        keys.press(KeyCode::ShiftLeft);
    }
    keys.press(key);
    app.update();
    let mut keys = app.world_mut().resource_mut::<ButtonInput<KeyCode>>();
    keys.release_all();
    keys.clear();
}

fn insert(app: &mut App, source: Entity, value: &str) {
    app.world_mut()
        .get_mut::<EditableText>(source)
        .unwrap()
        .queue_edit(TextEdit::Insert(value.into()));
    app.update();
}

#[test]
fn history_official_input_groups_typing_and_supports_both_redo_shortcuts() {
    let (mut app, source) = app("原文");
    insert(&mut app, source, "a");
    insert(&mut app, source, "b");
    assert_eq!(
        super::validation_lengths(&app.world().resource::<DocumentState>().current().unwrap().history).0,
        1
    );
    chord(&mut app, KeyCode::KeyZ, false);
    assert_eq!(
        app.world().get::<EditableText>(source).unwrap().value(),
        "原文"
    );
    assert!(
        !app.world()
            .resource::<DocumentState>()
            .current()
            .unwrap()
            .dirty()
    );
    chord(&mut app, KeyCode::KeyY, false);
    assert_eq!(
        app.world().get::<EditableText>(source).unwrap().value(),
        "原文ab"
    );
    chord(&mut app, KeyCode::KeyZ, false);
    chord(&mut app, KeyCode::KeyZ, true);
    assert_eq!(
        app.world().get::<EditableText>(source).unwrap().value(),
        "原文ab"
    );
}

#[test]
fn history_native_paste_and_delete_are_independent_without_using_system_clipboard() {
    let (mut app, source) = app("前文");
    insert(&mut app, source, "a");
    app.world_mut()
        .get_mut::<EditableText>(source)
        .unwrap()
        .pending_paste = Some(bevy::clipboard::ClipboardRead::Ready(Ok(
        "粘贴\n两行".into()
    )));
    app.update(); // 用官方跨帧粘贴回执，不读写用户剪贴板。
    assert_eq!(
        app.world().get::<EditableText>(source).unwrap().value(),
        "前文a粘贴\n两行"
    );
    app.world_mut()
        .get_mut::<EditableText>(source)
        .unwrap()
        .queue_edit(TextEdit::Backspace);
    app.update();
    chord(&mut app, KeyCode::KeyZ, false);
    assert_eq!(
        app.world().get::<EditableText>(source).unwrap().value(),
        "前文a粘贴\n两行"
    );
    chord(&mut app, KeyCode::KeyZ, false);
    assert_eq!(
        app.world().get::<EditableText>(source).unwrap().value(),
        "前文a"
    );
    chord(&mut app, KeyCode::KeyZ, false);
    assert_eq!(
        app.world().get::<EditableText>(source).unwrap().value(),
        "前文"
    );
}

#[test]
fn history_ime_candidates_never_enter_journal_and_commit_is_one_separate_step() {
    let (mut app, source) = app("中文");
    insert(&mut app, source, "a");
    app.world_mut()
        .get_mut::<EditableText>(source)
        .unwrap()
        .queue_edit(TextEdit::ImeSetCompose {
            value: "候选".into(),
            cursor: None,
        });
    app.update();
    assert_eq!(
        app.world()
            .resource::<DocumentState>()
            .current()
            .unwrap()
            .source_text(),
        "中文a"
    );
    assert_eq!(
        super::validation_lengths(&app.world().resource::<DocumentState>().current().unwrap().history).0,
        1
    );
    chord(&mut app, KeyCode::KeyZ, false);
    assert!(
        app.world()
            .get::<EditableText>(source)
            .unwrap()
            .is_composing()
    );
    app.world_mut()
        .get_mut::<EditableText>(source)
        .unwrap()
        .queue_edit(TextEdit::ImeCommit {
            value: "确认".into(),
        });
    app.update();
    assert_eq!(
        app.world().get::<EditableText>(source).unwrap().value(),
        "中文a确认"
    );
    chord(&mut app, KeyCode::KeyZ, false);
    assert_eq!(
        app.world().get::<EditableText>(source).unwrap().value(),
        "中文a"
    );
    assert_eq!(
        Selection::read(app.world().get::<EditableText>(source).unwrap()),
        Selection {
            anchor: 7,
            focus: 7
        }
    );
}

#[test]
fn history_hidden_modal_and_other_input_focus_do_not_consume_document_undo() {
    for blocked in 0..4 {
        let (mut app, source) = app("原文");
        insert(&mut app, source, "a");
        match blocked {
            0 => app.world_mut().resource_mut::<DocumentState>().visible = false,
            1 => {
                app.world_mut()
                    .resource_mut::<crate::resources::SceneEditorSettingsState>()
                    .open = true
            }
            2 => {
                app.world_mut()
                    .resource_mut::<crate::resources::EditorTextInputGuard>()
                    .block_shortcuts = true
            }
            _ => {
                let field = app.world_mut().spawn(EditableText::default()).id();
                app.world_mut()
                    .resource_mut::<InputFocus>()
                    .set(field, FocusCause::Navigated);
            }
        }
        chord(&mut app, KeyCode::KeyZ, false);
        assert_eq!(
            app.world()
                .resource::<DocumentState>()
                .current()
                .unwrap()
                .source_text(),
            "原文a"
        );
    }
}

#[test]
fn history_file_switch_restores_native_state_and_keeps_each_journal_independent() {
    let (mut app, source) = app("甲");
    insert(&mut app, source, "a");
    let first = app
        .world()
        .resource::<DocumentState>()
        .active
        .clone()
        .unwrap();
    let mut second = document("乙");
    second.path = "second.rs".into();
    {
        let mut docs = app.world_mut().resource_mut::<DocumentState>();
        docs.active = Some(second.path.clone());
        docs.documents.push(second);
    }
    app.update();
    app.update(); // 正式bind移动原生状态，再采用新文件TextStart队列。
    insert(&mut app, source, "b");
    chord(&mut app, KeyCode::KeyZ, false);
    assert_eq!(
        app.world().get::<EditableText>(source).unwrap().value(),
        "乙"
    );
    app.world_mut().resource_mut::<DocumentState>().active = Some(first);
    app.update();
    app.update();
    assert_eq!(
        app.world().get::<EditableText>(source).unwrap().value(),
        "甲a"
    );
    chord(&mut app, KeyCode::KeyZ, false);
    assert_eq!(
        app.world().get::<EditableText>(source).unwrap().value(),
        "甲"
    );
    let docs = app.world().resource::<DocumentState>();
    assert_eq!(docs.documents[1].source_text(), "乙");
    assert!(docs.documents[1].history.can_redo());
}

#[test]
fn history_noop_input_and_cursor_motion_do_not_record_content() {
    let (mut app, source) = app("中文\n正文");
    app.update();
    app.world_mut()
        .get_mut::<EditableText>(source)
        .unwrap()
        .queue_edit(TextEdit::TextStart(false));
    app.update();
    let doc = app.world().resource::<DocumentState>().current().unwrap();
    assert!(!doc.history.can_undo());
    assert!(!doc.dirty());
    assert_eq!(doc.revision, 0);
}

#[test]
fn history_native_ime_replacement_restores_reverse_unicode_selection() {
    let (mut app, source) = app("中文你好");
    let mut font = app.world_mut().remove_resource::<FontCx>().unwrap();
    let mut layout = app.world_mut().remove_resource::<LayoutCx>().unwrap();
    app.world_mut()
        .get_mut::<EditableText>(source)
        .unwrap()
        .editor
        .driver(&mut font.context, &mut layout.0)
        .select_byte_range(6, 0);
    app.insert_resource(font).insert_resource(layout);
    app.world_mut()
        .get_mut::<EditableText>(source)
        .unwrap()
        .queue_edit(TextEdit::ImeSetCompose {
            value: "候选".into(),
            cursor: None,
        });
    app.update();
    assert!(
        !app.world()
            .resource::<DocumentState>()
            .current()
            .unwrap()
            .dirty()
    );
    app.world_mut()
        .get_mut::<EditableText>(source)
        .unwrap()
        .queue_edit(TextEdit::ImeCommit {
            value: "替换".into(),
        });
    app.update();
    assert_eq!(
        app.world().get::<EditableText>(source).unwrap().value(),
        "替换你好"
    );
    chord(&mut app, KeyCode::KeyZ, false);
    assert_eq!(
        app.world().get::<EditableText>(source).unwrap().value(),
        "中文你好"
    );
    assert_eq!(
        Selection::read(app.world().get::<EditableText>(source).unwrap()),
        Selection {
            anchor: 6,
            focus: 0
        }
    );
    assert!(
        !app.world()
            .resource::<DocumentState>()
            .current()
            .unwrap()
            .dirty()
    );
}

fn ui_app(mode: ViewMode) -> (App, Entity, Entity, Entity) {
    let (mut app, source) = app("// feathrise-ui: editable\n// 原文\n");
    insert(&mut app, source, "// 修改\n");
    let key = {
        let mut docs = app.world_mut().resource_mut::<DocumentState>();
        let doc = docs.current_mut().unwrap();
        doc.path = "layout.rs".into();
        doc.mode = mode;
        let key = doc.source_key();
        docs.active = Some(key.path.clone());
        docs.central_active = true;
        docs.expanded = Some(ExpandedDocument {
            id: 1, path: key.path.clone(),
            return_tab: crate::ui::vegetation_preset_editor::PresetWorkspaceTab::Scene,
        });
        key
    };
    app.world_mut().get_mut::<DocumentSource>(source).unwrap().key = Some(key);
    super::super::commands::install_test_controls(&mut app);
    let undo = app.world_mut().spawn((
        crate::components::SceneEditorActionButton(crate::types::EditorAction::Undo),
        feathrise_editor_ui::EditorButtonClick::default(),
    )).id();
    let redo = app.world_mut().spawn((
        crate::components::SceneEditorActionButton(crate::types::EditorAction::Redo),
        feathrise_editor_ui::EditorButtonClick::default(),
    )).id();
    app.update();
    app.update();
    (app, source, undo, redo)
}

fn shared_click(app: &mut App, entity: Entity) {
    app.world_mut().entity_mut(entity).insert(feathrise_editor_ui::EditorButtonClick::triggered());
    app.update();
    app.world_mut().entity_mut(entity).insert(feathrise_editor_ui::EditorButtonClick::default());
    app.update();
}

#[test]
fn local_text_history_rejects_pressed_undo_and_redo_after_another_edit() {
    use feathrise_editor_ui::EditorButtonClick;
    use super::components::HistoryAction;
    let (mut app, source) = app("原文");
    app.add_systems(Update, super::super::commands::bind.after(session::capture_edits).before(control::input));
    let undo = app.world_mut().spawn((HistoryAction::Undo, EditorButtonClick::default())).id();
    let redo = app.world_mut().spawn((HistoryAction::Redo, EditorButtonClick::default())).id();
    insert(&mut app, source, "甲");
    app.world_mut().entity_mut(undo).insert(EditorButtonClick::triggered());
    app.world_mut().entity_mut(redo).insert(EditorButtonClick::triggered());
    insert(&mut app, source, "乙");
    for button in [undo, redo] {
        assert!(!app.world().get::<EditorButtonClick>(button).unwrap().is_clicked());
    }
    assert_eq!(app.world().get::<EditableText>(source).unwrap().value(), "原文甲乙");
    shared_click(&mut app, undo);
    assert!(app.world().resource::<DocumentState>().current().unwrap().history.can_redo());
    shared_click(&mut app, redo);
    assert_eq!(app.world().get::<EditableText>(source).unwrap().value(), "原文甲乙");
}

#[test]
fn shared_ui_history_uses_canvas_and_source_journal_and_restores_native_selection() {
    let original = "// feathrise-ui: editable\n// 原文\n";
    for mode in [ViewMode::Preview, ViewMode::Edit] {
        let (mut app, source, undo, redo) = ui_app(mode);
        shared_click(&mut app, undo);
        assert_eq!(app.world().resource::<DocumentState>().current().unwrap().source_text(), original);
        assert!(!app.world().resource::<DocumentState>().current().unwrap().dirty());
        if mode == ViewMode::Edit {
            let text = app.world().get::<EditableText>(source).unwrap();
            assert_eq!(text.value(), original);
            assert_eq!(Selection::read(text), Selection { anchor: original.len(), focus: original.len() });
        }
        shared_click(&mut app, redo);
        let doc = app.world().resource::<DocumentState>().current().unwrap();
        assert_eq!(doc.source_text(), format!("{original}// 修改\n"));
        assert!(doc.dirty());
    }
}

#[test]
fn shared_ui_history_cancels_old_file_generation_click_and_keeps_other_input_shortcuts() {
    let (mut app, _source, undo, _redo) = ui_app(ViewMode::Preview);
    app.world_mut().resource_mut::<DocumentState>().current_mut().unwrap().generation += 1;
    shared_click(&mut app, undo);
    assert!(app.world().resource::<DocumentState>().current().unwrap().dirty(), "旧代次点击必须失效");
    let field = app.world_mut().spawn(EditableText::default()).id();
    app.world_mut().resource_mut::<InputFocus>().set(field, FocusCause::Navigated);
    chord(&mut app, KeyCode::KeyZ, false);
    assert!(app.world().resource::<DocumentState>().current().unwrap().dirty(), "属性或查找输入不能撤销画布");
    app.world_mut().resource_mut::<InputFocus>().clear();
    chord(&mut app, KeyCode::KeyZ, false);
    assert!(!app.world().resource::<DocumentState>().current().unwrap().dirty());
}

#[test]
fn shared_ui_history_uses_configured_shortcuts_without_falling_back_to_scene() {
    use feathrise_editor_core::{EditorKeyBinding, EditorSettings, EditorShortcutAction};
    let (mut app, source, _undo, _redo) = ui_app(ViewMode::Edit);
    app.world_mut().resource_mut::<InputFocus>().set(source, FocusCause::Navigated);
    let ctrl = |key| Some(EditorKeyBinding { control: true, ..EditorKeyBinding::plain(key) });
    let mut settings = app.world_mut().resource_mut::<EditorSettings>();
    settings.editor_keybindings.assign(EditorShortcutAction::Undo, ctrl(KeyCode::KeyK)).unwrap();
    settings.editor_keybindings.assign(EditorShortcutAction::Redo, ctrl(KeyCode::KeyJ)).unwrap();
    let dirty = |app: &App| app.world().resource::<DocumentState>().current().unwrap().dirty();
    chord(&mut app, KeyCode::KeyZ, false);
    assert!(dirty(&app));
    chord(&mut app, KeyCode::KeyK, false);
    assert!(!dirty(&app));
    chord(&mut app, KeyCode::KeyZ, true);
    assert!(!dirty(&app));
    chord(&mut app, KeyCode::KeyJ, false);
    assert!(dirty(&app));
    let editor = app.world().resource::<crate::resources::SceneEditorState>();
    assert!(!editor.undo_requested && !editor.redo_requested);
}

#[test]
fn shared_ui_history_waits_for_native_input_and_ime_confirmation() {
    let (mut app, source, undo, _redo) = ui_app(ViewMode::Edit);
    app.world_mut().resource_mut::<crate::resources::EditorTextInputGuard>().block_shortcuts = true;
    shared_click(&mut app, undo);
    assert!(app.world().resource::<DocumentState>().current().unwrap().dirty());
    app.world_mut().resource_mut::<crate::resources::EditorTextInputGuard>().block_shortcuts = false;
    app.world_mut().get_mut::<EditableText>(source).unwrap().queue_edit(TextEdit::ImeSetCompose {
        value: "候选".into(), cursor: None,
    });
    app.update();
    shared_click(&mut app, undo);
    assert!(app.world().get::<EditableText>(source).unwrap().is_composing());
    assert!(app.world().resource::<DocumentState>().current().unwrap().dirty());
}

#[test]
fn shared_ui_history_waits_for_property_paste_and_queued_edits_in_both_modes() {
    let dispatch = |app: &mut App| {
        app.world_mut().run_system_cached(crate::ui::actions::handle_editor_action_buttons).unwrap();
        app.world_mut().run_system_cached(super::super::commands::receive).unwrap();
    };
    for mode in [ViewMode::Preview, ViewMode::Edit] {
        for redo in [false, true] {
            for paste in [false, true] {
                let (mut app, _source, undo, redo_button) = ui_app(mode);
                if redo { shared_click(&mut app, undo); }
                let button = if redo { redo_button } else { undo };
                let before = app.world().resource::<DocumentState>().current().unwrap().revision;
                let mut text = EditableText::new("100%");
                if paste {
                    text.pending_paste = Some(bevy::clipboard::ClipboardRead::Ready(Ok("80%".into())));
                } else {
                    text.queue_edit(TextEdit::Insert("80%".into()));
                }
                let field = app.world_mut().spawn((super::super::ui_layout::Field::Width, text)).id();
                app.world_mut().entity_mut(button).insert(feathrise_editor_ui::EditorButtonClick::triggered());
                // 定点停在官方队列采用之前，验证真实历史接收端拒绝跨过属性输入。
                dispatch(&mut app);
                assert_eq!(app.world().resource::<DocumentState>().current().unwrap().revision, before);
                {
                    let mut text = app.world_mut().get_mut::<EditableText>(field).unwrap();
                    assert!(text.pending_paste.is_some() || !text.pending_edits.is_empty());
                    text.pending_paste = None;
                    text.pending_edits.clear();
                }
                dispatch(&mut app);
                assert_eq!(app.world().resource::<DocumentState>().current().unwrap().revision, before,
                    "输入完成后不能补发已经拒收的旧点击");
                app.world_mut().entity_mut(button).insert(feathrise_editor_ui::EditorButtonClick::triggered());
                dispatch(&mut app);
                assert!(app.world().resource::<DocumentState>().current().unwrap().revision > before);
            }
        }
    }
}

/// 完整GPU夹具通过真实键盘消息验证控件路由；不直接调用travel伪造界面结果。
pub(in super::super) fn gpu_chord(app: &mut App, window: Entity, code: KeyCode, shift: bool) {
    use bevy::input::{
        ButtonState,
        keyboard::{Key, KeyboardInput},
    };
    let mut chord = vec![(KeyCode::ControlLeft, Key::Control)];
    if shift {
        chord.push((KeyCode::ShiftLeft, Key::Shift));
    }
    chord.push((
        code,
        Key::Character(if code == KeyCode::KeyY { "y" } else { "z" }.into()),
    ));
    for (code, key) in &chord {
        app.world_mut().write_message(KeyboardInput {
            key_code: *code,
            logical_key: key.clone(),
            state: ButtonState::Pressed,
            text: None,
            repeat: false,
            window,
        });
    }
    app.update();
    for (code, key) in chord {
        app.world_mut().write_message(KeyboardInput {
            key_code: code,
            logical_key: key,
            state: ButtonState::Released,
            text: None,
            repeat: false,
            window,
        });
    }
    app.update();
}

pub(in super::super) fn gpu_assert_history(app: &mut App, window: Entity, source: Entity) {
    let before = "fn main() {\n    println!(\"第二文件\");\n}\n";
    let after = format!("{before}// 第二份草稿\n");
    assert_eq!(
        app.world().get::<EditableText>(source).unwrap().value(),
        after.as_str()
    );
    app.world_mut()
        .resource_mut::<InputFocus>()
        .set(source, FocusCause::Navigated);
    let revision = app
        .world()
        .resource::<DocumentState>()
        .current()
        .unwrap()
        .revision;
    gpu_chord(app, window, KeyCode::KeyZ, false);
    assert_eq!(
        app.world().get::<EditableText>(source).unwrap().value(),
        before
    );
    assert!(
        !app.world()
            .resource::<DocumentState>()
            .current()
            .unwrap()
            .dirty()
    );
    assert!(
        app.world()
            .resource::<DocumentState>()
            .current()
            .unwrap()
            .revision
            > revision
    );
    gpu_chord(app, window, KeyCode::KeyY, false);
    assert_eq!(
        app.world().get::<EditableText>(source).unwrap().value(),
        after.as_str()
    );
    gpu_chord(app, window, KeyCode::KeyZ, false);
    gpu_chord(app, window, KeyCode::KeyZ, true);
    assert_eq!(
        app.world().get::<EditableText>(source).unwrap().value(),
        after.as_str()
    );
    assert!(
        app.world()
            .resource::<DocumentState>()
            .current()
            .unwrap()
            .dirty()
    );
}

pub(in super::super) fn gpu_click_history(
    app: &mut App,
    window: Entity,
    camera: Entity,
    redo: bool,
) {
    use super::components::HistoryAction;
    use super::super::super::tab_menu::gpu_pointer_frame;
    use bevy::{ecs::system::RunSystemOnce, input::ButtonState};
    let action = if redo {
        HistoryAction::Redo
    } else {
        HistoryAction::Undo
    };
    let (entity, position) = {
        let world = app.world_mut();
        let mut buttons = world.query::<(Entity, &HistoryAction, &UiGlobalTransform)>();
        let (entity, _, transform) = buttons
            .iter(world)
            .find(|(_, candidate, _)| **candidate == action)
            .unwrap();
        (entity, transform.affine().translation)
    };
    gpu_pointer_frame(app, window, camera, position, Some((MouseButton::Left, ButtonState::Pressed)));
    assert_eq!(
        *app.world().get::<UiInteraction>(entity).unwrap(),
        UiInteraction::Pressed,
        "真实鼠标必须命中撤销/重做按钮"
    );
    app.world_mut().run_system_once(control::input).unwrap();
    app.world_mut().resource_mut::<ButtonInput<MouseButton>>().clear();
    gpu_pointer_frame(app, window, camera, position, Some((MouseButton::Left, ButtonState::Released)));
    app.world_mut().run_system_once(control::input).unwrap();
    app.world_mut()
        .resource_mut::<ButtonInput<MouseButton>>()
        .clear();
    app.update();
}
