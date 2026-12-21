//! 工作台、预览与保存重用同一界面文档判定。
use std::path::Path;
use feathrise_ui_bsn::is_rust_ui_document;

pub fn is_candidate_path(path: impl AsRef<Path>) -> bool {
    path.as_ref()
        .extension()
        .is_some_and(|ext| ext.eq_ignore_ascii_case("bsn") || ext.eq_ignore_ascii_case("rs"))
}

pub fn is_document(path: impl AsRef<Path>, source: &str) -> bool {
    path.as_ref().extension().is_some_and(|ext| {
        ext.eq_ignore_ascii_case("bsn")
            // 原生 Rust 只有首行显式声明可编辑时才进入画布，普通源码沿用文本工作区。
            || ext.eq_ignore_ascii_case("rs") && is_rust_ui_document(source)
    })
}
