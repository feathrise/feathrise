//! 单文件和批量共用保存资格，异步诊断按文档身份匹配。
pub mod resources;
pub mod types;
pub use resources::JsonTools;
use super::resources::DocumentState;
use types::*;

/// 只有显式写入/格式化占用保存门；只读后台诊断不阻止批量快照校验。
pub fn save_busy(documents: &super::resources::DocumentState) -> bool {
    documents.json.save.is_some() || documents.json.format.is_some() || documents.json.ready.is_some()
}

pub fn supported_for_save(path: &str) -> bool { types::supported(path) }

/// 按钮与Ctrl+S共用入口；未知校验排队，错误不写盘，普通文本沿用原保存流程。
pub fn before_save(state: &mut DocumentState, path: &str) -> bool {
    let doc = state.documents.iter().find(|doc| doc.path == path).unwrap();
    if !supported(path) {
        return true;
    }
    let key = JsonKey::new(doc);
    let message = if state.json.format.is_some() || state.json.ready.is_some() {
        Some("请先等待JSON格式化完成，再保存".to_owned())
    } else if state.json.save.is_some() {
        Some("JSON保存校验进行中，请稍候".to_owned())
    } else if let Some(checked) = state.json.checked(doc) {
        if let Some(error) = &checked.error {
            Some(format!(
                "{}；保存已停止，草稿保留，请修正后再保存",
                error.summary()
            ))
        } else {
            return true;
        }
    } else {
        state.json.save = Some(key);
        Some("正在后台检查JSON语法，通过后保存完整文档…".to_owned())
    };
    if let Some(message) = message {
        state
            .documents
            .iter_mut()
            .find(|doc| doc.path == path)
            .unwrap()
            .status = message;
    }
    false
}

/// 单文件和批量都使用同一流式语法规则；必须由后台CPU任务调用。
pub fn validate_for_save(
    project_rules: bool,
    source: &str,
    content: crate::DocumentContentOperations,
) -> Result<(), String> {
    match process(project_rules, source, false, false, None, content).error {
        Some(error) => Err(format!("{}；保存已停止，草稿保持", error.summary())),
        None => Ok(()),
    }
}

/// 只有主资产根的约定文件使用工程规则契约，同名子目录 JSON 仍可自由编辑。
pub fn process(project_rules: bool, source: &str, crlf: bool, bom: bool, selection: Option<super::history::Selection>,
    content: crate::DocumentContentOperations) -> crate::json::types::ProcessedJson {
    let mut result = (content.process_json)(source, crlf, bom, selection);
    if project_rules && result.error.is_none()
        && let Err(error) = (content.validate_project_rules)(source) {
        result.error = Some(types::Diagnostic { line: 0, column: 0, selection: 0..0, message: error });
    }
    result
}
