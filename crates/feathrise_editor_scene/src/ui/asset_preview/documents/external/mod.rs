//! 前台窗口只发起核对，采用由文档会话统一处理。
mod systems;
#[cfg(test)]
mod tests;

#[cfg(test)]
use feathrise_editor_documents_model::session::external::types;
pub(super) use systems::request_check;
