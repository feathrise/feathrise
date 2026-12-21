//! 文档内容结果、共享组件、编辑会话与工厂契约。每个 World 只保留一份草稿、输入和任务槽。
pub mod components;
pub mod session;
pub mod constants;
mod resources;
pub mod types;
pub use resources::{DocumentScenes, DocumentContentOperations};
pub mod batch_save;
pub mod history;
pub mod json;
pub mod project_rules;
pub mod project_search;
pub mod navigation;
pub mod search;

// 格式判定归资产目录共用，文档 API 沿用原来的导出路径。
pub use feathrise_editor_assets::document_format;
pub mod syntax;
pub mod visuals;
pub mod ui_layout;
pub mod cinematic_export;
