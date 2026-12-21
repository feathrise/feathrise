//! 场景窗口返回聚焦时请求一次外部核对。
use super::super::resources::DocumentState;
use crate::resources::SceneEditorState;
use bevy::{prelude::*, window::PrimaryWindow};

#[cfg(test)]
pub(super) use feathrise_editor_document_session::testing::external::{check, drive, adopt};

pub(in super::super) fn request_check(
    editor: Res<SceneEditorState>,
    windows: Query<&Window, With<PrimaryWindow>>,
    mut state: ResMut<DocumentState>,
) {
    let open = editor.open && !editor.close_requested;
    let focused = windows.single().is_ok_and(|window| window.focused);
    let previous = &state.external;
    if (previous.was_open, previous.was_focused) == (open, focused) {
        return; // 稳定帧不标记资源变化，不扫描磁盘或重绑全文。
    }
    let requested = open && focused && (!previous.was_open || !previous.was_focused);
    let check = &mut state.external;
    check.available = open && focused;
    check.was_open = open;
    check.was_focused = focused;
    check.requested |= requested; // 失焦期间多次打开/返回只合并为一个意图。
}
