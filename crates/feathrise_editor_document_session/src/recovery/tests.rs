//! 使用独占文本夹具模拟两次文档会话。真实读取、保存、外改保护和保存点都由原实现给出。

use super::*;
use feathrise_editor_documents_model::session::{
    batch_save::types::{FileReceipt, SaveReply}, testing::Fixture, types::{IoSlot, SaveRequest, SourceKey},
};

const ORIGINAL: &str = "\u{feff}甲\r\n乙\n";

fn capture(fixture: &Fixture) -> ApplyDraft {
    fixture.write(ORIGINAL);
    let mut doc = fixture.document();
    doc.edit("甲\n乙\n草稿\n");
    doc.edit("再次修改");
    assert!(doc.travel(false).is_some());
    assert!(doc.history.can_undo() && doc.history.can_redo());
    let mut world = World::new();
    world.insert_resource(DocumentState { documents: vec![doc], ..Default::default() });
    let mut snapshots = Vec::new();
    collect(&mut world, &mut snapshots);
    let snapshot = snapshots.pop().unwrap();
    // 后台编码启动前又重做，已冻结的页不能跟着改变。
    assert!(world.resource_mut::<DocumentState>().documents[0].travel(true).is_some());
    let payload = snapshot.encode.unwrap()().unwrap();
    assert_eq!(payload.bytes, "甲\r\n乙\n草稿\r\n".as_bytes());
    prepare(&snapshot.key, payload).unwrap()
}

fn open(fixture: &Fixture) -> World {
    let mut world = World::new();
    world.insert_resource(DocumentState {
        root: fixture.root.clone(), project_root: None, active: Some("说明.md".into()), ..Default::default()
    });
    world
}

#[test]
fn restored_text_starts_dirty_without_history_and_saves_original_line_endings() {
    let fixture = Fixture::new();
    let mut apply = capture(&fixture);
    let mut world = open(&fixture);
    assert!(!apply(&mut world).unwrap());
    let mut fresh = fixture.document();
    fresh.mode = ViewMode::Preview;
    world.resource_mut::<DocumentState>().documents.push(fresh);
    assert!(apply(&mut world).unwrap());
    assert_eq!(std::fs::read(fixture.root.join("说明.md")).unwrap(), ORIGINAL.as_bytes());
    let mut state = world.resource_mut::<DocumentState>();
    let doc = state.current_mut().unwrap();
    assert!(doc.dirty() && doc.generation != 1 && doc.mode == ViewMode::Edit);
    assert_eq!(doc.source_text(), "甲\n乙\n草稿\n");
    assert!(!doc.history.can_undo() && !doc.history.can_redo());
    doc.edit("甲\n乙\n草稿!\n");
    state.request_save();
    let Some(IoSlot::Save { roots, request: SaveRequest::One { ticket, path, generation, revision, disk, pages } }) = state.io.take()
        else { panic!("未沿原文档入口保存") };
    let result = crate::io::save_source(&roots, &path, &disk, &pages);
    state.saving = None;
    crate::batch_save::adopt(&mut state, None, SaveReply {
        ticket, roots, files: vec![FileReceipt { index: 0, key: SourceKey { path, generation }, revision, result }],
    });
    assert!(!state.current().unwrap().dirty());
    assert_eq!(std::fs::read(fixture.root.join("说明.md")).unwrap(), "\u{feff}甲\r\n乙\n草稿!\r\n".as_bytes());
    let mut snapshots = Vec::new();
    collect(&mut world, &mut snapshots);
    assert!(snapshots.pop().unwrap().encode.is_none());
}

#[test]
fn saving_keeps_the_previous_copy_even_for_a_clean_batch_member() {
    let fixture = Fixture::new();
    let mut apply = capture(&fixture);
    let mut world = open(&fixture);
    let doc = fixture.document();
    let key = doc.source_key();
    let mut snapshots = Vec::new();
    let mut state = world.resource_mut::<DocumentState>();
    state.documents.push(doc);
    state.saving = Some(key.path.clone());
    collect(&mut world, &mut snapshots);
    assert!(snapshots.is_empty() && !apply(&mut world).unwrap());
    let mut state = world.resource_mut::<DocumentState>();
    state.saving = Some("其他.md".into());
    state.saving_batch.push(key);
    collect(&mut world, &mut snapshots);
    assert!(snapshots.is_empty() && !apply(&mut world).unwrap());
    world.resource_mut::<DocumentState>().saving_batch.clear();
    assert!(apply(&mut world).unwrap());
}

#[test]
fn external_version_between_prepare_and_open_wins() {
    let fixture = Fixture::new();
    let mut apply = capture(&fixture);
    fixture.write("外部新版");
    let mut world = open(&fixture);
    world.resource_mut::<DocumentState>().documents.push(fixture.document());
    assert!(apply(&mut world).is_err());
    let doc = world.resource::<DocumentState>().current().unwrap();
    assert!(!doc.dirty() && doc.source_text() == "外部新版");
}

#[test]
fn undo_to_clean_does_not_let_recovery_discard_new_history() {
    let fixture = Fixture::new();
    let mut apply = capture(&fixture);
    let mut doc = fixture.document();
    doc.edit("重开后输入");
    assert!(doc.travel(false).is_some() && !doc.dirty());
    let mut world = open(&fixture);
    world.resource_mut::<DocumentState>().documents.push(doc);
    assert!(apply(&mut world).is_err());
    assert!(world.resource_mut::<DocumentState>().current_mut().unwrap().travel(true).is_some());
    assert_eq!(world.resource::<DocumentState>().current().unwrap().source_text(), "重开后输入");
}
