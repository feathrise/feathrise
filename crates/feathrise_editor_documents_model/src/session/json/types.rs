//! 后台诊断与格式化的完整身份；偏移始终是当前已确认正文的UTF-8字节位置。

use super::super::{
    history::Selection,
    types::{Document, SourceKey},
};
use bevy::prelude::*;
use std::ops::Range;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct JsonKey {
    pub document: SourceKey,
    pub revision: u64,
}

impl JsonKey {
    pub fn new(doc: &Document) -> Self {
        Self {
            document: doc.source_key(),
            revision: doc.revision,
        }
    }
    pub fn current(&self, doc: &Document) -> bool {
        self.document.path == doc.path
            && self.document.generation == doc.generation
            && self.revision == doc.revision
    }
}

pub use crate::json::types::{Diagnostic, Formatted};

pub struct Validation {
    pub key: JsonKey,
    pub error: Option<Diagnostic>,
}

#[derive(Clone)]
pub struct FormatRequest {
    pub key: JsonKey,
    pub ticket: u64,
    pub source: Entity,
    pub selection: Selection,
}

pub struct WorkResult {
    pub validation: Validation,
    pub request: Option<FormatRequest>,
    pub formatted: Result<Option<Formatted>, String>,
}

pub struct Reveal {
    pub key: JsonKey,
    pub source: Entity,
    pub selection: Range<usize>,
}

pub use crate::json::supported;
