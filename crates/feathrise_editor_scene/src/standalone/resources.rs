//! 独立模式标记及固定一笔待试玩请求；不拥有任何作者源或历史。

use bevy::{ecs::system::SystemParam, prelude::*};

pub(super) const SAVED_PLAY_WAIT_CANCELLED: &str = "已取消本次启动，作者现场保留";

#[derive(Resource, Default)]
pub struct StandaloneEditorMode {
    pub(super) pending: bool,
    pub(super) pending_revision: u64,
    pub(super) waiting_save_sequence: Option<u64>,
    pub(super) waiting_file_save: Option<WaitingFileSave>,
    pub(super) external_play_active: bool,
    pub(super) embedded_playing: bool,
}

/// 独立 GLB 不推进场景保存序号。同名文件重开后不能替原会话完成预约的启动。
pub(super) struct WaitingFileSave {
    pub source: std::path::PathBuf,
    pub version: feathrise_editor_animation_model::resources::AnimationDocumentVersion,
    pub previous: Option<u64>,
}

impl StandaloneEditorMode {
    /// 发布尚未派发的启动身份。运行中的F12结束请求直接交给宿主。
    pub fn pending_launch_revision(&self) -> Option<u64> {
        (self.pending && !self.external_play_active).then_some(self.pending_revision)
    }

    pub(super) fn cancel_waiting(&mut self) {
        self.pending = false;
        self.waiting_save_sequence = None;
        self.waiting_file_save = None;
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
    pub(super) blocked: bool,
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

/// 可选系统参数让原一体调度不依赖独立模式消息，避免未安装插件时缺资源。
#[derive(SystemParam)]
pub struct StandalonePlayRequest<'w> {
    mode: Option<ResMut<'w, StandaloneEditorMode>>,
    launch: Option<Res<'w, feathrise_editor_core::ProjectLaunchSettings>>,
    session: Option<Res<'w, crate::authoring::EditorAuthoringSession>>,
    animation: Option<Res<'w, crate::ui::asset_preview::AnimationEditorState>>,
}

impl StandalonePlayRequest<'_> {
    /// 后台确认只能启动已保存的工程。若等待期间用过顶栏，原回执不能变成停止、取消或工程 3D 预览。
    pub fn saved_start_revision(&self, editor: &crate::resources::SceneEditorState) -> Result<u64, &'static str> {
        let mode = self.mode.as_ref().ok_or("当前工作台无法启动独立工程")?;
        if self.launch.as_ref().is_some_and(|launch| launch.preview) {
            return Err("请切到编辑器 3D 后再启动已保存工程");
        }
        if !editor.open || editor.close_requested || editor.new_scene_dialog_open
            || editor.scene_transition_in_progress || editor.pending_scene_transition.is_some()
            || mode.pending || mode.external_play_active || mode.embedded_playing
            || self.launch.as_ref().is_some_and(|launch| launch.switching_profile)
        {
            return Err("工程正在运行或切换，请完成当前操作后再启动");
        }
        Ok(mode.pending_revision)
    }

    /// 只在原确认仍有效时进入顶栏和 F12 的同一请求槽，保留后续保存、工程关闭和构建检查。
    pub fn start_saved(&mut self, editor: &mut crate::resources::SceneEditorState, revision: u64) {
        if self.saved_start_revision(editor) == Ok(revision) {
            self.request(editor);
        } else {
            editor.status = "工程启动状态已变化，请重新确认试玩".into();
        }
    }

    pub(crate) fn legacy_shortcut_allowed(&self) -> bool {
        // 工程3D预览由明确按钮进入/返回；原编辑器3D和一体编辑器继续保留F12对照入口。
        !self.launch.as_ref().is_some_and(|settings| settings.preview)
    }

    pub(crate) fn embedded_playing(&self) -> bool {
        self.mode.as_deref().is_some_and(StandaloneEditorMode::embedded_playing)
    }

    pub(crate) fn request(&mut self, editor: &mut crate::resources::SceneEditorState) -> bool {
        let Some(mode) = self.mode.as_deref_mut() else {
            return false;
        };
        if self.launch.as_ref().is_some_and(|settings| settings.switching_profile) {
            editor.status = "正在更换Debug/Release并收口当前工程实例，请稍后再预览；作者现场保留".into();
            return true;
        }
        if mode.pending {
            mode.cancel_waiting();
        } else {
            mode.pending = true;
            mode.pending_revision = mode.pending_revision.wrapping_add(1);
        }
        // 启动外部游戏不能触发旧关闭门，否则会移走本地草稿、暂停或视口相机。
        editor.close_requested = false;
        // 常驻预览的返回只发宿主请求；原工作台始终保留，不借此重开作者会话。
        if !mode.embedded_playing() {
            editor.open = true;
        }
        let preview = self.launch.as_ref().is_some_and(|settings| settings.preview);
        // 本帧的 Tasks 可能正好收完失败回执。按键或按钮受理时先记原写入身份，不能到发布时才猜。
        if mode.pending && !mode.external_play_active
            && mode.wait_for_save(editor, self.session.as_deref(), self.animation.as_deref(), None, preview)
        {
            return true;
        }
        editor.status = if mode.pending {
            if preview {
                "准备预览当前工程草稿；点击预览悬浮工具条的“返回”继续编辑，不会隐式保存".into()
            } else {
                "准备运行已保存工程；未保存草稿保留在编辑器，不会隐式保存".into()
            }
        } else if preview {
            "已取消等待预览，作者现场保留".into()
        } else {
            SAVED_PLAY_WAIT_CANCELLED.into()
        };
        true
    }
}
