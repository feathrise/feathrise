//! 使用独占文本夹具模拟两次文档会话。真实读取、保存、外改保护和保存点都由原实现给出。

use super::*;
use DraftProgress::{Adopted, Busy, Ready};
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
        root: fixture.root.clone(), project_root: None, active: Some("说明.md".into()), visible: true, ..Default::default()
    });
    world
}

fn adopt(apply: &mut ApplyDraft, world: &mut World) -> u64 {
    let Adopted(revision) = apply(world, DraftStep::Adopt).unwrap() else { panic!("未接管文本草稿") };
    revision
}

#[test]
fn restored_text_starts_dirty_without_history_and_saves_original_line_endings() {
    let fixture = Fixture::new();
    let mut apply = capture(&fixture);
    let mut world = open(&fixture);
    assert_eq!(apply(&mut world, DraftStep::Probe).unwrap(), Busy);
    let mut fresh = fixture.document();
    fresh.mode = ViewMode::Preview;
    world.resource_mut::<DocumentState>().documents.push(fresh);
    adopt(&mut apply, &mut world);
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
    // 恢复后没有再采过脏正文，立即保存并淘汰仍须清掉接管的副本。
    assert_eviction_retires_once(&fixture, &mut world, "说明.md");
}

#[test]
fn recovery_waits_for_the_visible_text_sidebar() {
    let fixture = Fixture::new();
    let mut apply = capture(&fixture);
    let mut world = open(&fixture);
    world.resource_mut::<DocumentState>().documents.push(fixture.document());
    let target = (ADAPTER.bind)(&world, "说明.md").unwrap();
    assert_eq!(apply(&mut world, DraftStep::Probe).unwrap(), Ready);

    // 收起右栏只改变可见性，仍选中原路径不能继续授权后台回包。
    world.resource_mut::<DocumentState>().visible = false;
    assert_eq!(target(&world, "说明.md"), None);
    assert!((ADAPTER.bind)(&world, "说明.md").is_none());
    assert_eq!(apply(&mut world, DraftStep::Adopt).unwrap(), Busy);
    assert!(!world.resource::<DocumentState>().current().unwrap().dirty());
    world.resource_mut::<DocumentState>().visible = true;
    assert_eq!(target(&world, "说明.md"), Some(true));
    assert_eq!(apply(&mut world, DraftStep::Probe).unwrap(), Ready);
    let revision = adopt(&mut apply, &mut world);
    let mut snapshots = Vec::new();
    collect(&mut world, &mut snapshots);
    assert_eq!(snapshots.len(), 1);
    assert!(snapshots[0].encode.is_some(), "接管后正文仍未正式保存");
    assert_eq!(snapshots[0].revision, revision, "无新输入时沿用已落盘副本的修订");
}

#[test]
fn recovery_recognizes_the_scene_timeline_and_open_rules_sidebar_only() {
    use feathrise_editor_documents_model::{project_rules::{EMPTY, PATH}, session::rules};
    let fixture = Fixture::new();
    let film = "opening.cinematic.json";
    fixture.write_at(film, serde_json::to_vec(&feathrise_cinematic::Cinematic::new("opening", "开场")).unwrap());
    fixture.write_at(PATH, EMPTY);
    let mut world = open(&fixture);
    let mut state = world.resource_mut::<DocumentState>();
    state.documents = vec![fixture.document_at(film), fixture.document_at(PATH)];
    state.visible = false;
    state.active = Some(film.into());
    state.cinematic = Some(cinematic::SceneCinematic {
        scene: feathrise_scene_content::SceneId::parse("M1-SAMPLE").unwrap(), path: film.into(),
    });
    rules::open_sidebar_project_rules_section(&mut state, &fixture.root.join(PATH), rules::Tab::Variables).unwrap();
    // 两个入口都不需要普通正文面板。关闭后即使路径和文档还在缓存，也不再接受回包。
    let timeline = (ADAPTER.bind)(&world, film).unwrap();
    let rules = (ADAPTER.bind)(&world, PATH).unwrap();
    world.resource_mut::<DocumentState>().cinematic = None;
    assert_eq!(timeline(&world, film), None);
    assert_eq!(rules(&world, PATH), Some(true));
    world.resource_mut::<DocumentState>().sidebar_rules.page = None;
    assert_eq!(rules(&world, PATH), None);
}

#[test]
fn recovery_waits_for_the_same_text_session_after_parking_and_closing_its_tab() {
    use feathrise_editor_core::workspace_tabs::{close, CloseTab};
    let fixture = Fixture::new();
    let mut apply = capture(&fixture);
    fixture.write_at("另一份.md", "乙");
    let mut world = open(&fixture);
    let mut workspace = Default::default();
    let mut state = world.resource_mut::<DocumentState>();
    state.documents = vec![fixture.document(), fixture.document_at("另一份.md")];
    state.expand("说明.md".into(), &mut workspace).unwrap();
    state.central_active = true;
    let id = state.active_tab_id().unwrap();
    let target = (ADAPTER.bind)(&world, "说明.md").unwrap();
    assert_eq!(apply(&mut world, DraftStep::Probe).unwrap(), Ready);

    // 工作台的 sync_selection 在展开后同步活动正文，停放或关闭都保留原文档缓存。
    let mut state = world.resource_mut::<DocumentState>();
    state.expand("另一份.md".into(), &mut workspace).unwrap();
    state.active = state.expanded.as_ref().map(|tab| tab.path.clone());
    assert_eq!(state.parked[0].id, id);
    assert_eq!(apply(&mut world, DraftStep::Probe).unwrap(), Ready);
    let binding = |world: &World| (target(world, "说明.md"), (ADAPTER.bind)(world, "说明.md").is_some());
    let parked = binding(&world);
    {
        let state = &mut *world.resource_mut::<DocumentState>();
        assert!(matches!(close(&mut state.expanded, &mut state.parked, id, true), CloseTab::Background));
        assert!(!state.has_tab_path("说明.md") && state.documents.len() == 2);
    }
    assert_eq!(parked, (Some(true), true), "停放的标签仍由工作台持有");
    assert_eq!(binding(&world), (None, false), "关闭后仅有缓存不能接管");
    assert_eq!(apply(&mut world, DraftStep::Adopt).unwrap(), Busy);

    let mut state = world.resource_mut::<DocumentState>();
    state.expand("说明.md".into(), &mut workspace).unwrap();
    state.active = state.expanded.as_ref().map(|tab| tab.path.clone());
    assert_ne!(state.active_tab_id().unwrap(), id);
    assert_eq!(target(&world, "说明.md"), Some(true));
    assert_eq!(apply(&mut world, DraftStep::Probe).unwrap(), Ready);
    adopt(&mut apply, &mut world);
    let state = world.resource::<DocumentState>();
    assert_eq!(state.current().unwrap().source_text(), "甲\n乙\n草稿\n");
    assert_eq!(state.documents[1].source_text(), "乙");
    assert!(!state.documents[1].dirty());
}

// 只挂正文的正式输入链。恢复适配在本帧呈现之后拿到回包，对应场景的 Last。
mod focused_body {
    use super::*;
    use crate::{history, native, resources::DocumentInputs};
    use bevy::{
        input_focus::{FocusCause, InputFocus},
        prelude::{App, ComputedNode, IntoScheduleConfigs, Update},
        text::{FontCx, LayoutCx, TextEdit},
    };

    fn focused(fixture: &Fixture) -> (App, ApplyDraft) {
        let mut apply = capture(fixture);
        let mut app = App::new();
        let mut state = open(fixture).remove_resource::<DocumentState>().unwrap();
        state.documents.push(fixture.document());
        app.insert_resource(state)
            .init_resource::<FontCx>()
            .init_resource::<LayoutCx>()
            .init_resource::<bevy::clipboard::Clipboard>()
            .init_resource::<DocumentInputs>()
            .init_resource::<InputFocus>()
            .init_resource::<history::HistoryCapture>()
            .add_systems(Update, (
                history::prepare, bevy::text::apply_text_edits, session::capture_edits, native::bind,
            ).chain());
        let source = app.world_mut().spawn((
            DocumentSource::default(), EditableText::default(), ComputedNode::default(),
        )).id();
        app.update();
        app.update(); // bind 赋予真实身份后，先让原生系统消费 TextStart。
        let doc = app.world().resource::<DocumentState>().current().unwrap();
        assert_eq!(app.world().get::<DocumentSource>(source).unwrap().key, Some(doc.source_key()));
        assert_eq!(apply(app.world_mut(), DraftStep::Probe).unwrap(), Ready);

        // 等待后台复核期间，作者点“编辑”，正文拿到焦点，还没输入。
        app.world_mut().resource_mut::<InputFocus>().set(source, FocusCause::Navigated);
        app.update();
        assert!(!session::input_busy(app.world().get::<EditableText>(source).unwrap()));
        (app, apply)
    }

    fn queue_insert(app: &mut App) {
        let source = app.world().resource::<InputFocus>().get().expect("正文仍持有焦点");
        // 显式移动到文末，不假定无窗口夹具与实际字体布局会给出相同的初始光标。
        let mut input = app.world_mut().get_mut::<EditableText>(source).unwrap();
        input.queue_edit(TextEdit::TextEnd(false));
        input.queue_edit(TextEdit::Insert("新".into()));
    }

    fn check_insert(app: &mut App, expected: &str) {
        app.update();
        let source = app.world().resource::<InputFocus>().get().unwrap();
        let doc = app.world().resource::<DocumentState>().current().unwrap();
        assert_eq!(doc.source_text(), expected, "第一笔输入必须进入当前正文");
        assert_eq!(app.world().get::<EditableText>(source).unwrap().value(), expected);
        assert!(doc.dirty() && doc.history.can_undo());
    }

    #[test]
    fn first_native_insert_after_idle_recovery_reaches_the_document() {
        let fixture = Fixture::new();
        let (mut app, mut apply) = focused(&fixture);
        assert!(matches!(apply(app.world_mut(), DraftStep::Adopt).unwrap(), Adopted(_)));
        // 两帧之间不手动重绑，下一帧键入仍送给屏幕上的同一个正文实体。
        queue_insert(&mut app);
        check_insert(&mut app, "甲\n乙\n草稿\n新");
    }

    #[test]
    fn pending_native_insert_wins_over_the_late_recovery() {
        let fixture = Fixture::new();
        let (mut app, mut apply) = focused(&fixture);
        queue_insert(&mut app);
        assert_eq!(apply(app.world_mut(), DraftStep::Adopt).unwrap(), Busy);
        check_insert(&mut app, "甲\n乙\n新");
        assert!(apply(app.world_mut(), DraftStep::Probe).is_err());
        assert_eq!(app.world().resource::<DocumentState>().current().unwrap().source_text(), "甲\n乙\n新");
        assert_eq!(std::fs::read(fixture.root.join("说明.md")).unwrap(), ORIGINAL.as_bytes());
    }
}

#[test]
fn recovery_captures_the_first_text_edit_before_sampling_even_after_tab_close() {
    let fixture = Fixture::new();
    let mut apply = capture(&fixture);
    let mut world = open(&fixture);
    let mut state = world.resource_mut::<DocumentState>();
    state.documents.push(fixture.document());
    state.expand("说明.md".into(), &mut Default::default()).unwrap();
    state.central_active = true;
    assert_eq!(apply(&mut world, DraftStep::Probe).unwrap(), Ready);
    let revision = adopt(&mut apply, &mut world);

    // 第一笔编辑早于任何周期采集，关签后的脏缓存仍要交给副本写入流程。
    let mut state = world.resource_mut::<DocumentState>();
    let doc = state.current_mut().unwrap();
    let adopted = DocumentVersion::of(doc);
    doc.edit("甲\n乙\n草稿!\n");
    assert!(!adopted.matches(doc) && doc.dirty() && doc.history.can_undo());
    assert_eq!(state.close_all_tabs().unwrap().0, "说明.md");
    state.active = None;
    state.visible = false;
    let mut snapshots = Vec::new();
    collect(&mut world, &mut snapshots);
    assert_eq!(snapshots.len(), 1);
    let first = snapshots.pop().unwrap();
    assert_eq!(first.key, "说明.md");
    assert_ne!(first.revision, revision, "首次周期采集不能把后来输入误记为原副本");
    assert_eq!(first.encode.unwrap()().unwrap().bytes, "甲\r\n乙\n草稿!\r\n".as_bytes());
    assert_eq!(std::fs::read(fixture.root.join("说明.md")).unwrap(), ORIGINAL.as_bytes());
}

#[test]
fn recovery_does_not_follow_an_equal_generation_rename() {
    check_rename(false);
}

#[test]
fn recovery_captures_a_different_first_edit_after_an_equal_generation_rename() {
    check_rename(true);
}

fn check_rename(edit: bool) {
    let fixture = Fixture::new();
    fixture.write(ORIGINAL);
    fixture.write_at("另一份.md", ORIGINAL);
    let mut world = open(&fixture);
    let mut a = fixture.document();
    a.generation = 2;
    let b = fixture.document_at("另一份.md");
    world.resource_mut::<DocumentState>().documents = vec![a, b];
    let target = (ADAPTER.bind)(&world, "说明.md").unwrap();
    let first_input = |world: &mut World, text: &str| {
        let mut state = world.resource_mut::<DocumentState>();
        let doc = state.current_mut().unwrap();
        doc.edit(text);
        assert_eq!((doc.generation, doc.revision), (2, 1));
        let mut docs = Vec::new();
        collect(world, &mut docs);
        let draft = docs.into_iter().find(|entry| entry.key == "说明.md").unwrap();
        assert_eq!(draft.encode.unwrap()().unwrap().bytes, text.as_bytes());
        draft.revision
    };
    let before = edit.then(|| first_input(&mut world, "甲稿"));
    // 与文件整理回执相同，A 改名后 B 移到原路径，各自递增一代，B 恰好撞上 A 的旧代次。
    let mut state = world.resource_mut::<DocumentState>();
    if edit {
        assert!(state.documents[0].travel(false).is_some());
        assert!(!state.documents[0].dirty(), "旧稿必须先退到干净点才可移动");
    }
    for (doc, path) in state.documents.iter_mut().zip(["原件.md", "说明.md"]) {
        std::fs::rename(&doc.disk.path, fixture.root.join(path)).unwrap();
        doc.path = path.into();
        doc.disk.path = fixture.root.join(path);
        doc.generation += 1;
    }
    // 整理回执跟随原文件，作者再选回同一路径的另一份正文。
    state.active = Some("原件.md".into());
    assert_eq!(state.current().unwrap().generation, 3);
    state.active = Some("说明.md".into());
    assert_eq!(state.documents[1].generation, 2);
    assert_eq!(state.documents[0].disk.digest, state.documents[1].disk.digest);
    assert_eq!(target(&world, "说明.md"), Some(false));
    if let Some(prior) = before {
        assert_ne!(first_input(&mut world, "乙稿"), prior, "同路径上的另一份正文不能沿用旧稿回执");
    }
}

#[test]
fn recovery_probe_rejects_a_reloaded_text_generation() {
    let fixture = Fixture::new();
    let mut apply = capture(&fixture);
    let mut world = open(&fixture);
    world.resource_mut::<DocumentState>().documents.push(fixture.document());
    let target = (ADAPTER.bind)(&world, "说明.md").unwrap();
    assert_eq!(target(&world, "说明.md"), Some(true));
    assert_eq!(apply(&mut world, DraftStep::Probe).unwrap(), Ready);
    assert!(!world.contains_resource::<Tracked>());
    let mut state = world.resource_mut::<DocumentState>();
    let doc = state.current().unwrap();
    assert!(!doc.dirty() && doc.generation == 1 && doc.source_text() == "甲\n乙\n");
    // 外部刷新仍是同源同字节，新会话不能继承探测旧会话的许可。
    let (disk, body) = feathrise_editor_documents_model::session::io::load(&fixture.root, "说明.md").unwrap();
    let generation = session::replace_loaded(&mut state, 0, disk, body).generation;
    assert_ne!(generation, 1);
    assert_eq!(target(&world, "说明.md"), Some(false));
    let current = world.resource::<DocumentState>().current().unwrap();
    assert!(!current.dirty() && current.generation == generation && current.source_text() == "甲\n乙\n");
    assert!(!world.contains_resource::<Tracked>());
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
    assert!(snapshots.is_empty());
    assert_eq!(apply(&mut world, DraftStep::Probe).unwrap(), Busy);
    let mut state = world.resource_mut::<DocumentState>();
    state.saving = Some("其他.md".into());
    state.saving_batch.push(key);
    collect(&mut world, &mut snapshots);
    assert!(snapshots.is_empty());
    assert_eq!(apply(&mut world, DraftStep::Adopt).unwrap(), Busy);
    world.resource_mut::<DocumentState>().saving_batch.clear();
    assert_eq!(apply(&mut world, DraftStep::Probe).unwrap(), Ready);
    adopt(&mut apply, &mut world);
}

#[test]
fn recovery_retires_undone_text_evicted_before_the_next_sample() {
    let fixture = Fixture::new();
    fixture.write(ORIGINAL);
    let mut world = open(&fixture);
    let mut state = world.resource_mut::<DocumentState>();
    state.documents.push(fixture.document());
    state.current_mut().unwrap().edit("未保存的修改");
    let mut snapshots = Vec::new();
    collect(&mut world, &mut snapshots);
    let first = snapshots.pop().unwrap();
    assert_eq!(first.encode.unwrap()().unwrap().bytes, "未保存的修改".as_bytes());

    // 撤销到磁盘版本后立即关签并打开新文档。两次采样之间淘汰缓存，仍须退役已撤销的副本。
    world.resource_mut::<DocumentState>().current_mut().unwrap().travel(false).unwrap();
    assert_eviction_retires_once(&fixture, &mut world, &first.key);
    assert_eq!(std::fs::read(fixture.root.join(first.key)).unwrap(), ORIGINAL.as_bytes());
}

fn assert_eviction_retires_once(fixture: &Fixture, world: &mut World, key: &str) {
    use feathrise_editor_documents_model::constants::MAX_DOCUMENTS;
    let mut state = world.resource_mut::<DocumentState>();
    state.expand(key.into(), &mut Default::default()).unwrap();
    assert_eq!(state.close_unmodified_tabs().unwrap().0, key);
    for i in 1..MAX_DOCUMENTS {
        let key = format!("其他{i}.md");
        fixture.write_at(&key, "其他文件");
        state.documents.push(fixture.document_at(&key));
    }
    state.request_load("新文档.md".into());
    assert!(state.pending_load.is_some() && !state.documents.iter().any(|doc| doc.path == key));
    let mut snapshots = Vec::new();
    collect(world, &mut snapshots);
    assert_eq!(snapshots.iter().filter(|doc| doc.key == key && doc.encode.is_none()).count(), 1);
    snapshots.clear();
    collect(world, &mut snapshots);
    assert!(snapshots.iter().all(|doc| doc.key != key));
}

#[test]
fn external_version_between_prepare_and_open_wins() {
    let fixture = Fixture::new();
    let mut apply = capture(&fixture);
    fixture.write("外部新版");
    let mut world = open(&fixture);
    world.resource_mut::<DocumentState>().documents.push(fixture.document());
    assert!(apply(&mut world, DraftStep::Adopt).is_err());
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
    assert!(apply(&mut world, DraftStep::Adopt).is_err());
    assert!(world.resource_mut::<DocumentState>().current_mut().unwrap().travel(true).is_some());
    assert_eq!(world.resource::<DocumentState>().current().unwrap().source_text(), "重开后输入");
}
