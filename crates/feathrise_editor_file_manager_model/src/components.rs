//! 文件窗口固定实体池的身份标记；可复用行始终核对窗口与路径修订。

use super::types::{FileAction, FileWindow};
use bevy::prelude::*;
use std::path::PathBuf;

#[derive(Component)]
pub struct FileWindowRoot { pub id: u64 }

#[derive(Component)]
pub struct ProjectPickerBackdrop;
#[derive(Component)]
pub struct FileTitleBar { pub window: u64 }
#[derive(Component)]
pub struct FileResizeHandle { pub window: u64, pub edges: u8 }
#[derive(Component, Clone, Copy)]
pub struct FileManagerButton { pub window: Option<u64>, pub action: FileAction }
#[derive(Component)]
pub struct FileWindowMaximizeIcon { pub window: u64, pub maximized: bool }
#[derive(Component)]
pub struct FileTaskButton { pub window: u64 }
#[derive(Component)]
pub struct FileRow { pub window: u64, pub slot: usize, pub index: Option<usize>, pub path: Option<PathBuf>, pub revision: u64 }
impl FileRow {
    pub fn current_index(&self, window: &FileWindow) -> Option<usize> {
        let index = self.index?;
        // 原生滚动条在行池重绑前移动位置，旧槽位收到的释放不能操作文件。
        (self.revision == window.revision && index == window.first + self.slot
            && self.path.as_ref() == Some(&window.entries.get(index)?.path)).then_some(index)
    }
}
#[derive(Component)]
pub struct PathInput { pub window: u64 }
#[derive(Component)]
pub struct FileSearchInput { pub window: u64 }
#[derive(Component)]
pub struct FileNameInput;
#[derive(Component, Clone, Default)]
#[require(feathrise_editor_scene_model::workbench::WorkbenchFloatingPanel)]
pub struct FileWindowStrip;
#[derive(Component)]
pub struct NameDialog;
#[derive(Component)]
pub struct NameDialogBackdrop;
#[derive(Component)]
pub struct NameDialogTitle;
#[derive(Component)]
pub struct NameDialogBody;
#[derive(Component)]
pub struct NameDialogBodyText;
#[derive(Component)]
pub struct FileSearchHint { pub window: u64 }
#[derive(Component)]
pub struct DragLabel;
#[derive(Component)]
pub struct WindowTitle(pub u64);
#[derive(Component)]
pub struct TaskTitle(pub u64);
#[derive(Component)]
pub struct WindowStatus(pub u64);
#[derive(Component, Clone, Copy)]
pub struct ButtonLabel(pub FileAction);
#[derive(Component)]
pub struct RowLabel;
#[derive(Component)]
pub struct FileRowIcon;
#[derive(Component)]
pub struct FileList { pub window: u64, pub projected_y: f32 }
#[derive(Component)]
pub struct FileListExtent(pub u64);
#[derive(Component)]
pub struct FileContextBackdrop;
#[derive(Component)]
pub struct FileContextPanel { pub submenu: bool }
#[derive(Component, Clone, Copy)]
pub struct FileContextEntry { pub submenu: bool, pub action: super::types::FileContextAction }
#[derive(Component)]
pub struct FileContextLabel(pub super::types::FileContextAction);
