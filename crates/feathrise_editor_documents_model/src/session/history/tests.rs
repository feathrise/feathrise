//! 验证共享正文历史、选区方向、混合换行、历史预算与保存点，快照仅在模型内部可见。
use super::{fixture_document as document, types::*};
use crate::history::constants::*;
use bevy::prelude::default;
use std::{sync::Arc, time::{Instant, Duration}};

fn typing(before: usize, after: usize, at: Instant) -> EditContext {
    EditContext {
        before: Selection {
            anchor: before,
            focus: before,
        },
        after: Selection {
            anchor: after,
            focus: after,
        },
        typing: true,
        at,
    }
}

#[test]
fn history_restores_exact_mixed_line_endings_content_selection_and_clean_save_point() {
    let raw = "中文\r\n第二行\n尾部🙂\r\n";
    let mut doc = document(raw);
    let original_source = doc.source.clone();
    let original_pages = doc.pages.clone();
    doc.edit_with(
        "修改\n第二行\n尾部🙂\n",
        EditContext {
            before: Selection {
                anchor: 6,
                focus: 0,
            },
            after: Selection {
                anchor: 6,
                focus: 6,
            },
            ..default()
        },
    );
    assert!(doc.dirty());
    assert_eq!(
        doc.travel(false),
        Some(Selection {
            anchor: 6,
            focus: 0
        })
    );
    assert!(Arc::ptr_eq(&doc.source, &original_source));
    assert_eq!(doc.pages, original_pages);
    assert!(!doc.dirty());
    assert_eq!(
        doc.revision, 2,
        "派生修订不能倒退，否则旧后台结果会重新有效"
    );
    assert_eq!(
        doc.travel(true),
        Some(Selection {
            anchor: 6,
            focus: 6
        })
    );
    assert!(doc.dirty());
    assert_eq!(doc.revision, 3);
}

#[test]
fn history_merges_contiguous_typing_but_timeout_motion_and_delete_are_separate() {
    let mut doc = document("");
    let at = Instant::now();
    doc.edit_with("中", typing(0, 3, at));
    doc.edit_with("中文", typing(3, 6, at + Duration::from_millis(100)));
    assert_eq!(doc.history.undo.len(), 1);
    doc.edit_with("中文a", typing(6, 7, at + Duration::from_secs(2)));
    assert_eq!(doc.history.undo.len(), 2);
    doc.edit_with("b中文a", typing(0, 1, at + Duration::from_millis(2100)));
    assert_eq!(doc.history.undo.len(), 3, "光标位置不同不能合并");
    doc.edit("b中文"); // 删除没有typing资格，即使很快仍是独立一步。
    assert_eq!(doc.history.undo.len(), 4);
    doc.travel(false);
    assert_eq!(doc.source_text(), "b中文a");
    doc.travel(false);
    assert_eq!(doc.source_text(), "中文a");
    doc.travel(false);
    assert_eq!(doc.source_text(), "中文");
    doc.travel(false);
    assert_eq!(doc.source_text(), "");
    assert!(!doc.dirty());
}

#[test]
fn history_new_edit_after_undo_discards_redo_and_cannot_reuse_a_content_identity() {
    let mut doc = document("a");
    doc.edit("b");
    doc.edit("c");
    doc.saved_revision = doc.content_revision();
    doc.travel(false);
    assert!(doc.dirty());
    let previous = doc.content_revision();
    doc.edit("d");
    assert!(!doc.history.can_redo());
    assert!(doc.content_revision() > previous);
    assert!(doc.dirty());
}

#[test]
fn history_save_receipt_marks_only_submitted_content_even_after_travel() {
    let mut doc = document("原文");
    doc.edit("提交的内容");
    let submitted = doc.content_revision();
    doc.edit("更新的内容");
    doc.travel(false);
    let revision = doc.revision;
    doc.saved_revision = submitted; // 异步回执来到时已经撤销回提交内容。
    assert_eq!(doc.history_save_point(), Some(1));
    assert!(!doc.dirty());
    assert_ne!(
        revision, doc.saved_revision,
        "内容保存点和任务修订必须分别判断"
    );
    doc.travel(true);
    assert!(doc.dirty());
    assert_eq!(doc.history_save_point(), Some(1));
    doc.travel(false);
    assert!(!doc.dirty());
}

#[test]
fn history_bounds_entry_count_and_shared_snapshot_bytes() {
    let mut doc = document("a");
    for index in 0..300 {
        doc.edit(&format!("修改{index}"));
    }
    assert_eq!(doc.history.undo.len(), MAX_ENTRIES);
    assert_eq!(doc.history_save_point(), None, "原件已被预算裁掉，不能误标新的起点");
    assert!(doc.history.bytes <= MAX_SNAPSHOT_BYTES);
    let large = "a\n".repeat(128 * 1024);
    let mut doc = document(&large);
    for index in 0..24 {
        doc.edit(&format!("{index}\n{large}"));
    }
    assert!(doc.history.undo.len() < MAX_ENTRIES);
    assert!(doc.history.bytes <= MAX_SNAPSHOT_BYTES);
    assert!(doc.history.can_undo());
    while doc.travel(false).is_some() {}
    assert!(doc.history.bytes <= MAX_SNAPSHOT_BYTES);
    doc.edit("分支");
    assert!(!doc.history.can_redo());
    assert!(doc.history.bytes <= MAX_SNAPSHOT_BYTES);
}

#[test]
fn cinematic_history_retains_one_oversized_edit_and_its_redo() {
    let raw = "a".repeat(MAX_SNAPSHOT_BYTES / 3);
    let mut doc = document(&raw);
    doc.path = "long.cinematic.json".into();
    doc.pages = vec![doc.source.clone()];
    let first: Arc<str> = format!("{raw}一").into();
    let second: Arc<str> = format!("{raw}二").into();
    for source in [&first, &second] {
        doc.replace_content(source.clone(), vec![source.clone()], default());
    }
    assert_eq!(doc.history.undo.len(), 1);
    assert!(doc.travel(false).is_some());
    assert!(Arc::ptr_eq(&doc.source, &first));
    assert!(doc.travel(true).is_some());
    assert!(Arc::ptr_eq(&doc.source, &second));
}

#[test]
fn history_snapshot_recording_shares_large_text_and_reports_only_its_own_cost() {
    let source: Arc<str> = "a\n".repeat(128 * 1024).into();
    let snapshot = Snapshot {
        source: source.clone(),
        pages: super::super::io::source_pages(&source),
        content_revision: 0,
        selection: Selection::default(),
    };
    let mut history = DocumentHistory::default();
    let mut times = Vec::new();
    // 测量只含共享快照克隆、登记和预算淘汰；不把它冒充原生全文重排或游戏总帧时。
    for index in 0..512 {
        let start = Instant::now();
        let before = Snapshot {
            content_revision: index,
            ..snapshot.clone()
        };
        let after = Snapshot {
            content_revision: index + 1,
            ..snapshot.clone()
        };
        history.record(before, after, EditContext::default(), false);
        times.push(start.elapsed().as_secs_f64() * 1_000_000.0);
    }
    assert!(history.bytes <= MAX_SNAPSHOT_BYTES);
    assert!(Arc::ptr_eq(
        &history.undo.back().unwrap().after.source,
        &source
    ));
    times.sort_by(f64::total_cmp);
    println!(
        "256 KiB文本、512次共享历史登记/淘汰：中位{:.3}微秒、最大{:.3}微秒（不含原生排版）",
        times[times.len() / 2],
        times[times.len() - 1]
    );
}
