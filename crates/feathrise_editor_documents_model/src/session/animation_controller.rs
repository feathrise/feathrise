//! 动画控制器文件名和预览归属由工作台与保存前核验共用。
use super::{DocumentState, types::{Document, ViewMode}};
use bevy::prelude::*;

/// 场景只消费画布与模型路径，骨架、播放输入和 SDK 回执留在控制器插件。
#[derive(Component)]
pub struct ControllerPreviewHost;

#[derive(Resource, Default)]
pub struct ControllerPreviewRequest {
    pub host: Option<Entity>,
    pub model: Option<String>,
}

/// 按钮、快捷键和关闭检查共用同一份资格。只读解析会暂时占用工具栏，退出工程只需等待已确认的修改。
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum ControllerTask { Parsing, Editing }

#[derive(Resource, Default, PartialEq, Eq)]
pub struct ControllerActivity {
    pub modal_open: bool,
    pub task: Option<ControllerTask>,
}

pub fn pending_edit(world: &World) -> bool {
    world.get_resource::<ControllerActivity>().is_some_and(|status| status.task == Some(ControllerTask::Editing))
}

pub fn is_path(path: &str) -> bool {
    path.get(path.len().saturating_sub(".animation_controller.json".len())..)
        .is_some_and(|suffix| suffix.eq_ignore_ascii_case(".animation_controller.json"))
}

pub fn owns_document(path: &str, mode: ViewMode) -> bool {
    is_path(path) && mode == ViewMode::Preview
}

/// 同帧换页时可能仍保留旧的活动文档，只有中央标签确认指向它时才能接收操作。
pub fn active_document(documents: &DocumentState) -> Option<&Document> {
    documents.current().filter(|doc| documents.in_center()
        && documents.expanded.as_ref().is_none_or(|tab| tab.path == doc.path)
        && owns_document(&doc.path, doc.mode))
}

/// 右侧属性正文按文档身份切换；尚未选择模型时也必须保留预览入口。
pub fn owns_active_document(documents: &DocumentState) -> bool {
    active_document(documents).is_some()
}
