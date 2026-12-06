//! 对象面板回归：列表与视口同一ID、独立开关、单墙历史及ECS查询互斥。
use feathrise_editor_ui::UiInteraction;
use super::*; // 实际面板系统。
use crate::{authoring::test_heightfield_draft, viewport::LayerTarget};
use feathrise_scene_content::SceneBoundariesAsset; // 小型动态场景夹具。
use feathrise_editor_ui::EditorButtonClick; // 纯ECS作者测试显式注入已确认的释放动作。
use std::sync::Arc; // 高度缓冲共享。
fn app() -> App {
    // 不启动渲染也执行真实输入系统。
    let mut app = App::new();
    let mut draft = test_heightfield_draft(Arc::new(vec![0; 121])); // 十米测试场景。
    draft.boundaries = Some(
        SceneBoundariesAsset::rectangular_default(&draft.scene_id, [0.0; 2], [10.0; 2], 0.0, 20.0)
            .unwrap(),
    );
    let id = draft.boundaries.as_ref().unwrap().paths[0].id.clone();
    let map = draft.scene_id.clone();
    app.insert_resource(EditorAuthoringSession {
        draft: Some(draft),
        selected_boundary_path: Some((map.clone(), id.clone())),
        ..default()
    })
    .insert_resource(SceneEditorState {
        open: true,
        selected_scene_id: Some(map),
        ..default()
    })
    .init_resource::<BoundaryEditState>()
    .init_resource::<LayerCandidateState>()
    .init_resource::<InputFocus>()
    .init_resource::<PanelState>()
    .add_systems(Update, (actions, sync).chain()); // 也验证展示查询不会运行时冲突。
    app.world_mut().resource_scope(|world, mut candidates: Mut<LayerCandidateState>| {
        candidates.confirm_tree_author(LayerTarget::Boundary(id), Some(0), world.resource::<EditorAuthoringSession>(), 0, default());
    });
    app
}
#[test]
fn copy_selects_new_internal_wall_and_visibility_does_not_disable_collision() {
    let mut app = app();
    let button = app
        .world_mut()
        .spawn((Action::Copy, EditorButtonClick::triggered()))
        .id(); // 本测试只验证作者事务，指针捕获由公共按钮协议单独回归。
    app.update();
    let session = app.world().resource::<EditorAuthoringSession>();
    let paths = &session
        .draft
        .as_ref()
        .unwrap()
        .boundaries
        .as_ref()
        .unwrap()
        .paths;
    assert_eq!(paths.len(), 2); // 外框复制成独立内部对象。
    assert_eq!(paths[1].role, SceneBoundaryRole::Internal);
    assert_ne!(paths[0].id, paths[1].id);
    assert_eq!(
        app.world().resource::<LayerCandidateState>().selected,
        Some(LayerTarget::Boundary(paths[1].id.clone()))
    ); // 新副本同步视口。
    assert_eq!(session.undo.len(), 1); // 一次复制只产生一次撤销。
    app.world_mut()
        .entity_mut(button)
        .insert((Action::Visible, EditorButtonClick::triggered())); // 下一次已确认动作仍针对新副本。
    app.update();
    let session = app.world().resource::<EditorAuthoringSession>();
    let paths = &session
        .draft
        .as_ref()
        .unwrap()
        .boundaries
        .as_ref()
        .unwrap()
        .paths;
    assert!(!paths[1].visible);
    assert!(paths[1].enabled);
    assert!(paths[0].visible); // 显示、物理及另一墙互不串写。
    assert_eq!(session.undo.len(), 2);
}
#[test]
fn delete_last_wall_keeps_an_empty_saveable_document() {
    let mut app = app();
    app.world_mut()
        .spawn((Action::Delete, EditorButtonClick::triggered()));
    app.update();
    let session = app.world().resource::<EditorAuthoringSession>();
    let draft = session.draft.as_ref().unwrap();
    let doc = draft.boundaries.as_ref().unwrap();
    assert!(doc.paths.is_empty()); // 允许完全无空气墙的场景。
    assert!(
        doc.validate(&draft.scene_id, draft.manifest.world_bounds().unwrap())
            .is_ok()
    );
    assert_eq!(session.selected_boundary_path, None); // 不留下失效对象。
}
#[test]
fn reopening_a_saved_scene_does_not_reuse_wall_ids() {
    let mut app = app(); // 模拟重开后作者序列为零。
    {
        let mut session = app.world_mut().resource_mut::<EditorAuthoringSession>();
        session
            .draft
            .as_mut()
            .unwrap()
            .boundaries
            .as_mut()
            .unwrap()
            .paths[0]
            .id = "wall-1-1".into(); // 已持久化首个ID。
        session.next_serial = 0;
        let id = new_wall_id(&mut session); // 不能复用wall-1-1。
        assert_ne!(id, "wall-1-1");
    }
}
#[test]
fn closing_an_internal_wall_uses_a_property_transaction() {
    let mut app = app();
    app.world_mut().spawn((Action::Copy, EditorButtonClick::triggered()));
    app.update();
    app.world_mut().spawn((Action::ToggleClosed, EditorButtonClick::triggered()));
    app.update();
    let session = app.world().resource::<EditorAuthoringSession>();
    let paths = &session.draft.as_ref().unwrap().boundaries.as_ref().unwrap().paths;
    assert!(paths[0].closed && !paths[1].closed);
    assert_eq!(session.undo.len(), 2);
}

#[test]
fn wall_action_feedback_uses_editor_small_button_colors_without_rewriting_idle_nodes() {
    let mut app = app();
    let button = app
        .world_mut()
        .spawn((
            Action::Create,
            UiInteraction::None,
            BackgroundColor(colors::SLOT_BG),
        ))
        .id();
    for (interaction, expected) in [
        (UiInteraction::None, colors::BUTTON_DEV_SMALL_NORMAL),
        (UiInteraction::Hovered, colors::BUTTON_DEV_SMALL_HOVERED),
        (UiInteraction::Pressed, colors::BUTTON_DEV_SMALL_PRESSED),
    ] {
        app.world_mut().entity_mut(button).insert(interaction);
        app.update();
        assert_eq!(
            app.world().get::<BackgroundColor>(button).unwrap().0,
            expected
        );
    }
    app.update();
    let world = app.world_mut();
    assert_eq!(
        world
            .query_filtered::<Entity, Changed<BackgroundColor>>()
            .iter(world)
            .count(),
        0
    );
}
