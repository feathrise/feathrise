//! 无窗口夹具通过正式按钮和文件事务核对图编辑、历史与保存重开。

use super::*;
use crate::{
    resources::SceneEditorState,
    ui::asset_preview::documents::{json, session, tests::Fixture},
};
use bevy::{asset::AssetApp, input_focus::InputFocus};
use feathrise_editor_ui::EditorButtonClick;

fn wait(app: &mut App, ready: impl Fn(&World) -> bool) {
    for _ in 0..1000 {
        app.update();
        if ready(app.world()) { return; }
        std::thread::sleep(std::time::Duration::from_millis(1));
    }
    panic!("动画控制器的真实后台操作尚未结清");
}

fn click(app: &mut App, action: view::Action) {
    let button = app.world_mut().spawn((action, EditorButtonClick::triggered())).id();
    app.update();
    app.world_mut().despawn(button);
}

fn settled(world: &World) -> bool {
    let studio = world.resource::<Studio>();
    studio.definition.is_some() && studio.job.is_none()
        && studio.key == active(world.resource::<DocumentState>())
}

#[test]
fn controller_graph_input_history_and_saved_reopen() {
    const PATH: &str = "角色.animation_controller.json";
    let fixture = Fixture::new();
    std::fs::write(fixture.root.join(PATH), serde_json::to_vec(&ControllerDefinition::humanoid_template()).unwrap()).unwrap();
    let mut editor = SceneEditorState::default();
    editor.open = true;
    let mut document = fixture.document_at(PATH);
    document.mode = ViewMode::Preview;
    let mut app = App::new();
    app.add_plugins((MinimalPlugins, AssetPlugin::default()))
        .init_asset::<ControllerAsset>()
        .init_resource::<Studio>()
        .init_resource::<InputFocus>()
        .insert_resource(editor)
        .insert_resource(feathrise_editor_documents::content_operations())
        .insert_resource(DocumentState {
            root: fixture.root.clone(), active: Some(PATH.into()), central_active: true, visible: true,
            documents: vec![document], ..default()
        })
        .add_systems(Update, (view::input, session::drive_tasks, json::drive, sync).chain());
    wait(&mut app, settled);

    click(&mut app, view::Action::NewState);
    wait(&mut app, settled);
    let Some(Selection::State(new)) = app.world().resource::<Studio>().selected.clone() else { panic!("新状态未选中"); };
    let studio = app.world().resource::<Studio>();
    let layer = studio.layer().unwrap();
    let new_top = layer.states.iter().find(|state| state.id == new).unwrap().position[1];
    assert!(layer.states.iter().filter(|state| state.id != new)
        .all(|state| state.position[1] + view::CARD.y < new_top));
    click(&mut app, view::Action::Port("walk".into()));
    click(&mut app, view::Action::State(new.clone()));
    wait(&mut app, settled);
    let connected = |world: &World| {
        world.resource::<Studio>().layer().unwrap().transitions.iter()
            .any(|edge| edge.from == "walk" && edge.to == new)
    };
    assert!(connected(app.world()));
    click(&mut app, view::Action::Undo);
    wait(&mut app, settled);
    assert!(!connected(app.world()));
    click(&mut app, view::Action::Redo);
    wait(&mut app, settled);
    assert!(connected(app.world()));

    click(&mut app, view::Action::Save);
    wait(&mut app, |world| !world.resource::<DocumentState>().current().unwrap().dirty());
    let bytes = std::fs::read(fixture.root.join(PATH)).unwrap();
    let saved: ControllerDefinition = serde_json::from_slice(&bytes).unwrap();
    assert!(saved.layers[0].states.iter().any(|state| state.id == new));

    let old = app.world().resource::<DocumentState>().current().unwrap().generation;
    app.world_mut().resource_mut::<DocumentState>().request_load(PATH.into());
    wait(&mut app, |world| {
        settled(world) && world.resource::<DocumentState>().current().is_some_and(|doc| doc.generation != old)
    });
    assert!(connected(app.world()));
}
