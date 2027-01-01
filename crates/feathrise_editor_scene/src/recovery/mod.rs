//! 草稿与正式保存分离。只有原工作台绑定的单写工程可以启动此服务。
//! 文档适配器负责语义及版本，公共层只在后台校验、落盘，重开后须经用户选择。

mod prompt;
mod storage;
#[cfg(feature = "validation")]
pub mod validation;

use bevy::{prelude::*, tasks::{IoTaskPool, Task, futures::check_ready}};
use feathrise_editor_core::{editor_project_paths, recovery::{self, ApplyDraft, DraftAdapters, DraftCapture, DraftProgress, DraftStep, DraftTarget}};
use feathrise_editor_ui::localization::EditorLocale;
use std::{collections::{HashMap, HashSet, VecDeque}, time::{Duration, Instant}};
use storage::{Document, Record, Store};
pub use prompt::RecoveryPrompt;

type Owned = HashMap<Document, (Record, u64)>;
// 只收集轻量身份和修订。连续输入期间也留一个进度点，避免每次采样都编码整份模型。
struct Edit {
    version: u64,
    first: Instant,
    last: Instant,
}

impl Edit {
    fn due(&mut self, version: u64, now: Instant) -> bool {
        if version != self.version {
            self.version = version;
            self.last = now;
        }
        if now.duration_since(self.last) < Duration::from_secs(2)
            && now.duration_since(self.first) < Duration::from_secs(30) { return false; }
        self.first = now;
        self.last = now;
        true
    }
}

// 当前标签切走可释放模型，仍保留首次派发绑定，拒绝把旧请求转给同名的新会话。
struct Pending {
    record: Record,
    target: Option<DraftTarget>,
    ready: Option<ApplyDraft>,
}

impl Pending {
    fn new(record: Record) -> Self { Self { record, target: None, ready: None } }
}

#[derive(Resource)]
struct Session {
    store: Option<Store>,
    job: Option<Task<Work>>,
    // 只追踪本次会话实际取得所有权的记录，不能因首次加载文档为干净状态而清空旧稿。
    owned: Owned,
    pending: VecDeque<Pending>,
    selected: HashSet<Document>,
    edits: HashMap<Document, Edit>,
    next: Instant,
    last_error: String,
    exiting: bool,
    #[cfg(feature = "validation")]
    adopted: Vec<Document>,
}

enum Work {
    Open(Result<(Store, RecoveryPrompt), String>),
    Prepared(Pending, Result<ApplyDraft, String>, DraftStep),
    Discarded(Vec<String>),
    Saved(Owned, Vec<String>),
}

pub fn install(app: &mut App, id: &str, recovered: usize) {
    let Some(paths) = editor_project_paths() else { return };
    recovery::register(app, crate::authoring::recovery::adapter());
    recovery::register(app, feathrise_editor_animation_model::recovery::adapter());
    let id = id.to_owned();
    let job = IoTaskPool::get().spawn(async move {
        Work::Open(Store::open(paths, &id).and_then(|store| {
            let prompt = RecoveryPrompt::scan(&store, recovered)?;
            Ok((store, prompt))
        }))
    });
    app.insert_resource(Session {
        store: None, job: Some(job), owned: default(), pending: default(), selected: default(), edits: default(), next: Instant::now(),
        last_error: String::new(), exiting: false,
        #[cfg(feature = "validation")]
        adopted: Vec::new(),
    })
    .init_resource::<RecoveryPrompt>()
    .add_systems(Update, crate::authoring::recovery::advance)
    .add_systems(Last, (prompt::input, tick, prompt::present).chain());
    app.add_systems(Update, prompt::mount);
}

/// 原工程关闭确认才会进入这里。崩溃、故障注入、用户保留的旧稿都不能走无条件清理。
pub fn ready_to_exit(world: &mut World) -> bool {
    let Some(mut state) = world.get_resource_mut::<Session>() else { return true };
    if state.job.is_some() { return false; }
    if !state.exiting && !state.owned.is_empty() {
        state.exiting = true;
        state.flush(Vec::new(), true);
        return false;
    }
    true
}

fn tick(world: &mut World) {
    world.resource_scope(|world, mut state: Mut<Session>| {
        let mut step = DraftStep::Probe;
        if let Some(job) = &mut state.job {
            let Some(done) = check_ready(job) else { return };
            state.job = None;
            match done {
                Work::Open(Ok((store, prompt))) => {
                    state.store = Some(store);
                    world.insert_resource(prompt);
                }
                Work::Open(Err(error)) => {
                    state.warn(world, vec![error]);
                    world.resource_mut::<RecoveryPrompt>().unavailable();
                }
                Work::Prepared(mut request, result, next) => match result {
                    Ok(apply) => {
                        request.ready = Some(apply);
                        state.pending.push_front(request);
                        // 只有刚复核的队首能在本帧采用。弹窗或忙态推迟后不再沿用。
                        step = next;
                    }
                    Err(e) => {
                        state.selected.remove(&request.record.doc);
                        state.warn(world, vec![e]);
                    }
                },
                Work::Discarded(errors) => state.warn(world, errors),
                Work::Saved(owned, errors) => {
                    state.owned = owned;
                    state.warn(world, errors);
                }
            }
        }
        if state.exiting || state.store.is_none() { return; }
        let action = world.resource_mut::<RecoveryPrompt>().bypass_change_detection().take_action();
        if let Some((rows, discard)) = action {
            if discard {
                let store = state.store.clone().unwrap();
                state.job = Some(IoTaskPool::get().spawn(async move {
                    Work::Discarded(rows.iter().filter_map(|r| store.remove(r).err()).collect())
                }));
            } else {
                for record in rows {
                    state.selected.insert(record.doc.clone());
                    state.pending.push_back(Pending::new(record));
                }
            }
            return;
        }
        if world.resource::<RecoveryPrompt>().captures_input() { return; }
        state.restore_one(world, step);
        let now = Instant::now();
        if state.job.is_some() || now < state.next { return; }
        state.next = now + Duration::from_millis(500);
        let mut changes = Vec::new();
        for adapter in world.resource::<DraftAdapters>().0.clone() {
            let mut captures = Vec::new();
            (adapter.collect)(world, &mut captures);
            for capture in captures {
                let doc = Document { kind: adapter.kind.into(), key: capture.key.clone() };
                // 恢复排队时用户仍可能先编辑再切签。旧副本不接管、不删除，新修改另存。
                if capture.encode.is_some() { state.selected.remove(&doc); }
                let previous = state.owned.get(&doc);
                let changed = if capture.encode.is_none() {
                    let retire = previous.is_some();
                    state.edits.remove(&doc);
                    retire
                } else if previous.is_some_and(|(_, rev)| *rev == capture.revision) {
                    state.edits.remove(&doc);
                    false
                } else {
                    state.edits.entry(doc.clone()).or_insert(Edit {
                        version: capture.revision, first: now, last: now,
                    }).due(capture.revision, now)
                };
                if changed { changes.push((doc, capture)); }
            }
        }
        if !changes.is_empty() { state.flush(changes, false); }
    });
}

impl Session {
    // 每帧只看一个候选。未打开时只保留文件身份，后台回来时若已经切走，释放模型而保留副本。
    fn restore_one(&mut self, world: &mut World, step: DraftStep) {
        let Some(mut request) = self.pending.pop_front() else { return };
        let record = &request.record;
        let Some(&adapter) = world.resource::<DraftAdapters>().0.iter().find(|a| a.kind == record.doc.kind) else {
            self.selected.remove(&record.doc);
            self.warn(world, vec!["此版本无法恢复该文档".into()]);
            return;
        };
        let selected = self.selected.contains(&record.doc);
        let current = match &request.target {
            // 切走后只剩最初的身份。重新解码前仍须取得读取许可，不能用新绑定替换旧身份。
            Some(_) if request.ready.is_none() && (adapter.bind)(world, &record.doc.key).is_none() => None,
            Some(target) => target(world, &record.doc.key),
            None => {
                request.target = (adapter.bind)(world, &record.doc.key);
                request.target.as_ref().map(|_| true)
            }
        };
        if !selected || current != Some(true) {
            if let Some(apply) = request.ready.take() { IoTaskPool::get().spawn(async move { drop(apply); }).detach(); }
            if selected && current.is_none() {
                self.pending.push_back(request);
            } else if selected {
                self.selected.remove(&record.doc);
                let changed = world.resource::<EditorLocale>().text("recovery.session_changed").to_owned();
                self.warn(world, vec![changed]);
            }
            return;
        }
        let Some(mut apply) = request.ready.take() else {
            let store = self.store.clone().unwrap();
            self.job = Some(IoTaskPool::get().spawn(async move {
                let record = &request.record;
                let result = store.load(record).and_then(|payload| (adapter.prepare)(&record.doc.key, payload));
                // 解码可能很久，回包也未必立刻取走。首次就绪和忙态解除共用一次后台复核。
                Work::Prepared(request, result, DraftStep::Probe)
            }));
            return;
        };
        match apply(world, step) {
            Ok(DraftProgress::Busy) => {
                request.ready = Some(apply);
                self.pending.push_back(request);
                return;
            }
            Ok(DraftProgress::Ready) => {
                // 等待期间原件或副本都可能被换掉。只在恢复就绪时复用原单飞读盘，不逐帧读文件或重新解码模型。
                let store = self.store.clone().unwrap();
                self.job = Some(IoTaskPool::get().spawn(async move {
                    let checked = store.load(&request.record).map(|_| apply);
                    Work::Prepared(request, checked, DraftStep::Adopt)
                }));
                return;
            }
            Ok(DraftProgress::Adopted(revision)) => {
                self.selected.remove(&record.doc);
                #[cfg(feature = "validation")]
                self.adopted.push(record.doc.clone());
                self.owned.insert(record.doc.clone(), (request.record, revision));
                let status = world.resource::<EditorLocale>().text("recovery.applied").to_owned();
                world.write_message(crate::standalone::SavedPlayFeedback(status));
            }
            Err(error) => {
                self.selected.remove(&record.doc);
                self.warn(world, vec![error]);
            }
        }
        IoTaskPool::get().spawn(async move { drop(apply); }).detach();
    }

    fn warn(&mut self, world: &mut World, errors: Vec<String>) {
        let error = errors.join("\n");
        if !error.is_empty() && self.last_error != error {
            warn!("草稿恢复：{error}");
            let locale = *world.resource::<EditorLocale>();
            let message = locale.format("recovery.warning", &[("reason", locale.editor_notice(&error).into_owned())]);
            world.write_message(crate::standalone::SavedPlayFeedback(message));
        }
        self.last_error = error;
    }

    fn flush(&mut self, changes: Vec<(Document, DraftCapture)>, closing: bool) {
        let mut owned = std::mem::take(&mut self.owned);
        let store = self.store.clone().unwrap();
        self.job = Some(IoTaskPool::get().spawn(async move {
            let mut errors = Vec::new();
            if closing {
                for (record, _) in owned.values() {
                    if let Err(e) = store.remove(record) { errors.push(e); }
                }
                owned.clear();
            }
            for (doc, change) in changes {
                let prior = owned.get(&doc).map(|(r, _)| r);
                if let Some(encode) = change.encode {
                    match encode().and_then(|payload| store.save(doc.clone(), payload, prior)) {
                        Ok(record) => { owned.insert(doc, (record, change.revision)); }
                        Err(error) => errors.push(format!("{} · {error}", doc.key)),
                    }
                } else if let Some(record) = prior {
                    match store.remove(record) {
                        Ok(()) => { owned.remove(&doc); }
                        Err(error) => errors.push(error),
                    }
                }
            }
            Work::Saved(owned, errors)
        }));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pause_writes_the_latest_edit_and_sustained_input_still_gets_a_checkpoint() {
        let start = Instant::now();
        let mut edit = Edit { version: 1, first: start, last: start };
        let at = |millis| start + Duration::from_millis(millis);
        assert!(!edit.due(2, at(1500)));
        assert!(!edit.due(2, at(3499)));
        assert!(edit.due(2, at(3500)));
        // 不因每次按键都做整文档编码，满 30 秒才触发连续输入的兜底。
        let due = (1..=121).filter(|n| edit.due(n+2, at(3500+n*500))).collect::<Vec<_>>();
        assert_eq!(due, [60, 120]);
        assert!(edit.due(123, at(66000)));
    }
}
