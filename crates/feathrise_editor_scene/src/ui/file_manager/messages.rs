//! 固定文件栏与浮动窗口使用同一命令入口，剪贴板与后台任务不依赖窗口存活。

use super::types::{FileAction, ProjectMotionTarget};
use bevy::prelude::*;
use feathrise_editor_project_browser_model::file_operations::FileSources;
use std::path::PathBuf;

#[derive(Message)]
pub(crate) struct OpenFileWindow { pub(crate) path: PathBuf }
#[derive(Message)]
pub(crate) struct OpenAnimationPicker {
    pub(crate) context: u64,
    pub(crate) directory: PathBuf,
    pub(crate) target: ProjectMotionTarget,
}
#[derive(Message)]
pub(crate) struct PickedSceneGlb { pub(crate) window: u64, pub(crate) path: String }
/// 只返回图片路径和选面时冻结的票据，实际模型和选区由网格工作台复核。
#[derive(Message)]
pub(crate) struct PickedMeshTexture { pub(crate) ticket: u64, pub(crate) path: String }
#[derive(Message)]
pub(crate) struct PickedSkybox {
    pub(crate) context: u64,
    pub(crate) target: super::types::SkyboxTarget,
    pub(crate) path: String,
}
/// 选择窗只回传磁盘路径。工程校验、迁移和切换继续由宿主打开流程执行。
#[derive(Message)]
pub struct PickedProjectPath(pub PathBuf);
#[derive(Message)]
pub(crate) struct OpenManagedFile { pub(crate) path: PathBuf }
#[derive(Message)]
pub(crate) struct FileManagerExternalDrag { pub(crate) sources: FileSources }
#[derive(Message)]
pub(crate) struct FileManagerCommand { pub(crate) action: FileAction, pub(crate) path: Option<PathBuf>, pub(crate) sources: FileSources }
/// 详情按钮绑定已显示的任务；任务换位后，旧的释放指令不得改派给新任务。
#[derive(Message, Clone, Copy, PartialEq, Eq)]
pub(crate) struct CancelFileTask { pub(super) context: u64, pub(super) id: u64 }
/// 右键打开时就冻结目录与选择，菜单释放时不再读取可能已变化的固定行池。
#[derive(Message, Clone)]
pub(crate) struct FileManagerContextRequest {
    pub(crate) position: Vec2,
    pub(crate) directory: PathBuf,
    pub(crate) sources: FileSources,
    pub(crate) open_directory: PathBuf,
    pub(crate) is_directory: Option<bool>,
}

#[derive(Message)]
pub(crate) struct ExtraRequest {
    pub(crate) action: super::types::ExtraAction,
    pub(crate) target: FileManagerContextRequest,
}
