//! 历史单测与宿主原生编辑测试使用同一份文档夹具。
use super::super::{io, types::{Document, DiskIdentity, ViewMode}};
use bevy::prelude::{default, Vec2};
use std::{path::PathBuf, sync::Arc};

pub fn fixture_document(raw: &str) -> Document {
    Document {
        path: "history.json".into(),
        format: crate::types::DocumentFormat::Config,
        generation: 1,
        disk: DiskIdentity {
            project_rules: false,
            path: PathBuf::from("history.json"),
            digest: [0; 32],
            bom: false,
            crlf: raw.contains("\r\n"),
        },
        pages: io::source_pages(raw),
        source: Arc::from(raw.replace("\r\n", "\n")),
        revision: 0,
        saved_revision: 0,
        history: default(),
        preview: Arc::new(Vec::new()),
        preview_revision: None,
        preview_clipped: false,
        mode: ViewMode::Edit,
        preview_scroll: Vec2::ZERO,
        confirm_reload: false,
        external: default(),
        status: String::new(),
    }
}
