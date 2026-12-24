//! 主动取消、失焦和换实例分别回收本次手势。已归属历史的提交仍由文档回执接管。
use super::{MeshEditState, PreviewWorld, JobKind, Intent};
use crate::jobs::CommitGuard;
use bevy::prelude::*;
use feathrise_editor_animation_model::gizmo::handles::MoveCamera;
use feathrise_editor_scene_model::mesh_session::input::{Interruption, PickSource};
use std::sync::Arc;

pub(crate) fn interrupt(state: &mut MeshEditState, mut world: PreviewWorld, why: Interruption) -> Option<&'static str> {
    match why {
        Interruption::Tool => cancel_tool(state, &mut world),
        Interruption::Instance => { cancel_instance_input(state, &mut world); None }
        Interruption::Focus => {
            // 切窗只暂停输入，保留目标、工具和已确认选区。释放与确认不能在回到窗口时重放。
            state.cancel_surface_input();
            let pick = state.waiting_pick.take().is_some();
            let message = if state.movement.is_some() {
                world.cancel_move(state);
                "窗口失焦，已取消未确认的元素变换"
            } else if state.jobs.waiting() == Some(JobKind::SelectionGeometry) {
                state.cancel_selection();
                "窗口失焦，已取消等待中的选区操作"
            } else if let Some(selection) = state.box_selection.take() {
                state.selected = selection.before;
                "已取消框选，保留原选择"
            } else if pick {
                "窗口失焦，已取消等待中的元素选择"
            } else {
                return None;
            };
            state.release_capture = true;
            Some(message)
        }
    }
}

/// 先处理取消，再判断投影是否可用或收取后台结果，避免等待资产时吞掉一次 Esc。
fn cancel_tool(state: &mut MeshEditState, world: &mut PreviewWorld) -> Option<&'static str> {
    let message = match state.jobs.waiting() {
        Some(JobKind::Analyze) => "已取消网格分析，保留原选择",
        Some(JobKind::Texture | JobKind::SurfaceDraft) => {
            world.restore(state);
            "已取消网格任务"
        }
        Some(JobKind::Commit) => match state.jobs.commit_guard()? {
            CommitGuard::Modifier => "已取消修改器求值",
            CommitGuard::Object => "已取消网格组合操作，原网格未改变",
            CommitGuard::SurfaceProjection => "已取消等待显示的表面编辑",
        },
        None if state.surface.paint.drawing() => {
            state.surface.paint.cancel();
            "已取消本次笔触"
        }
        None if state.uv_dragging() || state.surface.view.picking() => {
            state.surface.view.cancel_pick();
            state.cancel_uv_drag();
            "已取消 UV 手势"
        }
        _ => return None,
    };
    if state.jobs.waiting().is_some() { state.jobs.cancel(); }
    state.release_capture = true;
    Some(message)
}

/// 已提交的事务在入口优先收回执，读取文档也有自己的票据。其余输入都属于原显示实例。
fn cancel_instance_input(state: &mut MeshEditState, world: &mut PreviewWorld) {
    if let Some(selection) = state.box_selection.take() { state.selected = selection.before; }
    if state.jobs.waiting() != Some(JobKind::Enter) && (state.movement.is_some() || state.jobs.waiting().is_some()) {
        world.cancel_move(state);
    }
    state.pending_selection = None;
    state.waiting_pick = None;
    state.sculpt_pending = None;
    state.cancel_surface_input();
}

/// 等待来源票据期间，选区和紧跟的变换一起核对。过期点击不能把变换转给原来的选择。
pub(crate) fn resume_pick(state: &mut MeshEditState, source: PickSource, camera: Option<MoveCamera>,
    intent: Intent, cancel: bool, keyboard: &mut ButtonInput<KeyCode>) -> Option<&'static str> {
    let pick = state.waiting_pick.take()?;
    let current = source != PickSource::Changed && state.kind == pick.kind && state.tool == pick.tool
        && state.selected.same_snapshot(&pick.original)
        && state.world_mesh.as_ref().is_some_and(|mesh| Arc::ptr_eq(mesh, &pick.mesh))
        && camera == Some(pick.camera);
    let changing_selection = intent.changes(state.kind);
    if !current || cancel || changing_selection { state.cancel_selection(); }
    if !current {
        return intent.requested_transform.is_some().then_some("选区或视口已变化，已取消等待中的元素变换");
    }
    if cancel {
        keyboard.clear_just_pressed(KeyCode::Escape);
        state.release_capture = true;
        return Some("已取消等待中的元素选择");
    }
    if changing_selection {
        super::active::apply_intent(state, intent, &pick.mesh);
        state.release_capture = true;
        return Some("已取消等待中的元素选择并切换工具或选区");
    }
    match source {
        PickSource::Ready => pick.apply(state),
        PickSource::Waiting => state.waiting_pick = Some(pick),
        _ => {}
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{MeshSessionOps, MeshSessionPlugin};

    #[test]
    fn plugin_cancels_only_candidates_still_owned_by_the_tool() {
        let mut app = App::new();
        app.add_plugins((MinimalPlugins, MeshSessionPlugin));
        let ops = *app.world().resource::<MeshSessionOps>();
        let mut commands = app.world_mut().commands();
        let mut state = MeshEditState::default();
        for guard in [Some(CommitGuard::Modifier), Some(CommitGuard::SurfaceProjection), None] {
            state.jobs.submit(JobKind::Commit, |_| Err("空白测试候选".into()));
            state.jobs.guard_commit(guard);
            let ticket = state.jobs.ticket();
            let world = PreviewWorld { commands: &mut commands, meshes: None, bounds: None };
            let message = (ops.interrupt)(&mut state, world, Interruption::Tool);
            assert_eq!(message.is_some(), guard.is_some());
            assert_eq!(state.jobs.ticket() != ticket, guard.is_some());
            assert_eq!(state.jobs.waiting().is_none(), guard.is_some());
        }
    }
}
