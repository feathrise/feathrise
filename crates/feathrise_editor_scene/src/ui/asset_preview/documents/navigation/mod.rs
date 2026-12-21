//! 编译诊断的源码定位沿用统一导航视区规则。
pub(super) use feathrise_editor_documents_model::navigation::{
    reveal::reveal_selection, types::NavigationSystemSet,
};

#[cfg(test)]
use feathrise_editor_document_session::testing::navigation::{control, resources, types};
#[cfg(test)]
use feathrise_editor_documents_model::navigation::components;
#[cfg(test)]
mod tests;
#[cfg(test)]
mod replacement_tests;
#[cfg(test)]
mod replacement_gpu_tests;
#[cfg(test)]
pub(super) use tests::gpu_assert_navigation;
#[cfg(test)]
pub(super) use replacement_gpu_tests::gpu_assert_replacement;

#[cfg(test)]
mod index {
    pub(super) use feathrise_editor_document_session::testing::navigation::index::*;
    use super::types::{IndexKey, TextIndex};

    pub(super) fn build(key: IndexKey, source: &str) -> TextIndex {
        (feathrise_editor_documents::content_operations().build_text_index)(key, source)
    }
}

#[cfg(test)]
mod replace {
    pub(super) use feathrise_editor_document_session::testing::navigation::replace::*;
    use super::types::{ReplacementRequest, ReplacedContent};
    use std::sync::Arc;

    pub(super) fn prepare(
        source: &str, pages: &[Arc<str>], crlf: bool, bom: bool, request: &ReplacementRequest,
    ) -> Result<Option<ReplacedContent>, String> {
        prepare_with(feathrise_editor_documents::content_operations(), source, pages, crlf, bom, request)
    }
}
