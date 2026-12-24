//! 无窗口运行原属性控件、提交和撤销系统，保留每个选区独立的作者身份。
use super::*;
use crate::viewport::placement_move::interaction_tests;
use bevy::ecs::system::RunSystemOnce;
use feathrise_scene_content::editor_components::Field;
use serde_json::json;

const ID: &str = "example.chest";

fn fixture() -> App {
    let (mut app, _, _) = interaction_tests::app();
    let field = Field {
        default: json!({"coins": 5, "locked": false, "icon": "", "items": []}),
        kind: Kind::Group(
            [
                (
                    "coins".into(),
                    Field {
                        kind: Kind::Integer { min: 0, max: 255 },
                        default: json!(5),
                    },
                ),
                (
                    "locked".into(),
                    Field {
                        kind: Kind::Bool,
                        default: json!(false),
                    },
                ),
                (
                    "icon".into(),
                    Field {
                        kind: Kind::AssetPath,
                        default: json!(""),
                    },
                ),
                (
                    "items".into(),
                    Field {
                        kind: Kind::List(Box::new(Field {
                            kind: Kind::Text,
                            default: json!(""),
                        })),
                        default: json!([]),
                    },
                ),
            ]
            .into(),
        ),
    };
    app.add_plugins((bevy::scene::ScenePlugin, bevy::text::TextPlugin))
        .init_asset::<Image>()
        .init_asset::<bevy::world_serialization::WorldAsset>()
        .init_resource::<feathrise_editor_core::EditorSettings>()
        .init_resource::<InputFocus>()
        .insert_resource(ComponentCatalog([(ID.into(), field)].into()))
        .add_systems(Update, edit);
    app.world_mut().spawn((Panel, Node::default()));
    app.update();
    app
}

fn click(app: &mut App, matches: impl Fn(&Action) -> bool) {
    let world = app.world_mut();
    let entity = world
        .query::<(Entity, &Button)>()
        .iter(world)
        .find(|(_, button)| matches(&button.0))
        .expect("找不到表单按钮")
        .0;
    world.entity_mut(entity).insert(EditorButtonClick::triggered());
    app.update();
    app.update();
}

fn input(app: &mut App, path: &str, text: &str) {
    let world = app.world_mut();
    let (_, mut input) = world
        .query::<(&Input, &mut EditableText)>()
        .iter_mut(world)
        .find(|(input, _)| input.address.pointer == path)
        .unwrap();
    *input = feathrise_editor_ui::single_line_input(text, usize::MAX);
}

fn data(app: &App) -> &ComponentValues {
    &app.world()
        .resource::<EditorAuthoringSession>()
        .draft
        .as_ref()
        .unwrap()
        .placements
        .placements[0]
        .editor
        .components
}

#[test]
fn custom_components_add_edit_validate_undo_redo_and_remove() {
    let mut app = fixture();
    click(&mut app, |action| matches!(action, Action::Add(_)));
    assert_eq!(data(&app)[ID]["coins"], 5);
    input(&mut app, "/coins", "256");
    click(&mut app, |action| matches!(action, Action::Apply));
    assert_eq!(data(&app)[ID]["coins"], 5);
    assert_eq!(app.world().resource::<EditorAuthoringSession>().undo.len(), 1);
    input(&mut app, "/coins", "21");
    click(&mut app, |action| matches!(action, Action::Set(_, _)));
    assert_eq!(data(&app)[ID]["coins"], 21);
    assert_eq!(data(&app)[ID]["locked"], true);
    app.world_mut().resource_mut::<SceneEditorState>().selected_asset = Some("icons/gold.png".into());
    click(&mut app, |action| matches!(action, Action::UseAsset(_)));
    assert_eq!(data(&app)[ID]["icon"], "icons/gold.png");
    click(&mut app, |action| matches!(action, Action::Append(_, _)));
    input(&mut app, "/items/0", "金币");
    click(&mut app, |action| matches!(action, Action::Apply));
    assert_eq!(data(&app)[ID]["items"], json!(["金币"]));
    click(&mut app, |action| matches!(action, Action::DeleteItem(_, _)));
    assert_eq!(data(&app)[ID]["items"], json!([]));
    let before = data(&app).clone();
    click(&mut app, |action| matches!(action, Action::Remove(_)));
    assert!(data(&app).is_empty());
    interaction_tests::batch_undo_resources(&mut app);
    for undo in [true, false] {
        let mut editor = app.world_mut().resource_mut::<SceneEditorState>();
        editor.undo_requested = undo;
        editor.redo_requested = !undo;
        app.world_mut()
            .run_system_once(crate::authoring::apply_undo_redo)
            .unwrap();
        app.update();
        if undo {
            assert_eq!(data(&app), &before);
        } else {
            assert!(data(&app).is_empty());
        }
    }
}

#[test]
fn custom_components_stale_click_and_disconnected_catalog_preserve_data() {
    let mut app = fixture();
    click(&mut app, |action| matches!(action, Action::Add(_)));
    input(&mut app, "/coins", "42");
    app.world_mut().resource_mut::<EditorAuthoringSession>().revision += 1;
    click(&mut app, |action| matches!(action, Action::Apply));
    assert_eq!(data(&app)[ID]["coins"], 5);
    app.world_mut().remove_resource::<ComponentCatalog>();
    app.update();
    assert_eq!(data(&app)[ID]["coins"], 5);
    let world = app.world_mut();
    assert!(world.query::<&Input>().iter(world).next().is_none());
}
