//! 独立画布使用正式文档插件和真实控件。换代前按下的按钮不能改写新的同名草稿。
use super::*;
use super::super::{components::DocumentCenterHost, tests::Fixture, types::ExpandedDocument};
use bevy::{
    input_focus::InputFocus,
    picking::events::{PointerCancel, PointerClick, PointerDrag, PointerDragEnd, PointerDragStart},
};
use feathrise_editor_core::PresetWorkspaceTab;
use feathrise_editor_documents_model::ui_layout::Action;
use feathrise_editor_ui::EditorButtonClick;
use feathrise_ui_bsn::WidgetKind;
use std::time::{Duration, Instant};

#[test]
fn only_explicit_rust_ui_documents_enter_the_canvas() {
    let source = UiLayout::default().to_rust();
    assert!(is_document("ui/menu.rs", &source));
    assert!(is_document("ui/menu.RS", &source));
    assert!(is_document("ui/legacy.bsn", "#root Node {}"));
    assert!(!is_document("src/main.rs", "fn main() {}"));
    assert!(!is_document("src/main.rs", "// example: bsn!\nfn main() {}"));
    assert!(!is_document("notes.txt", &source));
}

fn ready(app: &mut App) {
    let begin = Instant::now();
    loop {
        app.update();
        let state = app.world().resource::<UiLayouts>();
        if state.job.is_none() && state.layout.is_some() { return; }
        assert!(begin.elapsed() < Duration::from_secs(5), "界面未就绪，{}", state.notice);
        std::thread::yield_now();
    }
}

fn click(app: &mut App, action: Action) {
    let world = app.world_mut();
    // 两次点击都要有已完成原生编辑的属性表单，避免换代用例仅因输入尚在排队而通过。
    let mut fields = world.query_filtered::<&bevy::text::EditableText, With<Field>>();
    assert!(fields.iter(world).all(|field| !input_pending(field)));
    let button = world.query::<(Entity, &Action)>().iter(world)
        .find(|(_, found)| **found == action).expect("画布缺少正式按钮").0;
    world.entity_mut(button).insert(EditorButtonClick::triggered());
}

#[test]
fn installed_layout_rejects_reopened_controls_and_edits_only_the_current_draft() {
    let fixture = Fixture::new();
    let path = "menu.rs";
    let original = UiLayout::default().to_rust() + "\nconst USER_CODE: usize = 42;\n";
    std::fs::write(fixture.root.join(path), &original).unwrap();
    let mut document = fixture.document_at(path);
    document.mode = ViewMode::Preview;
    let mut app = App::new();
    // EditableText::new 会排队光标定位，沿用正式 TextPlugin 在 PostUpdate 消费。
    app.add_plugins((MinimalPlugins, bevy::asset::AssetPlugin::default(), bevy::text::TextPlugin,
        feathrise_editor_documents::DocumentsEditorPlugin))
        .init_resource::<InputFocus>()
        .add_message::<PointerClick>().add_message::<PointerDragStart>().add_message::<PointerDrag>()
        .add_message::<PointerDragEnd>().add_message::<PointerCancel>()
        .insert_resource(SceneEditorState { open: true, ..default() })
        .insert_resource(DocumentState {
            root: fixture.root.clone(), active: Some(path.into()), documents: vec![document],
            expanded: Some(ExpandedDocument { id: 1, path: path.into(), return_tab: PresetWorkspaceTab::Scene }),
            central_active: true, visible: true, ..default()
        })
        .configure_sets(Update, (SceneEditorSystemSet::Input, SceneEditorSystemSet::Tasks,
            SceneEditorSystemSet::Presentation).chain());
    assert!(!app.world().contains_resource::<UiLayouts>());
    install(&mut app);
    app.world_mut().spawn(DocumentCenterHost);
    ready(&mut app);
    click(&mut app, Action::Source);
    let mut reopened = fixture.document_at(path);
    reopened.generation += 1;
    reopened.mode = ViewMode::Preview;
    app.world_mut().resource_mut::<DocumentState>().documents[0] = reopened;
    ready(&mut app);
    assert_eq!(app.world().resource::<DocumentState>().current().unwrap().mode, ViewMode::Preview);
    assert_eq!(app.world().resource::<UiLayouts>().key.as_ref().unwrap().generation, 2);
    click(&mut app, Action::Insert(WidgetKind::Text));
    ready(&mut app);
    let doc = app.world().resource::<DocumentState>().current().unwrap();
    assert!(doc.history.can_undo() && doc.dirty());
    assert!(doc.source.ends_with("const USER_CODE: usize = 42;\n"));
    assert!(UiLayout::parse_document(&doc.source).unwrap().root.find("widget_1").is_some());
    assert_eq!(std::fs::read_to_string(fixture.root.join(path)).unwrap(), original);
}
