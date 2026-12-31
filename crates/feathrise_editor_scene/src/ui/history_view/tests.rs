//! 在真实投影系统中翻页、换签和关闭。列表不发命令，也不接收原输入域已认领的 Esc。
use super::*;
use crate::authoring::{EditorAuthoringSession, EditorCommand, HeightChange};
use feathrise_editor_core::{PresetWorkspaceState, PresetWorkspaceTab};

#[test]
fn history_pages_follow_the_tab_and_never_replay_or_close_on_text_escape() {
    let mut app = crate::ui::action_availability::test_editor_app(true);
    app.add_message::<MouseWheel>().add_message::<ui::NumericInputCommitted>()
        .add_systems(Update, present);
    let world = app.world_mut();
    let panel = world.spawn((HistoryPanel, Node { display: Display::None, ..default() })).id();
    let toggle = world.spawn((HistoryToggle, EditorButtonClick::triggered())).id();
    let back = world.spawn((Control::Previous, EditorButtonClick::default(), Node::default())).id();
    world.spawn((List, Node::default(), ScrollPosition::default(), RelativeCursorPosition::default()));
    let lines: Vec<_> = (0..=PAGE).map(|i| world.spawn((HistoryLine(i), Text::default(), Node::default(),
        TextColor(c::TEXT_PRIMARY))).id()).collect();
    let mut session = world.resource_mut::<EditorAuthoringSession>();
    session.undo.set_saved_start(true);
    for index in 0..PAGE {
        session.undo.push(EditorCommand::TerrainChanged(vec![HeightChange { index, before: 0., after: 1. }]));
    }
    world.run_schedule(Update);
    assert_eq!(world.get::<Node>(panel).unwrap().display, Display::Flex);
    assert!(world.get::<Text>(lines[0]).unwrap().contains(&format!("当前位置 {PAGE}/{PAGE}")));
    assert!(world.get::<Text>(lines[PAGE]).unwrap().contains("当前位置"));
    world.entity_mut(toggle).insert(EditorButtonClick::default());
    world.entity_mut(back).insert(EditorButtonClick::triggered());
    world.run_schedule(Update);
    assert!(world.get::<Text>(lines[PAGE]).unwrap().contains("保存点"));
    assert_eq!(world.resource::<EditorAuthoringSession>().undo.len(), PAGE);
    world.entity_mut(back).insert(EditorButtonClick::default());
    world.insert_resource(EditorLocale::English);
    world.resource_mut::<PresetWorkspaceState>().active_tab = PresetWorkspaceTab::Document;
    world.run_schedule(Update);
    assert_eq!(world.get::<Text>(lines[0]).unwrap().as_str(), EditorLocale::English.text("history.absent"));
    assert!(world.get::<Text>(lines[PAGE]).unwrap().is_empty());
    world.resource_mut::<PresetWorkspaceState>().active_tab = PresetWorkspaceTab::Scene;
    world.resource_mut::<ButtonInput<KeyCode>>().press(KeyCode::Escape);
    world.resource_mut::<feathrise_editor_core::EditorTextInputGuard>().block_shortcuts = true;
    world.run_schedule(Update);
    assert!(world.get::<Text>(lines[0]).unwrap().contains("Saved 0"));
    assert_eq!(world.get::<Node>(panel).unwrap().display, Display::Flex);
    let editor = world.resource::<SceneEditorState>();
    assert!(!editor.undo_requested && !editor.redo_requested && !editor.save_requested && !editor.dirty);
    use feathrise_editor_file_manager_model::resources::{FileManagerState, ProjectPathPicker};
    world.init_resource::<FileManagerState>();
    world.resource_mut::<FileManagerState>().open("ordinary".into());
    world.run_schedule(Update);
    assert_eq!(world.get::<Node>(panel).unwrap().display, Display::Flex);
    let mut picker = bevy::ecs::system::SystemState::<ProjectPathPicker>::new(world);
    picker.get_mut(world).unwrap().open("project".into(), "launch".into());
    world.run_schedule(Update);
    assert_eq!(world.get::<Node>(panel).unwrap().display, Display::None);
}
