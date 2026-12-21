//! 回归直接接入文档会话插件的 JSON 系统。
use feathrise_editor_document_session::testing::json::{self as systems, control};
use feathrise_editor_documents_model::{json::components, session::json::types};
pub(super) use feathrise_editor_documents_model::session::json::{save_busy, validate_for_save};

mod tests;
mod validation;
mod gpu_tests;
mod format;
pub(super) use gpu_tests::gpu_assert_tools;

/// 跨工具GPU夹具只观察任务是否结清，不公开校验缓存或保存意图的内部结构。
pub(super) fn gpu_tools_idle(documents: &super::resources::DocumentState) -> bool {
    documents.json.task.is_none() && documents.json.save.is_none() && documents.io.is_none()
        && documents.current().is_some_and(|doc| documents.json.checked(doc).is_some())
}
