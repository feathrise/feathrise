//! 进入编辑时对照真实来源和画面，过期候选不能成为工作网格。
use super::*;
use feathrise_editor_scene_model::mesh_session::input::Ready;
pub(super) use feathrise_editor_mesh_model::gesture::Intent;

pub(super) fn accept_entry(state: &mut MeshEditState, session: &EditorAuthoringSession,
    editor: &mut SceneEditorState, world: &mut EditWorld, instance: Option<DirectInstance>, ready: Ready) {
    match ready {
        Some((JobKind::Enter, Ok(Prepared::AuthorSource { record, source, mesh, selected })))
            if matches!(state.target, Some(EditTarget::Scene(_))) => {
            // JobKind::Enter 由会话票据筛选，函数开头已复核场景、对象及作者修订。
            let target = state.target.as_mut().and_then(EditTarget::scene_mut).expect("活动场景来源");
            target.record = record;
            target.source = Some(source);
            state.set_elements(MeshElementKind::Vertex, selected);
            state.world_mesh = Some(mesh);
            editor.status = EDIT_HINT.into();
        }
        Some((JobKind::Enter, Ok(Prepared::NativeSource { source, mesh, selection, scene }))) => {
            let stale_topology = source.editing.stale;
            // 内置配方在后台展开后才有真实节点地址。从这里起，所有普通网格都用同一个实例和版本校验。
            if let Some(EditTarget::Scene(SceneTarget { binding: SceneBinding::Builtin(Some(expected)), .. })) = &state.target
                && let Some(instance) = instance.filter(|now| now == expected)
                && scene.as_ref().is_some_and(|d| d.input.builtin().is_some())
            {
                state.target = Some(EditTarget::Native(NativeTarget {
                    origin: source.origin.clone(), node: source.node, root: instance.root, entity: instance.root,
                    world: instance.world, source: None, pending_commit: None,
                }));
            }
            match state.target.as_mut() {
                Some(EditTarget::Native(target)) if scene.as_ref().is_none_or(|s| s.input.current(session))
                    && source.node == target.node && source.origin.same_version(&target.origin) && source.world == target.world => {
                    target.source = Some(source);
                    state.scene_document = scene;
                }
                _ => {
                    exit(state, world);
                    editor.status = "网格读取期间来源已变化".into();
                    return;
                }
            }
            state.retire_mesh(&mut world.preview(None));
            state.world_mesh = Some(mesh);
            state.adopt_selection(selection);
            editor.status = if state.stale_modifiers() { "修改器配方与几何不符，已保留当前网格，可用「保留结果」清除失效配方" }
                else if state.evaluated() { "当前显示修改器结果，点「编辑基础」继续改形" }
                else if stale_topology { "部分多边面或 UV 接缝与模型不符，已忽略失效记录" }
                else { EDIT_HINT }.into();
        }
        Some((JobKind::Enter, Err(error))) => {
            exit(state, world);
            editor.status = format!("无法进入网格编辑：{error}");
        }
        _ => {}
    }
}
