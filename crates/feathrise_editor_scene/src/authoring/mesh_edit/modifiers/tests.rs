//! 通过真实文档输入验证修改器取消。
#[test]
fn escape_cancels_modifier_before_and_after_builtin_conversion() {
    use crate::authoring::{EditorAuthoringSession, mesh_edit::{MeshEditAction, MeshEditState, ModifierAction, jobs::CommitGuard, tests}};
    use crate::viewport::placement_move::interaction_tests::step;
    use bevy::prelude::{ButtonInput, KeyCode, Vec2};

    let action = MeshEditAction::Modifier(ModifierAction::Subdivision(1));
    for converted in [false, true] {
        let (mut app, _, node) = tests::app();
        tests::enter(&mut app, node);
        if converted {
            tests::run_mesh_action(&mut app, node, action);
            assert_eq!(app.world().resource::<MeshEditState>().modifiers().unwrap().subdivisions, 1);
        }
        let before = tests::current(&app).clone();
        let mesh = tests::mesh(&app);
        let selected = app.world().resource::<MeshEditState>().selected.clone();
        let session = app.world().resource::<EditorAuthoringSession>();
        let history = (session.revision, session.undo.len());

        app.world_mut().resource_mut::<MeshEditState>().request = Some(action);
        step(&mut app, node, Vec2::ZERO);
        assert!(app.world().resource::<MeshEditState>().jobs.commit_guard() == Some(CommitGuard::Modifier));
        app.world_mut().resource_mut::<ButtonInput<KeyCode>>().press(KeyCode::Escape);
        tests::step_until_ready(&mut app, node, Vec2::ZERO);

        let state = app.world().resource::<MeshEditState>();
        assert!(state.active() && state.jobs.commit_guard().is_none());
        assert!(state.selected.same_snapshot(&selected));
        assert!(std::sync::Arc::ptr_eq(&mesh, &tests::mesh(&app)));
        let session = app.world().resource::<EditorAuthoringSession>();
        assert_eq!((session.revision, session.undo.len()), history);
        assert_eq!(tests::current(&app), &before);
    }
}
