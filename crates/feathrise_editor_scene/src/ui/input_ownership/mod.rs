//! 编辑器输入归属。按消费顺序读取本帧的真实所有者，避免在帧首缓存已经失效的焦点和弹窗。

mod keyboard;
mod pointer;
mod wheel;

pub(crate) use keyboard::{FieldFocus, ShortcutGate, TextEscape};
pub(crate) use pointer::{FileInput, PointerCapture, PointerOwners};
pub(crate) use wheel::{PanelWheel, TimelineInput};

use crate::{
    authoring::TerrainExternalChangeState,
    resources::{
        SceneBrowserDragState, SceneBrowserState, SceneDeletionTask, SceneEditorNumericScrubMouseGuard,
        SceneEditorSettingsState, SceneEditorState,
    },
};
use bevy::{ecs::system::SystemParam, prelude::*};
use feathrise_editor_core::EditorHostOverlay;

/// 模态窗口自身仍用原交互系统。这里统一决定其下方的文件、工具和视口是否可以接收输入。
#[derive(SystemParam)]
pub(crate) struct EditorModals<'w> {
    settings: Option<Res<'w, SceneEditorSettingsState>>,
    browser: Option<Res<'w, SceneBrowserState>>,
    deletion: Option<Res<'w, SceneDeletionTask>>,
    conflict: Option<Res<'w, TerrainExternalChangeState>>,
    overlay: Option<Res<'w, EditorHostOverlay>>,
}

impl EditorModals<'_> {
    pub(crate) fn blocks_background(&self, editor: &SceneEditorState) -> bool {
        self.captures_pointer() || self.blocks_help(editor)
    }

    // 设置页可以展开自己的帮助。切换场景、关闭和管理弹框则同时阻止帮助与背景操作。
    pub(crate) fn blocks_help(&self, editor: &SceneEditorState) -> bool {
        !editor.open || editor.close_requested || editor.new_scene_dialog_open
            || editor.pending_scene_transition.is_some() || editor.scene_transition_in_progress
            || editor.unsaved_changes_confirmation_open()
            || self.browser.as_ref().is_some_and(|state| state.dialog.is_some())
            || self.deletion.as_ref().is_some_and(|state| state.confirmation.is_some())
            || self.conflict.as_ref().is_some_and(|state| state.modal_open())
    }

    // 设置关闭的同一帧也归窗口所有。普通管理弹窗仍要接收自己的按钮，不能一并封锁。
    pub(crate) fn captures_pointer(&self) -> bool {
        self.overlay.as_ref().is_some_and(|state| state.active)
            || self.settings.as_ref().is_some_and(|state| state.open || state.owns_mouse_this_frame)
    }

    // 数值框自己持有焦点或指针时仍需消费提交与取消，不能用全局鼠标门阻断自己的松手。
    pub(crate) fn blocks_scene_edit(&self, editor: &SceneEditorState) -> bool {
        self.blocks_background(editor) || self.deletion_busy()
    }

    // 回收确认关闭后，后台事务仍可阻止修改场景；浏览文件和滚动不需等待这个事务。
    pub(crate) fn deletion_busy(&self) -> bool {
        self.deletion.as_ref().is_some_and(|state| state.busy())
    }
}

/// 不持有当前手势的控件只消费空闲输入。原手势的拖出、取消和松手仍由捕获者处理。
#[derive(SystemParam)]
pub(crate) struct BackgroundInput<'w> {
    modals: EditorModals<'w>,
    mouse: Res<'w, SceneEditorNumericScrubMouseGuard>,
}

impl BackgroundInput<'_> {
    pub(crate) fn blocked(&self, editor: &SceneEditorState) -> bool {
        self.mouse.blocked() || self.modals.blocks_background(editor)
    }
}

#[derive(SystemParam)]
pub(crate) struct SidebarInput<'w, 's> {
    modals: EditorModals<'w>,
    drag: Option<Res<'w, SceneBrowserDragState>>,
    mouse: Res<'w, SceneEditorNumericScrubMouseGuard>,
    focus: FieldFocus<'w, 's>,
}

impl SidebarInput<'_, '_> {
    // 数值字段仍需处理自己的拖动和提交。只有换页、换工具等外部动作才检查字段占用。
    pub(crate) fn modal_blocked(&self, editor: &SceneEditorState) -> bool {
        self.modals.blocks_scene_edit(editor)
            || self.drag.as_ref().is_some_and(|state| state.blocks_other_mouse())
    }

    pub(crate) fn blocked(&self, editor: &SceneEditorState) -> bool {
        self.modal_blocked(editor) || self.mouse.blocked() || self.focus.occupied()
    }
}
