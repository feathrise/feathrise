//! 原保存任务收口后才发试玩消息，失败保留编辑器；不把作者World切成游戏World。

use super::{RunSavedProject, SavedPlayFeedback, StandaloneEditorMode};
use crate::resources::SceneEditorState;
use bevy::prelude::*;

pub(crate) fn publish_saved_play(
    mut mode: ResMut<StandaloneEditorMode>,
    mut editor: ResMut<SceneEditorState>,
    saves: super::saved_play::PlaySaveInputs,
    mesh: Option<Res<crate::authoring::mesh_edit::MeshEditState>>,
    launch: Option<Res<feathrise_editor_core::ProjectLaunchSettings>>,
    mut play: MessageWriter<RunSavedProject>,
) {
    if !mode.pending() {
        return;
    }
    // 已在运行时再次 F12 只能停止，不等待另一笔作者保存，也不把停止转为启动。
    let stop_only = mode.external_play_active();
    let scene_id = if stop_only {
        None
    } else {
        let preview = launch.as_ref().is_some_and(|settings| settings.preview);
        if saves.wait_for_save(&mut mode, &mut editor, mesh.as_deref(), preview) {
            return;
        }
        if editor.scene_transition_in_progress {
            editor.status = "请等待场景切换完成，再运行已保存工程".into();
            return;
        }
        if let Some(wait) = mode.pending_save().and_then(|receipts| receipts.file.as_ref())
            && saves.animation.as_ref().is_none_or(|state| !wait.adopted(state))
        {
            mode.cancel_waiting();
            editor.status = "保存尚未成功，本次运行已取消；作者草稿及历史保留，请确认保存结果".into();
            return;
        }
        editor.selected_scene_id.as_ref().map(|id| id.0.clone())
    };
    mode.cancel_waiting();
    play.write(RunSavedProject {
        profile: launch.as_ref().map_or(default(), |settings| settings.profile),
        scene_id,
        has_unsaved_changes: editor.dirty,
        stop_only,
    });
}

pub(super) fn receive_feedback(
    mut feedback: MessageReader<SavedPlayFeedback>,
    mut editor: ResMut<SceneEditorState>,
) {
    // 后台通道与每帧发布都受宿主固定槽限制，状态回显不复制大文档。
    if let Some(message) = feedback.read().last() {
        editor.status.clone_from(&message.0);
    }
}
