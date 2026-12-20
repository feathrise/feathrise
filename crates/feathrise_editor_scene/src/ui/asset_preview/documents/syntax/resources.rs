//! 单一后台分词槽、可见映射与渲染提取身份；不保留第二份全文或字形布局。

use super::types::*;
use bevy::{prelude::*, tasks::Task};

#[derive(Resource, Default)]
pub(super) struct SyntaxIndex {
    pub task: Option<Task<SyntaxResult>>,
    pub result: Option<SyntaxResult>,
}

#[cfg(test)]
pub(super) use feathrise_editor_documents_model::visuals::syntax::SyntaxPaint;
