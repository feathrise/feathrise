//! 文档会话的共享数据和状态转换。读盘、解析、原生输入与结果采用由文档会话插件调度。
pub mod batch_save;
pub mod external;
pub mod file_changes;
pub mod history;
pub mod json;
pub mod resources;
pub mod source;
pub mod types;
pub mod ui_layout;
pub mod cinematic;
pub mod rules;
pub mod animation_controller;
pub mod io;
mod documents;

pub use batch_save::{DocumentBatchSaveState, SaveAllDocuments};
pub use resources::DocumentState;

/// 仅公开必须跨插件排序的节点，不要求宿主引用具体的系统实现。
#[derive(bevy::prelude::SystemSet, Clone, Debug, PartialEq, Eq, Hash)]
pub enum DocumentStage {
    ReadInput,
    Tools,
    Selection,
    Drive,
    Mount,
    Bind,
    Present,
    ReadDisplay,
    Scroll,
}

/// 跨域模态属于工作台。文档工具只消费当前帧的输入可用性，不持有整个场景状态。
#[derive(bevy::prelude::Resource, Default, Clone, Copy, PartialEq, Eq)]
pub struct DocumentAccess {
    pub navigation_blocked: bool,
    pub json_blocked: bool,
    pub escape_owner: Option<bevy::prelude::Entity>,
}
