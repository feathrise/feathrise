//! 使用独立角色和原属性按钮处理函数，验证无剪贴板时也能编辑，并沿原结构事务撤销重做。
use super::*;
use crate::retarget::tests::test_rig;
use bevy::tasks::block_on;
use feathrise_editor_animation_model::resources::Session;

#[test]
fn standalone_humanoid_editor_keeps_a_failed_draft_then_applies_one_undoable_change() {
    use Action::*;
    AsyncComputeTaskPool::get_or_init(bevy::tasks::TaskPool::new);
    let session = Session::new(test_rig(1., 0., 0.));
    let target = session.document.clone();
    let path = target.source_path().to_owned();
    let mut state = AnimationEditorState::default();
    state.active = Some(path.clone());
    state.sessions.insert(path, session);
    let mut panel = State::default();
    assert!(target.clips.is_empty() && panel.copied.is_none());
    input(Definition, &mut panel, &mut state, &target).unwrap();
    let plan = block_on(panel.mapping.task.take().unwrap()).unwrap();
    panel.mapping.plan = Some(Arc::new(plan));
    assert_eq!(panel.mapping.button(Definition, false, true), (true, true));
    assert!(!panel.mapping.button(Pick(0), false, true).0);
    assert!(panel.mapping.button(Pick(1), false, true).0);
    for action in [Pick(1), Clear, Apply] {
        input(action, &mut panel, &mut state, &target).unwrap();
    }
    let TaskResult::StructureRejected(error) = block_on(state.work.take().unwrap().task) else { panic!() };
    assert!(error.contains("Hips") && error.contains("人形定义"));
    assert!(panel.mapping.open() && target.node_extra(1, "feathriseJoint").is_none());
    for action in [Pick(1), Row(0), Apply] {
        input(action, &mut panel, &mut state, &target).unwrap();
    }
    let TaskResult::Edit { document: Ok((mut edited, _)), action: PendingAction::Edit(edit), .. }
        = block_on(state.work.take().unwrap().task) else { panic!() };
    assert_eq!(edited.source_structure().joint_role(1).unwrap(), Some("Hips"));
    edit.apply(&mut edited, false).unwrap();
    assert!(edited.source_structure().joint_role(1).unwrap().is_none());
    edit.apply(&mut edited, true).unwrap();
    let saved = AnimationDocument::from_glb_bytes(target.source_path(), edited.encode().unwrap()).unwrap();
    assert!(Plan::definition(&saved, true).unwrap().saved);
    assert!(!Plan::definition(&saved, false).unwrap().saved);
    assert_eq!(saved.source_structure().joint_role(6).unwrap(), Some("LeftHand"));
}
