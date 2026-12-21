//! 固定文件栏与浮动窗口使用同一命令入口，剪贴板与后台任务不依赖窗口存活。

use super::types::{FileAction, ProjectMotionTarget};
use bevy::prelude::*;
use feathrise_editor_project_browser_model::file_operations::FileSources;
use std::path::PathBuf;

#[derive(Message)]
pub struct OpenFileWindow { pub path: PathBuf }
#[derive(Message)]
pub struct OpenAnimationPicker {
    pub context: u64,
    pub directory: PathBuf,
    pub target: ProjectMotionTarget,
}
/// 片段选择回执携带打开时锁定的文档和表单身份，切换演出或控制器后由各自的接收方拒收迟到结果。
#[derive(Message)]
pub struct PickCinematicClip {
    pub target: ProjectMotionTarget,
    pub name: String,
}
#[derive(Message)]
pub struct PickControllerClip {
    pub target: ProjectMotionTarget,
    pub path: String,
    pub name: Option<String>,
}
#[derive(Message)]
pub struct PickedSceneGlb { pub window: u64, pub path: String }
/// 只返回图片路径和选面时冻结的票据，实际模型和选区由网格工作台复核。
#[derive(Message)]
pub struct PickedMeshTexture { pub ticket: u64, pub path: String }
#[derive(Message)]
pub struct PickedSkybox {
    pub context: u64,
    pub target: super::types::SkyboxTarget,
    pub path: String,
}
/// 选择窗只回传磁盘路径。工程校验、迁移和切换继续由宿主打开流程执行。
#[derive(Message)]
pub struct PickedProjectPath(pub PathBuf);
#[derive(Message)]
pub struct OpenManagedFile { pub path: PathBuf }
#[derive(Message)]
pub struct FileManagerExternalDrag { pub sources: FileSources }
#[derive(Message)]
pub struct FileManagerCommand { pub action: FileAction, pub path: Option<PathBuf>, pub sources: FileSources }
/// 详情按钮绑定已显示的任务；任务换位后，旧的释放指令不得改派给新任务。
#[derive(Message, Clone, Copy, PartialEq, Eq)]
pub struct CancelFileTask { pub context: u64, pub id: u64 }
/// 右键打开时就冻结目录与选择，菜单释放时不再读取可能已变化的固定行池。
#[derive(Message, Clone)]
pub struct FileManagerContextRequest {
    pub position: Vec2,
    pub directory: PathBuf,
    pub sources: FileSources,
    pub open_directory: PathBuf,
    pub is_directory: Option<bool>,
}

#[derive(Message)]
pub struct ExtraRequest {
    pub action: super::types::ExtraAction,
    pub target: FileManagerContextRequest,
}

/// 当前文件行提交给唯一作者宿主的意图。宿主优先交给正在选择引用的编辑器。
#[derive(Message)]
pub struct FileActivated {
    pub path: PathBuf,
    pub asset_path: Option<String>,
}
