//! F12左栏场景浏览器功能域。
//!
//! 本域只提供编辑器虚拟文件夹树、展开投影、拖拽和独立持久化；真实场景资产目录与运行时协议保持不变。

use feathrise_editor_scene_model::browser::{folders as helpers, selection};
pub(crate) use feathrise_editor_scene_model::browser::transaction::{
    prepare_scene_assignment_mutation, prepare_scene_assignment_removal,
};
#[cfg(test)]
mod preview_tests; // 真实中文排版与窗口/UI缩放验证拖拽提示，防止空方框和坐标漂移。
mod input; // 树展开、中文模态输入和六物理像素拖拽状态机。
mod persistence; // 编辑器专用Asset加载、并发检测与原子事务。
mod presentation; // 模态、浮层和有效落点的增量回显。
pub(crate) mod rename; // 场景名称与备注事务使用稳定身份及共享写入互斥。
pub(crate) use rename::poll_scene_edit; // 单次结果同时更新目录、清单和当前草稿。
mod batch; // 混合选集去重、整批校验与共用受检写入事务。
pub(crate) use batch::poll_scene_folder_batch;

pub(crate) use helpers::{
    decode_folder_document, drag_threshold_reached, expand_folder_ancestors, scene_is_visible_in_tree, selected_container_folder_id,
}; // 作者创建与删除只复用树上下文纯函数，不依赖浏览系统内部状态机。
#[cfg(test)]
pub(crate) use feathrise_editor_scene_browser::build_browser_tree; // 目录截图复用正式整理与校验，避免另造一套树数据。
pub(crate) use input::{
    SceneBrowserClick,
    handle_scene_browser_input, handle_scene_folder_dialog_input, scene_browser_general_input_available,
    navigate_scene_browser_drag, update_scene_browser_drag,
}; // Input阶段先推进归类所有权，再决定其他作者系统是否可运行。
pub(crate) use persistence::{apply_scene_folder_feedback, poll_scene_folder_save};
pub(crate) use presentation::{
    sync_scene_browser_drag_preview, sync_scene_browser_root_row,
    sync_scene_folder_dialog,
}; // Presentation只原地更新静态BSN实体。
