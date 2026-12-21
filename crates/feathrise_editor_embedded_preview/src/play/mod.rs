//! 仅独立宿主安装输入与视口适配。共享作者流程继续在原保存任务完成后发出试玩消息。

mod cursor;
mod embedded_input;
pub mod viewport_projection;

use bevy::prelude::*;
use feathrise_editor_scene_model::standalone::{
    RunSavedProject, SAVED_PLAY_WAIT_CANCELLED, SavedPlayFeedback, SceneHostInput, StandaloneEditorMode,
};

pub fn install(app: &mut App) {
    app.init_resource::<SceneHostInput>()
        .init_resource::<StandaloneEditorMode>()
        .init_resource::<feathrise_editor_core::ProjectLaunchSettings>()
        .add_message::<RunSavedProject>()
        .add_message::<SavedPlayFeedback>();
    cursor::install(app);
    embedded_input::install(app);
    viewport_projection::install(app);
}

/// 宿主在收到当前会话的 Playing / Editing 回执后调用；故障退出传 false。
/// 预览窗口自己拥有玩法焦点和窗口控制，不能再用 editor.open=false 隐藏整套作者界面。
/// 返回也不恢复旧 open/焦点快照，避免覆盖作者在另一个窗口中继续操作的现场。
pub fn set_embedded_playing(world: &mut World, playing: bool) {
    let Some(mut mode) = world.get_resource_mut::<StandaloneEditorMode>() else {
        return;
    };
    if mode.embedded_playing() != playing {
        mode.set_embedded_playing(playing);
    }
}

/// 停止按钮只取消画面上那一次等待，正在执行的保存或场景切换由原任务继续。
pub fn cancel_waiting_saved_play(world: &mut World, revision: u64) {
    if let Some(mut mode) = world.get_resource_mut::<StandaloneEditorMode>()
        && mode.pending_launch_revision() == Some(revision)
    {
        mode.cancel_waiting();
        // 反馈在作者任务之后采用，避免同帧保存进度吞掉取消提示。
        world.write_message(SavedPlayFeedback(SAVED_PLAY_WAIT_CANCELLED.into()));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cancelling_a_stale_launch_never_retracts_a_new_launch_or_stop() {
        let mut app = App::new();
        install(&mut app);
        let world = app.world_mut();
        let mut mode = world.resource_mut::<StandaloneEditorMode>();
        mode.toggle_request();
        let first = mode.pending_launch_revision().unwrap();
        mode.pending_save().unwrap().preview_failure_revision = Some(9);
        mode.toggle_request();
        mode.toggle_request();
        let next = mode.pending_launch_revision().unwrap();
        assert_ne!(first, next);
        assert!(mode.pending_save().unwrap().preview_failure_revision.is_none());

        cancel_waiting_saved_play(world, first);
        assert_eq!(world.resource::<StandaloneEditorMode>().pending_launch_revision(), Some(next));
        assert!(world.resource::<Messages<SavedPlayFeedback>>().is_empty());
        cancel_waiting_saved_play(world, next);
        assert!(!world.resource::<StandaloneEditorMode>().pending());
        assert_eq!(world.resource::<Messages<SavedPlayFeedback>>().len(), 1);

        let mut mode = world.resource_mut::<StandaloneEditorMode>();
        mode.set_external_play_active(true);
        mode.toggle_request();
        assert!(mode.pending_launch_revision().is_none());
        cancel_waiting_saved_play(world, next);
        assert!(world.resource::<StandaloneEditorMode>().pending());
        assert_eq!(world.resource::<Messages<SavedPlayFeedback>>().len(), 1);
    }
}
