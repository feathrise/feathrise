//! 独立编辑器和共享作者工作台的轻量交接。宿主保留进程、焦点与窗口，场景层保留草稿。

use crate::io::save::SceneSaveWait;
use bevy::prelude::*;

pub const SAVED_PLAY_WAIT_CANCELLED: &str = "已取消本次启动，作者现场保留";

/// 启动身份和保存回执必须同时生成、一起清除。取消后重试不能采用上一笔 GLB 或场景回执。
#[derive(Default)]
pub struct PlaySaveWait {
    pub scene: Option<SceneSaveWait>,
    pub file: Option<feathrise_editor_animation_model::resources::DocumentSaveWait>,
    pub preview_failure_revision: Option<u64>,
}

#[derive(Resource, Default)]
pub struct StandaloneEditorMode {
    pending: Option<PlaySaveWait>,
    revision: u64,
    external_play_active: bool,
    embedded_playing: bool,
}

impl StandaloneEditorMode {
    /// 只有空闲槽允许发起新的后台启动确认。
    pub fn idle_revision(&self) -> Option<u64> {
        (!self.pending() && !self.external_play_active && !self.embedded_playing).then_some(self.revision)
    }

    pub fn toggle_request(&mut self) {
        if self.pending.take().is_none() {
            self.revision = self.revision.wrapping_add(1);
            self.pending = Some(default());
        }
    }

    pub fn pending(&self) -> bool {
        self.pending.is_some()
    }

    pub fn pending_save(&mut self) -> Option<&mut PlaySaveWait> {
        self.pending.as_mut()
    }

    /// 发布尚未派发的启动身份。运行中的 F12 结束请求直接交给宿主。
    pub fn pending_launch_revision(&self) -> Option<u64> {
        (self.pending() && !self.external_play_active).then_some(self.revision)
    }

    pub fn cancel_waiting(&mut self) {
        self.pending = None;
    }

    pub fn external_play_active(&self) -> bool {
        self.external_play_active
    }

    pub fn set_embedded_playing(&mut self, playing: bool) {
        self.embedded_playing = playing;
    }

    /// 宿主只发布唯一工作槽是否占用，不把进程句柄或作者文档带进共享编辑器。
    pub fn set_external_play_active(&mut self, active: bool) {
        self.external_play_active = active;
    }

    /// 只表示工程已确认进入独立预览；不再收起作者工作台或租用其焦点。
    pub fn embedded_playing(&self) -> bool {
        self.embedded_playing
    }
}

/// 仅常驻游戏模式交接占有作者输入；稳定独立预览和独立World后台运行不设置此门。
/// 该事实和 external_play_active 分离，发送模式请求不等于游戏已确认进入试玩。
#[derive(Resource, Default)]
pub struct EmbeddedAuthorInput {
    blocked: bool,
    /// 仅工程 3D 需要协商风摆能力。编辑器 3D 由本地场景相机直接播放。
    pub wind_preview_supported: Option<bool>,
}

impl EmbeddedAuthorInput {
    pub fn set_blocked(&mut self, blocked: bool) {
        self.blocked = blocked;
    }

    pub fn blocked(&self) -> bool {
        self.blocked
    }
}

/// 宿主按本编辑实例绑定的工程启动普通游戏；场景ID只选择已经保存的正式场景。
#[derive(Message, Clone, Debug)]
pub struct RunSavedProject {
    /// 原按钮和F12在发布时冻结；后台构建和随后运行不得读取变化后的顶栏选择。
    pub profile: feathrise_editor_core::ProjectBuildProfile,
    pub scene_id: Option<String>,
    pub has_unsaved_changes: bool,
    /// 发布时已经在试玩：即使宿主同帧回收已结束的工作槽，也只能停止，不能转成新启动。
    pub stop_only: bool,
}

/// 后台构建、退出或失败回显；由共享工作台沿用原状态栏展示。
#[derive(Message, Clone, Debug)]
pub struct SavedPlayFeedback(pub String);

/// 作者事务收口后才可派发，宿主在同一帧稍后接收。
#[derive(SystemSet, Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct SavedPlayDispatch;

/// 不把私有编辑器状态暴露给原生窗口。光标在 Update 交接，模态遮挡在布局完成前交接。
#[derive(Resource, Default)]
pub struct SceneHostInput {
    pub custom_cursor_ready: bool,
    pub viewport_modal: bool,
}

/// 在布局和提示更新后发布，原生宿主据此定位子窗口并裁剪遮挡区域。
#[derive(SystemSet, Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct ViewportProjectionSet;
