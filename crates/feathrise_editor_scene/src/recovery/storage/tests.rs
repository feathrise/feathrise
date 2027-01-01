//! 真文件验证重开、外改与清理。工程和恢复区都在本次独占目录，不绑定全局工作台或改动用户环境。

use super::*;
use super::super::Pending;
use feathrise_editor_core::recovery::{DraftProgress, DraftStep};
use std::sync::atomic::{AtomicU64, Ordering};

const ORIGINAL: &[u8] = b"\xef\xbb\xbfsource\r\n";

struct Fixture(PathBuf);

impl Fixture {
    fn new() -> Self {
        static NEXT: AtomicU64 = AtomicU64::new(0);
        let path = std::env::temp_dir().join(format!(
            "feathrise-draft-{}-{}-{}", std::process::id(), now(), NEXT.fetch_add(1, Ordering::Relaxed),
        ));
        fs::create_dir(&path).unwrap();
        let temp = Self(path.canonicalize().unwrap());
        fs::create_dir(temp.0.join("project")).unwrap();
        fs::create_dir(temp.0.join("state")).unwrap();
        fs::write(temp.source(), ORIGINAL).unwrap();
        temp
    }

    fn reopen(&self) -> Store {
        Store { root: self.0.join("project"), folder: self.0.join("state"), project: "本工程".into() }
    }

    fn source(&self) -> PathBuf { self.0.join("project").join("说明.md") }

    fn payload(&self, bytes: &[u8]) -> DraftPayload {
        DraftPayload { bytes: bytes.to_vec(), sources: vec![(self.source(), Some(bytes_hash(ORIGINAL)))] }
    }
}

impl Drop for Fixture {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn doc() -> Document { Document { kind: "text".into(), key: "说明.md".into() } }

fn only(store: &Store, expected: bool) -> Record {
    let mut rows = store.scan().unwrap();
    assert_eq!(rows.len(), 1);
    let (record, matches) = rows.pop().unwrap().unwrap();
    assert_eq!(matches, expected);
    record
}

#[test]
fn reopen_roundtrips_bytes_and_only_the_current_record_can_retire() {
    let temp = Fixture::new();
    let first = temp.reopen().save(doc(), temp.payload(b"\0draft\xff"), None).unwrap();
    let store = temp.reopen();
    let record = only(&store, true);
    assert_eq!(record.doc, doc());
    let payload = store.load(&record).unwrap();
    assert_eq!(payload.bytes, b"\0draft\xff");
    assert_eq!(payload.sources, temp.payload(b"").sources);
    let current = store.save(doc(), temp.payload(b"revised"), Some(&record)).unwrap();
    assert!(store.load(&first).is_err());
    assert!(store.remove(&record).is_err());
    assert!(store.save(doc(), temp.payload(b"stale"), Some(&record)).is_err());
    assert_eq!(temp.reopen().load(&only(&store, true)).unwrap().bytes, b"revised");
    store.remove(&current).unwrap();
    assert!(temp.reopen().scan().unwrap().is_empty());
    assert_eq!(fs::read(temp.source()).unwrap(), ORIGINAL);
}

#[test]
fn deferred_record_survives_a_different_session_saving_and_closing_the_same_document() {
    let temp = Fixture::new();
    let deferred = temp.reopen().save(doc(), temp.payload(b"later"), None).unwrap();
    let next = temp.reopen();
    let mine = next.save(doc(), temp.payload(b"new session"), None).unwrap();
    assert_ne!(deferred.path, mine.path);
    assert_eq!(next.scan().unwrap().len(), 2);
    next.remove(&mine).unwrap();
    let reopened = temp.reopen();
    let old = only(&reopened, true);
    assert_eq!(old.path, deferred.path);
    assert_eq!(reopened.load(&old).unwrap().bytes, b"later");
    assert_eq!(fs::read(temp.source()).unwrap(), ORIGINAL);
}

#[test]
fn a_byte_identical_replacement_does_not_inherit_the_scanned_record() {
    let temp = Fixture::new();
    let store = temp.reopen();
    let original = store.save(doc(), temp.payload(b"our copy"), None).unwrap();
    let path = &original.path;
    let moved = store.folder.join("moved");
    fs::rename(path, &moved).unwrap();
    fs::copy(&moved, path).unwrap();
    assert!(store.load(&original).is_err());
    assert!(store.remove(&original).is_err());
    assert!(store.save(doc(), temp.payload(b"new edit"), Some(&original)).is_err());
    assert_eq!(fs::read(path).unwrap(), fs::read(&moved).unwrap());
    assert_ne!(only(&store, true).identity, original.identity);
}

#[test]
fn source_modified_after_scan_or_deleted_is_never_adopted() {
    let temp = Fixture::new();
    let store = temp.reopen();
    let record = store.save(doc(), temp.payload(b"unsaved"), None).unwrap();
    let saved = fs::read(&record.path).unwrap();
    let selected = only(&store, true);
    fs::write(temp.source(), b"external edit").unwrap();
    assert!(store.load(&selected).is_err());
    assert_eq!(only(&temp.reopen(), false).path, selected.path);
    assert_eq!(fs::read(temp.source()).unwrap(), b"external edit");
    fs::remove_file(temp.source()).unwrap();
    assert!(store.load(&selected).is_err());
    assert_eq!(fs::read(&record.path).unwrap(), saved);
    assert!(!temp.source().exists());
}

#[test]
fn absent_secondary_source_is_checked_again_when_the_draft_is_selected() {
    let temp = Fixture::new();
    let store = temp.reopen();
    let secondary = store.root.join("未创建.json");
    let mut payload = temp.payload(b"unsaved");
    payload.sources.push((secondary.clone(), Some("missing".into())));
    assert!(store.check_sources(&payload).is_err());
    payload.sources[1].1 = None;
    store.save(doc(), payload, None).unwrap();
    let selected = only(&store, true);
    assert!(store.load(&selected).is_ok());
    fs::write(&secondary, b"new external file").unwrap();
    assert!(store.load(&selected).is_err());
    assert_eq!(only(&store, false).path, selected.path);
    assert_eq!(fs::read(&secondary).unwrap(), b"new external file");
}

#[test]
fn damaged_drafts_survive_alongside_readable_records_and_unfinished_stages() {
    let temp = Fixture::new();
    let store = temp.reopen();
    let record = store.save(doc(), temp.payload(b"intact"), None).unwrap();
    let mut corrupted = fs::read(&record.path).unwrap();
    corrupted[0] ^= 1;
    let bad = store.folder.join("corrupted.draft");
    let partial = store.folder.join(".note.draft.tmp-0-0");
    fs::write(&bad, &corrupted).unwrap();
    fs::write(store.folder.join("truncated.draft"), b"short").unwrap();
    fs::write(&partial, b"unfinished").unwrap();
    let rows = temp.reopen().scan().unwrap();
    assert_eq!(rows.len(), 3);
    assert_eq!(rows.iter().filter(|row| row.is_err()).count(), 2);
    assert_eq!(store.load(&record).unwrap().bytes, b"intact");
    fs::write(&record.path, &corrupted).unwrap();
    assert!(store.remove(&record).is_err());
    assert!(store.save(doc(), temp.payload(b"edit"), Some(&record)).is_err());
    assert_eq!(fs::read(&record.path).unwrap(), corrupted);
    assert_eq!(fs::read(&bad).unwrap(), corrupted);
    assert_eq!(fs::read(&partial).unwrap(), b"unfinished");
}

#[test]
fn project_and_path_ownership_are_required_even_for_identical_bytes() {
    let temp = Fixture::new();
    let store = temp.reopen();
    let mut payload = temp.payload(b"ours");
    let record = store.save(doc(), temp.payload(b"ours"), None).unwrap();
    let second = Fixture::new();
    let other = Store { project: "另一工程".into(), ..second.reopen() };
    assert!(other.load(&record).is_err());
    assert!(other.remove(&record).is_err());
    assert!(other.save(doc(), temp.payload(b"wrong project"), Some(&record)).is_err());
    fs::copy(&record.path, other.folder.join("copied.draft")).unwrap();
    assert!(other.scan().unwrap().pop().unwrap().is_err());
    let outside = temp.0.join("outside.md");
    fs::write(&outside, ORIGINAL).unwrap();
    for path in [outside.clone(), store.root.join("../outside.md"), PathBuf::from("说明.md")] {
        payload.sources[0].0 = path;
        assert!(store.check_sources(&payload).is_err());
    }
    payload.sources.clear();
    assert!(store.save(doc(), payload, None).is_err());
    assert_eq!(fs::read(outside).unwrap(), ORIGINAL);
    assert_eq!(store.load(&record).unwrap().bytes, b"ours");
}

#[test]
fn discard_requires_confirmation_and_back_keeps_the_copy() {
    use super::super::{RecoveryPrompt, prompt::{Action, input}};
    use bevy::prelude::*;
    use feathrise_editor_ui::EditorButtonClick;
    let temp = Fixture::new();
    let store = temp.reopen();
    let row = store.save(doc(), temp.payload(b"draft"), None).unwrap();
    let mut app = App::new();
    app.add_message::<bevy::input::mouse::MouseWheel>().add_systems(Last, input)
        .insert_resource(RecoveryPrompt::scan(&store, 0).unwrap());
    let button = app.world_mut().spawn((Action::Discard, EditorButtonClick::triggered())).id();
    app.update();
    let mut prompt = app.world_mut().resource_mut::<RecoveryPrompt>();
    assert!(prompt.take_action().is_none());
    prompt.cancel();
    assert!(prompt.captures_input() && prompt.take_action().is_none());
    for confirm in [false, true] {
        app.world_mut().entity_mut(button).insert(EditorButtonClick::triggered());
        app.update();
        let action = app.world_mut().resource_mut::<RecoveryPrompt>().take_action();
        if confirm {
            let (selected, discard) = action.unwrap();
            assert!(discard && selected.len() == 1);
            store.remove(&selected[0]).unwrap();
        } else {
            assert!(action.is_none());
            assert_eq!(store.load(&row).unwrap().bytes, b"draft");
        }
    }
    assert!(store.scan().unwrap().is_empty());
    assert_eq!(fs::read(temp.source()).unwrap(), ORIGINAL);
}

#[test]
fn unselected_and_unopened_documents_do_not_decode_or_own_the_old_record() {
    use super::super::{Session, RecoveryPrompt, DraftAdapters, Instant};
    use feathrise_editor_core::recovery::DraftAdapter;
    use bevy::prelude::*;
    let temp = Fixture::new();
    let store = temp.reopen();
    let record = store.save(doc(), temp.payload(b"later"), None).unwrap();
    let mut prompt = RecoveryPrompt::scan(&store, 0).unwrap();
    assert!(prompt.captures_input());
    prompt.cancel();
    assert!(prompt.take_action().is_none());
    let mut world = World::new();
    world.insert_resource(DraftAdapters(vec![DraftAdapter {
        kind: "text", bind: |_, _| None, collect: |_, _| {},
        prepare: |_, _| panic!("未打开的文件不能提前解码"),
    }]));
    let mut state = Session {
        store: Some(store.clone()), job: None, owned: default(), pending: default(), selected: default(),
        edits: default(), next: Instant::now(), last_error: String::new(), exiting: false,
        #[cfg(feature = "validation")]
        adopted: Vec::new(),
    };
    state.selected.insert(record.doc.clone());
    state.pending.push_back(Pending::new(record));
    for _ in 0..4 { state.restore_one(&mut world, DraftStep::Probe); }
    assert!(state.owned.is_empty() && state.job.is_none());
    assert_eq!(state.pending.len(), 1);
    let old = state.pending[0].record.clone();
    assert_eq!(store.load(&old).unwrap().bytes, b"later");

    // 后台回包前用户已经在同一文档输入并切走。停放中的新修订必须可以另存。
    world.resource_mut::<DraftAdapters>().0[0].collect = |_, out| {
        out.push(super::super::DraftCapture {
            key: doc().key, revision: 7, encode: Some(Box::new(|| panic!("刚输入时不立即编码"))),
        });
    };
    world.init_resource::<RecoveryPrompt>();
    world.insert_resource(state);
    super::super::tick(&mut world);
    super::super::tick(&mut world);
    let state = world.resource::<Session>();
    assert!(state.selected.is_empty() && state.pending.is_empty() && state.owned.is_empty());
    assert_eq!(state.edits[&doc()].version, 7);
    assert_eq!(store.load(&old).unwrap().bytes, b"later");
}

#[derive(Clone, Copy, PartialEq)]
enum Hold { Decoded, Busy, Reload, FirstInput, ResumeBlocked }

// 使用真实存储、后台读取和主帧队列。分别卡在首次解码后未取走回包、文档忙和同名重开。
fn delayed_adoption(hold: Hold, change: impl FnOnce(&Path, &Path), accept: bool) {
    use super::super::{DraftAdapters, EditorLocale, Instant, RecoveryPrompt, Session, tick};
    use bevy::{prelude::*, tasks::{IoTaskPool, TaskPool}};
    use feathrise_editor_core::recovery::DraftAdapter;
    #[derive(Resource, Default)]
    struct Target {
        busy: bool, waited: bool, adopted: bool, version: u64, source: PathBuf,
        away: bool, reserved: bool,
    }

    IoTaskPool::get_or_init(TaskPool::new);
    let temp = Fixture::new();
    let store = temp.reopen();
    let record = store.save(doc(), temp.payload(b"draft"), None).unwrap();
    let mut world = World::new();
    world.init_resource::<EditorLocale>();
    world.init_resource::<RecoveryPrompt>();
    world.init_resource::<Messages<crate::standalone::SavedPlayFeedback>>();
    world.insert_resource(Target { busy: hold == Hold::Busy, source: temp.source(), ..default() });
    world.insert_resource(DraftAdapters(vec![DraftAdapter {
        kind: "text",
        collect: |world, out| {
            let target = world.resource::<Target>();
            if !target.adopted { return; }
            let revision = target.version;
            let source = target.source.clone();
            out.push(super::super::DraftCapture {
                key: doc().key, revision, encode: Some(Box::new(move || Ok(DraftPayload {
                    bytes: if revision == 7 { b"draft".to_vec() } else { b"first edit".to_vec() },
                    sources: vec![(source, Some(bytes_hash(ORIGINAL)))],
                }))),
            });
        },
        bind: |world, _| {
            let target = world.resource::<Target>();
            if target.away || target.reserved { return None; }
            let version = target.version;
            Some(Box::new(move |world, _| {
                let target = world.resource::<Target>();
                (!target.away).then_some(version == target.version)
            }))
        },
        prepare: |_, payload| {
            assert_eq!(payload.bytes, b"draft");
            Ok(Box::new(|world, step| {
                let mut target = world.resource_mut::<Target>();
                if target.busy {
                    target.waited = true;
                    return Ok(DraftProgress::Busy);
                }
                if step == DraftStep::Probe { return Ok(DraftProgress::Ready); }
                target.adopted = true;
                target.version = 7;
                Ok(DraftProgress::Adopted(target.version))
            }))
        },
    }]));
    world.insert_resource(Session {
        store: Some(store), job: None, owned: default(), pending: [Pending::new(record.clone())].into(),
        selected: [doc()].into(), edits: default(), next: Instant::now(), last_error: String::new(),
        exiting: false,
        #[cfg(feature = "validation")]
        adopted: Vec::new(),
    });
    let started = Instant::now();
    let until = |world: &mut World, done: fn(&World) -> bool| {
        while !done(world) {
            assert!(started.elapsed().as_secs() < 15, "草稿队列未收口");
            tick(world);
            std::thread::yield_now();
        }
    };
    tick(&mut world);
    while !world.resource::<Session>().job.as_ref().unwrap().is_finished() {
        assert!(started.elapsed().as_secs() < 15);
        std::thread::yield_now();
    }
    if hold == Hold::Busy { until(&mut world, |w| w.resource::<Target>().waited); }
    if hold == Hold::Reload { world.resource_mut::<Target>().version += 1; }
    if hold == Hold::ResumeBlocked {
        // 切走应释放大模型。回到原会话时仍有外部写占用，不能重启解码任务。
        world.resource_mut::<Target>().away = true;
        tick(&mut world);
        assert!(world.resource::<Session>().pending[0].ready.is_none());
        let mut target = world.resource_mut::<Target>();
        target.away = false;
        target.reserved = true;
        tick(&mut world);
        assert!(world.resource::<Session>().job.is_none(), "原会话回到前台仍须重新取得读取许可");
        world.resource_mut::<Target>().reserved = false;
    }
    change(&temp.source(), &record.path);
    let source = fs::read(temp.source()).unwrap();
    let saved = fs::read(&record.path).unwrap();
    if hold == Hold::Busy {
        for _ in 0..8 {
            tick(&mut world);
            assert!(world.resource::<Session>().job.is_none(), "忙碌期间不反复读盘");
        }
        world.resource_mut::<Target>().busy = false;
    }
    // 采用和首次采样处于不同帧，期间不一定有输入。
    world.resource_mut::<Session>().next = Instant::now() + std::time::Duration::from_secs(30);
    until(&mut world, |w| w.resource::<Session>().selected.is_empty());
    let state = world.resource::<Session>();
    assert_eq!(world.resource::<Target>().adopted, accept);
    assert_eq!(state.owned.contains_key(&doc()), accept);
    assert_eq!(state.last_error.is_empty(), accept);
    assert_eq!(fs::read(temp.source()).unwrap(), source);
    assert_eq!(fs::read(&record.path).unwrap(), saved);
    if !accept { return; }
    let sample = |world: &mut World| {
        world.resource_mut::<Session>().next = Instant::now();
        tick(world);
    };
    if hold == Hold::FirstInput {
        world.resource_mut::<Target>().version = 8;
    }
    sample(&mut world);
    let advance = world.resource_mut::<Session>().edits.get_mut(&doc()).map(|edit| {
        // 走真实保存任务，跳过停笔等待。若只接管未编辑就替换，旧文件号与旧回执都会失效。
        edit.last -= std::time::Duration::from_secs(3);
    });
    if advance.is_some() {
        sample(&mut world);
        until(&mut world, |w| w.resource::<Session>().job.is_none());
    }
    sample(&mut world);
    let state = world.resource::<Session>();
    let disk = temp.reopen();
    if hold == Hold::FirstInput {
        assert_eq!(disk.load(&state.owned[&doc()].0).unwrap().bytes, b"first edit");
    } else {
        assert_eq!(disk.load(&record).unwrap().bytes, b"draft");
        assert_eq!(fs::read(&record.path).unwrap(), saved);
    }
    assert!(state.edits.is_empty() && state.job.is_none() && state.last_error.is_empty());
    assert_eq!(fs::read(temp.source()).unwrap(), source);
}

#[test]
fn delayed_draft_rechecks_equal_length_source_even_with_restored_mtime() {
    for hold in [Hold::Decoded, Hold::Busy] {
        delayed_adoption(hold, change_source, false);
    }
    fn change_source(path: &Path, _: &Path) {
        use std::io::Write;
        let mut file = fs::OpenOptions::new().write(true).open(path).unwrap();
        let stamp = file.metadata().unwrap().modified().unwrap();
        file.write_all(b"\xef\xbb\xbfchange\r\n").unwrap();
        file.set_modified(stamp).unwrap();
        assert_eq!(file.metadata().unwrap().len(), ORIGINAL.len() as u64);
    }
}

#[test]
fn delayed_draft_rechecks_the_selected_file_identity() {
    delayed_adoption(Hold::Busy, |_, path| {
        let moved = path.with_extension("kept");
        fs::rename(path, &moved).unwrap();
        fs::copy(&moved, path).unwrap();
    }, false);
}

#[test]
fn delayed_draft_rechecks_the_selected_contents_after_decode() {
    delayed_adoption(Hold::Decoded, |_, path| {
        let mut bytes = fs::read(path).unwrap();
        bytes[0] ^= 1;
        fs::write(path, bytes).unwrap();
    }, false);
}

#[test]
fn delayed_draft_does_not_apply_to_a_reloaded_session() {
    delayed_adoption(Hold::Reload, |_, _| {}, false);
}

#[test]
fn delayed_draft_with_unchanged_source_and_copy_still_applies() {
    delayed_adoption(Hold::Busy, |_, _| {}, true);
}

#[test]
fn delayed_draft_saves_the_first_input_before_collection() {
    delayed_adoption(Hold::FirstInput, |_, _| {}, true);
}

#[test]
fn delayed_draft_waits_for_read_permission_when_returning_to_the_bound_document() {
    delayed_adoption(Hold::ResumeBlocked, |_, _| {}, true);
}
