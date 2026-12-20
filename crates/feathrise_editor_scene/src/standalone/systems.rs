//! 原保存任务收口后才发试玩消息，失败保留编辑器；不把作者World切成游戏World。

use super::{RunSavedProject, SavedPlayFeedback, StandaloneEditorMode};
use crate::{authoring::EditorAuthoringSession, resources::SceneEditorState};
use bevy::prelude::*;

pub(crate) fn publish_saved_play(
    mut mode: ResMut<StandaloneEditorMode>,
    mut editor: ResMut<SceneEditorState>,
    session: Res<EditorAuthoringSession>,
    mesh: Option<Res<crate::authoring::mesh_edit::MeshEditState>>,
    animation: Option<Res<crate::ui::asset_preview::AnimationEditorState>>,
    launch: Option<Res<feathrise_editor_core::ProjectLaunchSettings>>,
    mut play: MessageWriter<RunSavedProject>,
) {
    if !mode.pending {
        return;
    }
    if mode.external_play_active {
        // 原游戏/构建已经在运行时再次F12只负责停止，不能被另一笔作者保存等待吞掉。
        mode.cancel_waiting();
        play.write(RunSavedProject {
            profile: launch.as_ref().map_or(default(), |settings| settings.profile),
            scene_id: None,
            has_unsaved_changes: editor.dirty,
            stop_only: true,
        });
        return;
    }
    if mode.wait_for_save(&mut editor, Some(&session), animation.as_deref(), mesh.as_deref(),
        launch.as_ref().is_some_and(|settings| settings.preview)) {
        return;
    }
    if editor.scene_transition_in_progress {
        editor.status = "请等待场景切换完成，再运行已保存工程".into();
        return;
    }
    mode.pending = false;
    let file_failed = mode.waiting_file_save.take()
        .is_some_and(|wait| animation.as_ref().is_none_or(|state| !wait.adopted(state)));
    if mode
        .waiting_save_sequence
        .take()
        .is_some_and(|before| before == session.successful_save_sequence)
        || file_failed
    {
        editor.status = "保存尚未成功，本次运行已取消；作者草稿及历史保留，请确认保存结果".into();
        return;
    }
    play.write(RunSavedProject {
        profile: launch.as_ref().map_or(default(), |settings| settings.profile),
        scene_id: editor.selected_scene_id.as_ref().map(|id| id.0.clone()),
        has_unsaved_changes: editor.dirty,
        stop_only: false,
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
