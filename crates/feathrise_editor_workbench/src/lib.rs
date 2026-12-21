//! 共享工作台布局、偏好、快捷键编辑与宿主页。只接收调用现场的打开和模态状态。

pub mod context_help;
pub mod host_pages;
pub mod settings_access;
pub mod theme;

/// 多个输入系统可能在同一帧开关弹窗，调用系统按需取值，不保留跨帧副本。
#[derive(Clone, Copy)]
pub struct WorkbenchState {
    pub open: bool,
    pub close_requested: bool,
    pub scene_transition_in_progress: bool,
    pub new_scene_dialog_open: bool,
    pub confirming: bool,
}

pub mod layout;
pub mod editor_settings;
pub mod shortcut_settings;

use bevy::prelude::*;
use feathrise_editor_core::SceneEditorNumericScrubMouseGuard;
use feathrise_editor_scene_model::{sidebars::SceneEditorSidebarState, workbench::{SceneEditorLayoutState, SceneEditorSettingsState}};

/// 宿主先发布快照，再在此阶段消费原控件；业务回执在阶段结束后交还宿主。
#[derive(SystemSet, Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum WorkbenchUiSet {
    Update,
}

/// 空工作台和已打开的工程共用同一套布局、偏好和主题，不持有作者文档。
pub struct WorkbenchUiPlugin;

impl Plugin for WorkbenchUiPlugin {
    fn build(&self, app: &mut App) {
        app.init_resource::<SceneEditorLayoutState>()
            .init_resource::<SceneEditorNumericScrubMouseGuard>()
            .init_resource::<SceneEditorSidebarState>()
            .init_resource::<SceneEditorSettingsState>();
        theme::install(app);
    }
}

pub mod status_bar;

pub mod sidebars;
