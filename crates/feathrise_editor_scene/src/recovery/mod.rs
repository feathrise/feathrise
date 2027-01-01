//! 草稿与正式保存分离。只有原工作台绑定的单写工程可以启动此服务。
//! 文档适配器负责语义及版本，公共层只在后台校验、落盘，重开后须经用户选择。

mod prompt;
mod storage;
#[cfg(feature = "validation")]
pub mod validation;

use bevy::{prelude::*, tasks::{IoTaskPool, Task, futures::check_ready}};
use feathrise_editor_core::{editor_project_paths, recovery::{self, ApplyDraft, DraftAdapters, DraftCapture}};
use feathrise_editor_ui::localization::EditorLocale;
use std::{collections::{HashMap, HashSet, VecDeque}, time::{Duration, Instant}};
use storage::{Document, Record, Store};
pub use prompt::RecoveryPrompt;

type Owned = HashMap<Document, (Record, Option<u64>)>;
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

#[derive(Resource)]
struct Session {
    store: Option<Store>,
    job: Option<Task<Work>>,
    // 只追踪本次会话实际取得所有权的记录，不能因首次加载文档为干净状态而清空旧稿。
    owned: Owned,
    pending: VecDeque<(Record, Option<ApplyDraft>)>,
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
    Prepared(Record, Result<ApplyDraft, String>),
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
                Work::Prepared(record, result) => match result {
                    Ok(apply) => state.pending.push_front((record, Some(apply))),
                    Err(e) => {
                        state.selected.remove(&record.doc);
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
                    state.pending.push_back((record, None));
                }
            }
            return;
        }
        if world.resource::<RecoveryPrompt>().captures_input() { return; }
        state.restore_one(world);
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
                } else if previous.is_some_and(|(_, rev)| *rev == Some(capture.revision)) {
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
    fn restore_one(&mut self, world: &mut World) {
        let Some((record, ready)) = self.pending.pop_front() else { return };
        let Some(&adapter) = world.resource::<DraftAdapters>().0.iter().find(|a| a.kind == record.doc.kind) else {
            self.selected.remove(&record.doc);
            self.warn(world, vec!["此版本无法恢复该文档".into()]);
            return;
        };
        let selected = self.selected.contains(&record.doc);
        if !selected || !(adapter.opened)(world, &record.doc.key) {
            if selected { self.pending.push_back((record, None)); }
            if let Some(apply) = ready { IoTaskPool::get().spawn(async move { drop(apply); }).detach(); }
            return;
        }
        let Some(mut apply) = ready else {
            let store = self.store.clone().unwrap();
            self.job = Some(IoTaskPool::get().spawn(async move {
                let result = store.load(&record).and_then(|payload| (adapter.prepare)(&record.doc.key, payload));
                Work::Prepared(record, result)
            }));
            return;
        };
        let result = apply(world);
        if matches!(result, Ok(false)) {
            self.pending.push_back((record, Some(apply)));
            return;
        }
        self.selected.remove(&record.doc);
        if let Err(error) = result {
            self.warn(world, vec![error]);
        } else {
            #[cfg(feature = "validation")]
            self.adopted.push(record.doc.clone());
            self.owned.insert(record.doc.clone(), (record, None));
            let status = world.resource::<EditorLocale>().text("recovery.applied").to_owned();
            world.write_message(crate::standalone::SavedPlayFeedback(status));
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
                        Ok(record) => { owned.insert(doc, (record, Some(change.revision))); }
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
