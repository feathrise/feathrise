//! 只在手势候选完整后核对表面投影回执，再将同一候选交给原文档。
use super::*;
use crate::ui::mesh_projection::Gesture;

pub(super) fn confirm(state: &mut MeshEditState, world: &mut EditWorld, session: &mut EditorAuthoringSession,
    editor: &mut SceneEditorState, native: &mut NativeContext, keep_preview: bool) {
    let mut movement = state.movement.take().expect("手势确认必须保留移动候选");
    let mesh = state.world_mesh.clone().expect("手势确认必须保留工作网格");
    let after = match state.gesture_for(&movement, native.display.read()) {
        Some(Gesture::Visible(document)) => Some(document),
        Some(Gesture::Unchanged) => {
            movement.replace_preview(&mut world.preview(None), movement.before.clone(), None);
            None
        }
        Some(Gesture::Failed(error)) => {
            editor.status = format!("GLB 表面预览失败：{error}");
            movement.gesture.confirm_pending = false;
            state.movement = Some(movement);
            return;
        }
        Some(Gesture::Pending | Gesture::Displayed) => {
            movement.gesture.confirm_pending = true;
            state.movement = Some(movement);
            editor.status = "正在显示 GLB 表面预览".into();
            return;
        }
        None => None, // 未变化或没有 GLB 文档的边界。有效模型变更在提交处必须持有文档。
    };
    let result = native.confirm_movement(state, world, session, editor, &mut movement, &mesh, after);
    world.restore(state);
    state.release_capture = true;
    match result {
        Ok(changed) => {
            editor.status = if state.jobs.waiting() == Some(JobKind::Commit) {
                "正在确认网格修改".into()
            } else if changed && keep_preview {
                "松手位置无效，保留最后一次有效变换".into()
            } else if changed && matches!(state.target, Some(EditTarget::Native(_))) {
                "正在提交 GLB 网格修改".into()
            } else if changed && let Some(TopologyOperation::Shape(edit)) = movement.gesture.topology {
                format!("已完成{}，可一次撤销", edit.label())
            } else if changed {
                format!(
                    "已{}所选元素；一次撤销恢复完整网格",
                    movement.gesture.label()
                )
            } else {
                "元素位置未改变".into()
            };
            if !state.committing() { native.finish_confirmation(state, world, editor); }
        }
        Err(error) => editor.status = format!("未采用元素变换：{error}"),
    }
    world.retire(movement);
}

#[cfg(test)]
#[test]
fn replaced_cancelled_and_confirmed_candidates_retire_off_the_input_path() {
    use crate::{authoring::{AuthoringRetirement, mesh_edit::tests}, viewport::placement_move::interaction_tests as fixture};

    for end in [KeyCode::Escape, KeyCode::Enter] {
        let (mut app, _, node) = tests::app();
        tests::enter(&mut app, node);
        app.world_mut().resource_mut::<ButtonInput<KeyCode>>().press(KeyCode::KeyG);
        fixture::step(&mut app, node, Vec2::ZERO);
        let preview = |app: &App| {
            let state = app.world().resource::<MeshEditState>();
            let mesh = state.movement.as_ref().unwrap().visual_mesh.as_ref().unwrap();
            assert!(!Arc::ptr_eq(mesh, state.world_mesh.as_ref().unwrap()));
            Arc::downgrade(mesh)
        };
        tests::step_until_ready(&mut app, node, Vec2::new(0.025, 0.));
        let first = preview(&app);
        let cursor = Vec2::new(0.04, 0.);
        tests::step_until_ready(&mut app, node, cursor);
        let last = preview(&app);
        assert!(!first.ptr_eq(&last));
        app.world_mut().resource_mut::<ButtonInput<KeyCode>>().press(end);
        tests::step_until_ready(&mut app, node, cursor);
        assert!(!app.world().resource::<MeshEditState>().moving());
        // 夹具不安装回收系统。移走唯一的后台队列才能释放两份预览，确认后的场景历史也不持有它们。
        assert!(first.upgrade().is_some() && last.upgrade().is_some());
        app.world_mut().remove_resource::<AuthoringRetirement>().unwrap();
        assert!(first.upgrade().is_none() && last.upgrade().is_none());
    }
}
