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
#[cfg(feature = "test-support")]
pub mod testing;
pub mod io;
mod documents;

pub use batch_save::{DocumentBatchSaveState, SaveAllDocuments};
pub use resources::DocumentState;

/// 仅公开必须跨插件排序的节点，不要求宿主引用具体的系统实现。
#[derive(bevy::prelude::SystemSet, Clone, Debug, PartialEq, Eq, Hash)]
pub enum DocumentStage {
    Entry,
    Actions,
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

/// 专业文档在处理按钮前读取同一份工作台快照，避免依赖场景私有资源。
#[derive(bevy::prelude::Resource, Default, Clone, PartialEq, Eq)]
pub struct DocumentContext {
    pub open: bool,
    pub close_requested: bool,
    pub new_scene_dialog_open: bool,
    pub selected_scene_id: Option<feathrise_scene_content::SceneId>,
    pub scene_changing: bool,
}

/// 作者提示由工作台统一显示，写盘状态仍由各文档自己的回执决定。
#[derive(bevy::prelude::Message)]
pub struct DocumentNotice(pub String);

/// 跨域模态属于工作台。文档工具只消费当前帧的输入可用性，不持有整个场景状态。
#[derive(bevy::prelude::Resource, Default, Clone, Copy, PartialEq, Eq)]
pub struct DocumentAccess {
    pub navigation_blocked: bool,
    pub json_blocked: bool,
    pub escape_owner: Option<bevy::prelude::Entity>,
}
