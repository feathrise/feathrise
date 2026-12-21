//! 固定文件栏和各窗口共享当前菜单的操作目标及可用性。
use super::{messages::FileManagerContextRequest, resources::FileManagerState, types::*};
use bevy::prelude::*;

pub fn open(state: &mut FileManagerState, target: FileManagerContextRequest) {
    state.menu = Some(FileContextMenu { target, submenu: false, initialized: false, main_rect: Rect::default(), submenu_rect: Rect::default() });
    state.gesture = None;
    state.drag = None;
    state.release_guard = true;
}

pub fn target_for_window(window: &mut FileWindow, index: Option<usize>, position: Vec2) -> Option<FileManagerContextRequest> {
    let directory = window.directory()?.to_path_buf();
    if let Some(index) = index.filter(|index| *index < window.entries.len()) {
        let entry = &window.entries[index];
        // 右键已选项保留多选；右键未选项只选这一项，Ctrl/Shift 不改写右键语义。
        if !window.selection.contains(&entry.path) {
            window.selection.select(&window.entries, index..index + 1, false);
        }
        window.anchor = Some(index);
    } else {
        window.selection.clear();
        window.anchor = None;
    }
    window.last_click = None;
    let sources = window.selection.clone();
    let is_directory = if sources.len() == 1 {
        index.and_then(|index| window.entries.get(index)).map(|entry| entry.directory)
    } else if sources.is_empty() { Some(true) } else { None };
    let open_directory = if is_directory == Some(true) && sources.len() == 1 {
        sources.first().unwrap().to_path_buf()
    } else { directory.clone() };
    Some(FileManagerContextRequest { position, directory, sources, open_directory, is_directory })
}

pub fn enabled(action: FileContextAction, state: &FileManagerState) -> bool {
    let Some(menu) = &state.menu else { return false; };
    let target = &menu.target;
    match action {
        FileContextAction::File(FileAction::Copy | FileAction::Cut | FileAction::Delete) => !target.sources.is_empty(),
        FileContextAction::File(FileAction::Rename) => target.sources.len() == 1,
        FileContextAction::File(FileAction::Paste) => !state.clipboard.is_empty() && !target.directory.as_os_str().is_empty(),
        FileContextAction::Extra(ExtraAction::References | ExtraAction::Blender) => target.sources.len() == 1 && target.is_directory == Some(false),
        FileContextAction::Extra(_) => target.sources.len() <= 1 && !target.directory.as_os_str().is_empty(),
        _ => !target.directory.as_os_str().is_empty(),
    }
}
