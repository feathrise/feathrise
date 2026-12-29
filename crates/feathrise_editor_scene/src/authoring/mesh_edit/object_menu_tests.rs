//! 真工具栏松手经过菜单归属、可见性与可用性门，再由正式网格输入取走请求。
use super::*;
use crate::authoring::mesh_edit::MeshEditInput;
use crate::viewport::modes;
use feathrise_editor_mesh_model::toolbar::{MeshAdvancedToggle, MeshEditButton};
use ObjectAction::{ClearOperand, Join, MarkOperand};

#[derive(Resource, Default)]
struct Requests(Vec<(ObjectAction, Projection)>);

fn observe(state: Res<MeshEditState>, preview: Res<AssetPreviewState>, mut requests: ResMut<Requests>) {
    if let Some(Object(action)) = state.request {
        requests.0.push((action, projection(&state, &preview)));
    }
}

fn toolbar() -> (App, Entity) {
    let (mut app, node) = pair_scene();
    if !app.is_plugin_added::<bevy::text::TextPlugin>() { app.add_plugins(bevy::text::TextPlugin); }
    if !app.is_plugin_added::<bevy::scene::ScenePlugin>() { app.add_plugins(bevy::scene::ScenePlugin); }
    modes::install_mesh_menu_test(&mut app);
    // 唯一观察点在正式按钮与显示复核之后、原 sample.pipe(handle_input) 之前。
    app.init_resource::<Requests>().add_systems(Update, observe.after(crate::SceneEditorSystemSet::Input).before(MeshEditInput));
    app.world_mut().commands().spawn(Node::default()).with_children(|bar| {
        (OPERATIONS.toolbar.spawn)(bar, &Handle::default(), feathrise_editor_core::viewport::ViewportHost::Scene);
    });
    app.world_mut().flush();
    select(&mut app, node, 1);
    click(&mut app, node, None);
    (app, node)
}

fn click(app: &mut App, node: Entity, action: Option<ObjectAction>) {
    let world = app.world_mut();
    let button = match action {
        None => world.query_filtered::<Entity, With<MeshAdvancedToggle>>().single(world).unwrap(),
        Some(action) => world.query::<(Entity, &MeshEditButton)>().iter(world)
            .find(|(_, button)| button.0 == Object(action)).unwrap().0,
    };
    let mut nodes = world.query::<(&Node, Option<&ChildOf>)>();
    assert!(modes::controls_visible(button, &nodes.query(world)),
        "隐藏按钮 {action:?} 不可点击，显示 {:?}，命令 {:?}，状态 {}",
        world.get::<Node>(button).unwrap().display, world.resource::<Requests>().0, world.resource::<SceneEditorState>().status);
    // 无窗口夹具从公共按钮的合法释放脉冲接入，实际鼠标捕获另由实窗验收。
    world.entity_mut(button).insert(feathrise_editor_ui::EditorButtonClick::triggered());
    fixture::step(app, node, Vec2::ZERO);
    assert!(app.world().resource::<MeshEditState>().request.is_none());
}

fn check(app: &App, marked: bool, join: bool) {
    let state = app.world().resource::<MeshEditState>();
    assert!(!state.moving() && !state.committing());
    assert_eq!(state.object_action_available(ClearOperand), marked);
    assert_eq!(state.object_action_available(Join), join);
    let session = app.world().resource::<EditorAuthoringSession>();
    assert!(session.undo.is_empty() && session.redo.is_empty());
}

fn while_loading(app: &mut App, node: Entity, action: ObjectAction, with_g: bool) -> Handle<Mesh> {
    // 无关资产写入会产生真实事件，内置网格须等 PostUpdate 收口。保留句柄以免引入额外移除。
    let other = app.world_mut().resource_mut::<Assets<Mesh>>().add(Mesh::from(Cuboid::default()));
    if with_g { press(app, KeyCode::KeyG); }
    click(app, node, Some(action));
    assert_eq!(app.world().resource::<Requests>().0.last(), Some(&(action, Projection::Assets)));
    other
}

fn waiting(with_g: bool) -> (App, Entity, Handle<Mesh>) {
    let (mut app, node) = toolbar();
    let before = records(&app).to_vec();
    let other = while_loading(&mut app, node, MarkOperand, with_g);
    check(&app, false, false);
    assert_eq!(records(&app), before);
    (app, node, other)
}

#[test]
fn mark_waits_for_the_same_instance_then_applies_once() {
    for with_g in [false, true] {
        let (mut app, node, _other) = waiting(with_g);
        let before = records(&app).to_vec();
        let source = app.world().resource::<MeshEditState>().surface_source().unwrap().clone();
        fixture::step(&mut app, node, Vec2::ZERO);
        let state = app.world().resource::<MeshEditState>();
        assert!(Arc::ptr_eq(&source, state.surface_source().unwrap()));
        assert_eq!(projection(state, app.world().resource()), Projection::Ready);
        check(&app, true, false);
        // 标记生效的这一帧仍由网格持有松手。下一次点击必须在输入归还后发出。
        assert!(state.releasing_mouse());
        let _refresh = app.world_mut().resource_mut::<Assets<Mesh>>().add(Mesh::from(Cuboid::default()));
        fixture::step(&mut app, node, Vec2::ZERO);
        wait_for_surface(&mut app, node, 1, std::time::Instant::now() + std::time::Duration::from_secs(5));
        let status = &app.world().resource::<SceneEditorState>().status;
        assert_eq!(feathrise_editor_ui::localization::EditorLocale::English.editor_notice(status),
            "Marked B. Press Tab, then edit A in this file.");
        assert!(!app.world().resource::<MeshEditState>().releasing_mouse());
        assert!(!app.world().resource::<crate::resources::SceneEditorNumericScrubMouseGuard>().blocked());
        click(&mut app, node, None);
        click(&mut app, node, Some(ClearOperand));
        for _ in 0..2 { fixture::step(&mut app, node, Vec2::ZERO); }
        check(&app, false, false);
        assert_eq!(app.world().resource::<Requests>().0, [(MarkOperand, Projection::Assets), (ClearOperand, Projection::Ready)]);
        assert_eq!(records(&app), before);
    }
}

#[test]
fn pending_mark_does_not_follow_escape_or_a_new_root_with_the_same_id() {
    for replace in [false, true] {
        let (mut app, node, _other) = waiting(false);
        let before = records(&app).to_vec();
        if replace {
            let item = &before[1];
            let old = app.world().resource::<EditorAuthoringSession>().placement_previews[&item.id];
            let instance = app.world().get::<feathrise_scene::ScenePlacementInstance>(old).unwrap().clone();
            let pose = *app.world().get::<Transform>(old).unwrap();
            app.world_mut().despawn(old);
            let new = app.world_mut().spawn((pose, GlobalTransform::from(pose), Visibility::Inherited, instance)).id();
            document_fixture::attach_visual(&mut app, new, item);
            app.world_mut().resource_mut::<EditorAuthoringSession>().placement_previews.insert(item.id.clone(), new);
            step_until_ready(&mut app, node, Vec2::ZERO);
            wait_for_surface(&mut app, node, 1, std::time::Instant::now() + std::time::Duration::from_secs(5));
            assert_eq!(app.world().resource::<MeshEditState>().projection_base().unwrap().entity, new);
        } else {
            press(&mut app, KeyCode::Escape);
        }
        for _ in 0..3 { fixture::step(&mut app, node, Vec2::ZERO); }
        check(&app, false, false);
        assert_eq!(app.world().resource::<Requests>().0, [(MarkOperand, Projection::Assets)]);
        assert_eq!(records(&app), before);
    }
}

fn pair_with_operand() -> (App, Entity) {
    let (mut app, node) = toolbar();
    click(&mut app, node, Some(MarkOperand));
    check(&app, true, false);
    press(&mut app, KeyCode::Tab);
    fixture::step(&mut app, node, Vec2::ZERO);
    select(&mut app, node, 2);
    check(&app, true, true);
    (app, node)
}

#[test]
fn cancelling_a_ready_mark_on_release_keeps_the_previous_operand() {
    let (mut app, node) = pair_with_operand();
    let before = records(&app).to_vec();
    for button in [MouseButton::Right, MouseButton::Middle] {
        click(&mut app, node, None);
        app.world_mut().resource_mut::<ButtonInput<MouseButton>>().press(button);
        if button == MouseButton::Middle {
            app.world_mut().resource_mut::<ButtonInput<MouseButton>>().release(button);
        }
        click(&mut app, node, Some(MarkOperand));
        check(&app, true, true);
        if button == MouseButton::Right {
            app.world_mut().resource_mut::<ButtonInput<MouseButton>>().release(button);
        }
        fixture::step(&mut app, node, Vec2::ZERO);
        check(&app, true, true);
    }
    assert_eq!(app.world().resource::<Requests>().0, vec![(MarkOperand, Projection::Ready); 3]);
    assert_eq!(records(&app), before);
}

#[test]
fn join_cannot_borrow_g_during_asset_refresh_or_run_later() {
    let (mut app, node) = pair_with_operand();
    let before = records(&app).to_vec();
    click(&mut app, node, None);
    let _other = while_loading(&mut app, node, Join, true);
    let status = &app.world().resource::<SceneEditorState>().status;
    assert_eq!(status, "网格操作未执行，请在画面同步后重试");
    assert_eq!(feathrise_editor_ui::localization::EditorLocale::English.editor_notice(status),
        "View updating. Retry the mesh action.");
    check(&app, true, true);
    for _ in 0..3 {
        fixture::step(&mut app, node, Vec2::ZERO);
        check(&app, true, true);
    }
    assert_eq!(projection(app.world().resource(), app.world().resource()), Projection::Ready);
    assert_eq!(app.world().resource::<Requests>().0, [(MarkOperand, Projection::Ready), (Join, Projection::Assets)]);
    assert_eq!(records(&app), before);
}
