//! 只读订阅 F1 原作者的文件批次。工程清单会被新请求替换，不能在帧尾才从最后一份清单猜测回执。
use super::*;
use bevy::ecs::message::MessageCursor;
use feathrise_editor_domain_api::project_save::{
    ProjectSaveReport, SaveDocument, SaveFile, SaveFilesObserved, SaveKind, SaveOperation, SaveOwner,
    SaveScope, SaveState,
};
use feathrise_editor_project_save::{ProjectSaveProgress, project_save_failed_request, project_save_progress};
use std::{collections::{HashMap, VecDeque}, path::PathBuf};

type Cause = (u64, Arc<str>);
type Target = (PathBuf, PathBuf);
const ROWS: usize = super::super::resources::ROW_POOL;

#[derive(Default)]
pub(super) struct Failures {
    project: Option<Failure>,
    // 关联由队列按原派发请求给出。文件复查通过后仍记住已折叠的汇总，避免下一帧复活。
    project_request: Option<u64>,
    covered: bool,
    retrying: bool,
    last_report_revision: Option<u64>,
    cursor: MessageCursor<SaveFilesObserved>,
    incoming: VecDeque<SaveFilesObserved>,
    next: usize,
    rows: Vec<(Cause, Vec<Failure>)>,
    by_cause: HashMap<u64, HashMap<Arc<str>, usize>>,
    // 路径只缩小查找范围。原会话、文档、操作全部相同才更新，成功后仍记住水位。
    by_path: HashMap<Target, Vec<Latest>>,
}

struct Latest {
    document: SaveDocument,
    operation: SaveOperation,
    order: (u64, u64),
    // 重载后再保存旧替换批次会收到旧代的拒绝，不能挤掉当前代仍待修复的行。
    // 只为未解决的问题保留原作者，同路径反复保存成功仍共用一个水位。
    rows: HashMap<Owner, (Cause, usize)>,
}

#[derive(Clone, PartialEq, Eq)]
struct Owner(SaveOwner);

impl Default for Owner {
    fn default() -> Self { Self(SaveOwner::Project) }
}

impl std::hash::Hash for Owner {
    fn hash<H: std::hash::Hasher>(&self, state: &mut H) {
        // 沿用 SaveOwner 的相等语义。键保留 Weak，旧会话释放后地址也不会被新会话复用。
        match &self.0 {
            SaveOwner::Project => state.write_u8(0),
            SaveOwner::Generation(id) => state.write_u64(*id),
            SaveOwner::Session(id) => state.write_usize(id.as_ptr() as usize),
        }
    }
}

#[derive(Default, PartialEq, Eq)]
pub(super) struct Failure {
    pub heading: &'static str,
    pub source: String,
    pub detail: String,
    pub stale: bool,
    target: Target,
    slot: usize,
    owner: Owner,
    reason: &'static str,
    delete: bool,
}

impl Failure {
    pub(super) fn text(&self, title: &str, locale: EditorLocale) -> String {
        let mut text = format!("{title} · {} · {}\n{}\n", locale.text(self.heading),
            locale.text("issues.save_retry"), self.source);
        if self.delete {
            text.push_str(locale.text("save.list.delete"));
            text.push(' ');
        }
        if !self.reason.is_empty() && self.detail != self.reason {
            text.push_str(&locale.editor_label(self.reason));
            text.push_str(" · ");
        }
        text.push_str(&locale.editor_notice(&self.detail));
        text
    }
}

/// 只核对已由队列关联的原请求。先来汇总和先来文件都按原作者的完整原因匹配。
fn summary_matches<'a>(summary: &str, find: impl Fn(&str) -> Option<&'a Failure>) -> bool {
    if find(summary).is_some() { return true; }
    let Some((author, body)) = summary.split_once('：') else { return false; };
    // 只查原文和原轮询器明确包裹的一份完整原因。正文中任意多个冒号都不会触发后缀查找。
    if matches!(author, "动画" | "文件文档（含隐藏草稿）") {
        let animation = author == "动画";
        let entry = if animation { Some(body) } else { body.strip_prefix("部分文档未完成保存或采用：") };
        let Some((path, reason)) = entry.and_then(|s| s.split_once('：')) else { return false; };
        let Some(key) = find(reason).and_then(|row| row.target.1.to_str()) else { return false; };
        return path == if animation { key } else { feathrise_editor_documents_model::session::source::display_path(key) };
    }
    queue_reason(author, body).and_then(find).is_some()
}

fn queue_reason<'a>(author: &str, body: &'a str) -> Option<&'a str> {
    let (id, status) = match author {
        "工程设置" => return Some(body),
        "后台场景" => body.split_once('：')?,
        "全局环境/天体配置" => ("", body),
        _ => {
            let (label, status) = body.split_once("]：")?;
            (label.rsplit_once(" [")?.1, status)
        }
    };
    if author != "全局环境/天体配置" && (id.is_empty() || id.contains('：')) { return None; }
    let (step, reason) = status.split_once('：')?;
    if !matches!(author, "场景" | "后台场景" | "全局环境/天体配置") {
        return matches!((author, step),
            ("地表预设", "地表保存未完成" | "地表正式目录采用失败")
            | ("植被预设", "植被保存未完成" | "植被目录采用失败")
            | ("水体预设", "水体保存未完成" | "水体目录采用失败")
            | ("建筑预设", "建筑保存未完成" | "建筑目录采用失败")).then_some(reason);
    }
    // 交接失败另有重试提示，必须核对场景身份和完整外层，正文内的分号、冒号原样保留。
    match step {
        "场景正式水域/摆放采用失败" => reason.strip_suffix("；草稿保留，可重新保存"),
        "原场景保存没有成功回执，修改保留" => Some(reason),
        "原场景保存未完成全部修改" => {
            let Some((prefix, error)) = reason.strip_prefix("场景").and_then(|s| s.split_once("交接失败："))
                else { return Some(reason); };
            match prefix.strip_prefix(id)? {
                "保存后正式水域" | "保存后正式摆放" | "保存后正式水域与摆放" =>
                    error.strip_suffix("；已进入不可关闭、可重试保存的安全状态"),
                _ => None,
            }
        }
        _ => None,
    }
}

fn expired(owner: &SaveOwner) -> bool {
    matches!(owner, SaveOwner::Session(id) if id.strong_count() == 0)
}

impl Failures {
    pub(super) fn len(&self) -> usize { self.rows.len() + usize::from(self.project.is_some() && !self.covered) }

    pub(super) fn get(&self, index: usize) -> Option<&[Failure]> {
        if index == self.rows.len() && !self.covered { self.project.as_ref().map(std::slice::from_ref) }
        else { Some(self.rows.get(index)?.1.as_slice()) }
    }

    pub(super) fn observe(&mut self, world: &mut World) -> bool {
        // 一次读走原消息持有的 Arc。即便下一帧发生别的保存，尚未显示的尾行仍会处理。
        if let Some(events) = world.get_resource::<Messages<SaveFilesObserved>>() {
            self.incoming.extend(self.cursor.read(events).cloned());
        }
        let mut changed = self.project_progress(world);
        for _ in 0..ROWS {
            let Some(batch) = self.incoming.pop_front() else { break; };
            if let Some(file) = batch.files.get(self.next) {
                changed |= self.apply((batch.request, batch.observation), file);
                self.next += 1;
            }
            if self.next < batch.files.len() {
                self.incoming.push_front(batch);
            } else {
                self.next = 0;
                if batch.files.len() > ROWS && let Some(mut retired) = world.get_resource_mut::<AuthoringRetirement>() {
                    retired.push(batch.files);
                }
            }
        }
        changed
    }

    fn project_progress(&mut self, world: &World) -> bool {
        // 关闭前的即时拒绝可能没有进入工程队列，也就没有文件级回执。
        let close = world.get_resource::<crate::native_project_close::NativeProjectCloseState>()
            .and_then(|state| state.save_error());
        let root = world.get_resource::<CodeIterationState>().map(|s| s.project_root.as_path());
        // 空队列、仅重验上次采用都能在两轮 Update 之间完成。须有新的工程清单，不凭旧成功清错。
        if let Some(report) = world.get_resource::<ProjectSaveReport>() {
            let before = self.last_report_revision.replace(report.revision());
            self.retrying |= report.scope() == SaveScope::Project && !report.in_queue()
                && (report.is_empty() || self.project_request.is_some())
                && before.is_some_and(|revision| revision != report.revision());
        }
        self.update_project(close, project_save_progress(world), project_save_failed_request(world), root)
    }

    fn update_project(&mut self, close: Option<&str>, progress: ProjectSaveProgress,
        request: Option<u64>, root: Option<&std::path::Path>) -> bool {
        let succeeded = self.retrying && matches!(progress, ProjectSaveProgress::Succeeded);
        self.retrying = matches!(progress, ProjectSaveProgress::Running { .. });
        // 关闭提示也会镜像原队列错误。独立预检拒绝没有原作者请求，不能借另一份成功或失败回执。
        let queue = match &progress {
            ProjectSaveProgress::Failed { detail } => Some(detail.as_str()),
            _ => None,
        };
        if let Some(detail) = close.or(queue) {
            let linked = request.filter(|_| queue == Some(detail));
            // 取消复验会交还同一份失败回执。原文件已单独修复时，不能按空的原因索引重新展开旧汇总。
            if self.project_request == linked && let Some(row) = self.project.as_mut().filter(|row| row.detail == detail) {
                return std::mem::take(&mut row.stale) && !self.covered;
            }
            self.project_request = linked;
            self.covered = linked.and_then(|id| self.by_cause.get(&id))
                .is_some_and(|causes| summary_matches(detail, |reason| self.rows[*causes.get(reason)?].1.first()));
            self.project = Some(Failure { heading: "project.save.failed",
                source: root.map(|path| path.display().to_string()).unwrap_or_default(),
                detail: detail.to_owned(), ..default() });
            return true;
        }
        if succeeded {
            self.project_request = None;
            self.covered = false;
            return self.project.take().is_some();
        }
        if let Some(row) = self.project.as_mut() && !row.stale {
            row.stale = true;
            return !self.covered;
        }
        false
    }

    fn apply(&mut self, order: (u64, u64), file: &SaveFile) -> bool {
        use SaveState::*;
        let doc = &file.document;
        if file.state == Planned { return false; }
        // 同一目标的旧会话只保留确有问题的原文。反复重开成功不会无限堆积 Weak 或历史行。
        let target = (file.path.clone(), doc.key.clone());
        let keys = self.by_path.entry(target.clone()).or_default();
        let slot = keys.iter().position(|row| row.operation == file.operation && row.document.kind == doc.kind)
            .unwrap_or_else(|| {
                keys.push(Latest { document: doc.clone(), operation: file.operation, order: (0, 0), rows: default() });
                keys.len() - 1
            });
        let latest = &mut keys[slot];
        // 同一票据只核对该次请求，撤销后历史游标可以变小。不同作者的局部票据不可比较。
        if order <= latest.order || order.0 == latest.order.0 && &latest.document != doc { return false; }
        let owner = Owner(doc.owner.clone());
        latest.order = order;
        latest.document = doc.clone();
        let dead = expired(&doc.owner);
        // 文本未改动仅表示草稿干净。GLB 与设置的未改动才有原作者读盘复核。
        let verified = file.detail.is_none() && matches!(doc.kind, SaveKind::Animation | SaveKind::Settings);
        let heading = match file.state {
            Written | Unchanged if !dead && (file.state == Written || verified) => {
                let Some(old) = latest.rows.remove(&owner) else { return false; };
                self.remove(old);
                return true;
            }
            Failed => "save.list.failed",
            Conflict => "save.list.conflict",
            Uncertain => "save.list.uncertain",
            Skipped if file.detail.is_some() => "save.list.skipped",
            PendingAdoption if file.detail.is_some() => "save.list.not_adopted",
            Unchanged if file.detail.is_some() => "save.list.unchanged",
            // 未执行、正常等待采用、仅草稿干净及回滚都不清错，也不另造失败。
            _ => return false,
        };
        let next = Failure {
            target: target.clone(), slot, owner: owner.clone(), heading, reason: file.reason, delete: file.operation == SaveOperation::Delete,
            source: format!("{} · {} · r{} #{}", file.path.display(), doc.key.display(), doc.revision, doc.ticket),
            detail: file.detail.clone().unwrap_or_else(|| file.reason.to_owned()),
            // 原写入只证明该次修订。所有未解决回执都需在原作者复核，不能假定仍指向活草稿。
            stale: true,
        };
        // 只合并同请求且同一实际原因的文件。清单跳过和图标冲突仍能分别查看原文。
        let cause = (order.0, Arc::<str>::from(next.detail.as_str()));
        // 失败可能落在下一页，或后面紧跟同文件的新成功。处理到该行时马上确认原始关联。
        if !self.covered && self.project_request == Some(order.0)
            && self.project.as_ref().is_some_and(|summary|
                summary_matches(&summary.detail, |reason| (reason == next.detail.as_str()).then_some(&next)))
        {
            self.covered = true;
        }
        if let Some((old, position)) = latest.rows.remove(&owner) {
            if cause == old {
                latest.rows.insert(owner, (old, position));
                let row = &mut self.rows[self.by_cause[&cause.0][&cause.1]].1[position];
                if *row == next { return false; }
                *row = next;
                return true;
            }
            self.remove((old, position));
        }
        let index = *self.by_cause.entry(cause.0).or_default().entry(cause.1.clone()).or_insert_with(|| {
            self.rows.push((cause.clone(), Vec::new()));
            self.rows.len() - 1
        });
        let group = &mut self.rows[index].1;
        self.by_path.get_mut(&target).unwrap()[slot].rows.insert(owner, (cause, group.len()));
        group.push(next);
        true
    }

    fn remove(&mut self, (cause, position): (Cause, usize)) {
        // 两级都只更新交换来的一个下标，大批次逐项重试不在主帧重新排列所有位置。
        let causes = self.by_cause.get_mut(&cause.0).unwrap();
        let index = causes[&cause.1];
        let group = &mut self.rows[index].1;
        group.swap_remove(position);
        if let Some(moved) = group.get(position) {
            let latest = &mut self.by_path.get_mut(&moved.target).unwrap()[moved.slot];
            latest.rows.get_mut(&moved.owner).unwrap().1 = position;
        }
        if group.is_empty() {
            causes.remove(&cause.1);
            if causes.is_empty() { self.by_cause.remove(&cause.0); }
            self.rows.swap_remove(index);
            if let Some((moved, _)) = self.rows.get(index) { self.by_cause.get_mut(&moved.0).unwrap().insert(moved.1.clone(), index); }
        }
    }
}

#[test]
fn only_a_new_queue_retry_can_withdraw_a_project_error() {
    use ProjectSaveProgress::*;
    let mut view = Failures::default();
    let root = std::path::Path::new("sample");
    assert!(view.update_project(Some("关闭预检拒绝"), Succeeded, None, Some(root)));
    assert!(view.update_project(None, Succeeded, None, Some(root)));
    assert_eq!(view.get(0).unwrap()[0].detail, "关闭预检拒绝");
    let running = || Running { current: "scene".into() };
    view.update_project(None, running(), None, Some(root));
    view.update_project(None, Idle, None, Some(root));
    assert!(!view.update_project(None, Succeeded, None, Some(root)));
    assert!(view.update_project(None, Failed { detail: "场景恢复失败".into() }, None, Some(root)));
    assert!(view.update_project(None, running(), None, Some(root)));
    assert!(view.update_project(None, Succeeded, None, Some(root)));
    assert_eq!(view.len(), 0);
}

#[cfg(test)]
mod tests {
    use super::*;
    use feathrise_editor_domain_api::project_save::SaveWatch;

    fn file(ticket: u64, revision: u64, state: SaveState) -> SaveFile {
        let doc = SaveDocument { kind: SaveKind::Scene, key: "east".into(),
            owner: SaveOwner::Generation(8), revision, ticket };
        let mut row = SaveFile::planned(doc, "east/scene.glb".into(), "场景摆放");
        row.state = state;
        row
    }

    #[test]
    fn same_frame_and_next_request_do_not_lose_failed_tail() {
        use SaveState::*;
        let mut world = World::new();
        world.init_resource::<Messages<SaveFilesObserved>>();
        let mut report = ProjectSaveReport::default();
        let (mut a, mut b) = (SaveWatch::default(), SaveWatch::default());
        let mut many = (0..ROWS).map(|i| {
            let mut item = file(1, 10, Written);
            item.path = format!("east/{i}").into();
            item
        }).collect::<Vec<_>>();
        many.push(file(1, 10, Failed));
        let mut other = file(10, 10, Written);
        other.path = "west/scene.glb".into();
        world.write_message(report.observe(&mut a, SaveScope::Current, &many.into()).unwrap());
        world.write_message(report.observe(&mut b, SaveScope::Current, &Arc::from([other])).unwrap());
        assert_eq!(report.len(), 1);
        let mut view = Failures::default();
        assert!(!view.observe(&mut world));
        assert_eq!(view.incoming.len(), 2);
        world.resource_mut::<Messages<SaveFilesObserved>>().clear();
        let mut replacement = file(2, 10, Unchanged);
        replacement.document.key = "other".into();
        world.write_message(report.observe(&mut a, SaveScope::Current, &Arc::from([replacement])).unwrap());
        assert!(view.observe(&mut world));
        assert_eq!(view.len(), 1);
        assert_eq!(view.get(0).unwrap()[0].target.0, PathBuf::from("east/scene.glb"));
    }

    #[test]
    fn a_late_success_from_the_first_author_cannot_hide_the_second_authors_conflict() {
        let mut report = ProjectSaveReport::default();
        let (mut linked, mut independent) = (SaveWatch::default(), SaveWatch::default());
        let mut world = World::new();
        world.init_resource::<Messages<SaveFilesObserved>>();
        let mut view = Failures::default();
        let mut publish = |watch: &mut SaveWatch, ticket, state| {
            let mut row = file(ticket, 1, state);
            row.document.kind = SaveKind::Global;
            row.document.owner = SaveOwner::Project;
            let event = report.observe(watch, SaveScope::Current, &Arc::from([row])).unwrap();
            world.write_message(event);
            view.observe(&mut world)
        };
        assert!(!publish(&mut linked, 7, SaveState::PendingAdoption));
        assert!(publish(&mut independent, 1, SaveState::Conflict));
        assert!(!publish(&mut linked, 7, SaveState::Written));
        assert_eq!(view.get(0).unwrap()[0].heading, "save.list.conflict");
    }

    #[test]
    fn request_order_outlives_local_tickets_and_undo_cursors() {
        use SaveState::*;
        let mut view = Failures::default();
        let global = |ticket, revision, state| {
            let mut row = file(ticket, revision, state);
            row.document.owner = SaveOwner::Project;
            row.document.kind = SaveKind::Global;
            row.document.key = "world".into();
            row.path = "environment.json".into();
            row
        };
        assert!(view.apply((1, 1), &global(7, 12, Failed)));
        assert!(!view.apply((1, 2), &global(7, 11, Written)));
        assert!(!view.apply((1, 3), &global(8, 12, Written)));
        assert!(!view.apply((4, 4), &global(1, 11, PendingAdoption)));
        assert!(view.get(0).unwrap()[0].stale);
        assert_eq!(view.get(0).unwrap()[0].heading, "save.list.failed");
        assert!(!view.apply((1, 5), &global(7, 12, Written)));
        assert!(view.apply((4, 6), &global(1, 11, Written)));
        assert!(!view.apply((1, 7), &global(7, 12, Failed)));
        assert!(view.rows.is_empty());
    }

    #[test]
    fn cancellation_and_rollback_are_not_failures_but_rejection_and_uncertainty_are_visible() {
        use SaveState::*;
        let mut view = Failures::default();
        for (i, state) in [Skipped, PendingAdoption, Running, RolledBack].into_iter().enumerate() {
            assert!(!view.apply((1, i as u64 + 1), &file(0, 0, state)));
        }
        let mut rejection = file(0, 0, Skipped);
        rejection.detail = Some("预检拒绝".into());
        assert!(view.apply((5, 5), &rejection));
        assert_eq!(view.get(0).unwrap()[0].detail, "预检拒绝");
        let mut pending = file(1, 1, PendingAdoption);
        pending.detail = Some("目录已写入，等待交接".into());
        assert!(view.apply((6, 6), &pending));
        assert_eq!(view.get(0).unwrap()[0].heading, "save.list.not_adopted");
        pending.detail = Some("重新加载失败".into());
        assert!(view.apply((6, 7), &pending));
        assert_eq!(view.get(0).unwrap()[0].detail, "重新加载失败");
        assert!(view.apply((6, 8), &file(1, 1, Uncertain)));
        assert_eq!(view.get(0).unwrap()[0].heading, "save.list.uncertain");
        assert!(view.get(0).unwrap()[0].stale);
        assert!(!view.apply((5, 9), &file(0, 0, Written)));
        assert!(view.apply((10, 10), &file(2, 1, Written)));
        assert!(view.rows.is_empty());
    }

    #[test]
    fn a_clean_draft_is_not_a_disk_recheck_and_icon_preview_errors_survive() {
        use SaveState::*;
        for kind in [SaveKind::Text, SaveKind::Animation, SaveKind::Settings] {
            let mut view = Failures::default();
            let mut row = file(1, 2, Conflict);
            row.document.kind = kind;
            assert!(view.apply((1, 1), &row));
            row.state = Unchanged;
            row.document.ticket += 1;
            if kind == SaveKind::Settings {
                row.detail = Some("图标预览失败".into());
                assert!(view.apply((2, 2), &row));
                assert_eq!(view.get(0).unwrap()[0].detail, "图标预览失败");
                assert_eq!(view.get(0).unwrap()[0].heading, "save.list.unchanged");
                row.detail = None;
            }
            assert_eq!(view.apply((3, 3), &row), kind != SaveKind::Text);
            assert_eq!(view.len(), usize::from(kind == SaveKind::Text));
        }
    }

    #[test]
    fn only_the_complete_scene_handoff_reason_covers_a_linked_retry_hint_in_either_order() {
        let reason = "摆放接管失败：缺少 UV0；请检查来源";
        let mut row = file(7, 9, SaveState::PendingAdoption);
        row.detail = Some(reason.into());
        let current = "场景：东院 [east]：原场景保存未完成全部修改：场景";
        let retry = "；已进入不可关闭、可重试保存的安全状态";
        let parked = "后台场景：east：场景正式水域/摆放采用失败：";
        for (detail, count) in [
            (format!("{current}east保存后正式水域交接失败：{reason}{retry}"), 1),
            (format!("{current}east保存后正式摆放交接失败：{reason}{retry}"), 1),
            (format!("{current}east保存后正式水域与摆放交接失败：{reason}{retry}"), 1),
            (format!("{parked}{reason}；草稿保留，可重新保存"), 1),
            (format!("{current}west保存后正式摆放交接失败：{reason}{retry}"), 2),
            (format!("{current}east保存后正式摆放交接失败：{reason}{retry}；另一项失败：{reason}"), 2),
            (format!("{parked}另一项错误：{reason}；草稿保留，可重新保存"), 2),
            (format!("{parked}{reason}；还有另一项错误"), 2),
        ] {
            for late in [false, true] {
                let mut view = Failures::default();
                if !late { view.apply((1, 2), &row); }
                let failure = ProjectSaveProgress::Failed { detail: detail.clone() };
                view.update_project(None, failure, Some(1), None);
                if late { view.apply((1, 2), &row); }
                assert_eq!(view.len(), count);
                assert_eq!(view.get(0).unwrap()[0].detail, reason);
                if count == 2 { assert_eq!(view.get(1).unwrap()[0].detail, detail); }
            }
        }
    }

    #[test]
    fn icon_conflict_and_skipped_descriptor_share_a_cause_without_sharing_success() {
        use SaveState::*;
        let mut view = Failures::default();
        let mut descriptor = file(1, 1, Skipped);
        descriptor.document.kind = SaveKind::Settings;
        descriptor.detail = Some("图标文件已被替换".into());
        descriptor.path = "project.json".into();
        let mut icon = descriptor.clone();
        icon.path = "icon.png".into();
        icon.state = Conflict;
        let mut other = icon.clone();
        other.path = "other.png".into();
        assert!(view.apply((1, 1), &descriptor));
        assert!(view.apply((1, 1), &icon));
        assert!(view.apply((2, 2), &other));
        assert_eq!(view.len(), 2);
        let group = view.get(0).unwrap();
        assert_eq!(group.len(), 2);
        assert_eq!(group[0].heading, "save.list.skipped");
        assert_eq!(group[1].heading, "save.list.conflict");
        for (i, mut row) in [descriptor, icon, other].into_iter().enumerate() {
            row.state = Written;
            row.detail = None;
            assert!(view.apply((3, 3), &row));
            assert_eq!(view.len(), 2 - i);
        }
    }

    #[test]
    fn saving_an_old_replacement_batch_does_not_orphan_the_reloaded_text_error() {
        use SaveState::*;
        let mut view = Failures::default();
        let mut report = ProjectSaveReport::default();
        let mut watch = SaveWatch::default();
        let mut world = World::new();
        world.init_resource::<Messages<SaveFilesObserved>>();
        let mut publish = |view: &mut Failures, generation, ticket, state, detail: &str| {
            let mut row = file(ticket, 1, state);
            row.document.kind = SaveKind::Text;
            row.document.key = "a.txt".into();
            row.path = "assets/a.txt".into();
            row.reason = "文本文档";
            row.document.owner = SaveOwner::Generation(generation);
            row.detail = Some(detail.into());
            let scope = if state == Skipped { SaveScope::Documents } else { SaveScope::Current };
            let event = report.observe(&mut watch, scope, &Arc::from([row])).unwrap();
            world.write_message(event);
            view.observe(&mut world)
        };
        assert!(publish(&mut view, 2, 1, Conflict, "当前文件已改变"));
        // “保存本批”携带重载前的原键；作者如实拒绝，未写新文件。
        assert!(publish(&mut view, 1, 2, Skipped, "本批文档已重载或离开会话"));
        assert_eq!(view.len(), 2);
        assert!(publish(&mut view, 2, 3, Written, "已保存完整文档"));
        assert_eq!(view.len(), 1);
        assert_eq!(view.get(0).unwrap()[0].detail, "本批文档已重载或离开会话");
        // 再点一次旧批次只更新那条拒绝，不能重复积累同一代次的问题。
        assert!(publish(&mut view, 1, 4, Skipped, "本批文档已重载或离开会话"));
        assert_eq!(view.len(), 1);
    }

    #[test]
    fn many_reopened_successes_share_one_watermark() {
        let mut view = Failures::default();
        for i in 1..=10_000 {
            let mut row = file(1, 1, SaveState::Written);
            row.document.owner = SaveOwner::Generation(i);
            assert!(!view.apply((i, i), &row));
        }
        assert_eq!(view.by_path.values().next().unwrap().len(), 1);
        assert!(view.by_path.values().next().unwrap()[0].rows.is_empty());
        assert_eq!(view.len(), 0);
    }

    #[test]
    fn session_reopened_at_same_path_cannot_clear_old_or_new_error() {
        use SaveState::*;
        let mut view = Failures::default();
        let (a, b) = (Arc::new(()), Arc::new(()));
        let mut old = file(1, 1, Conflict);
        old.document.owner = SaveOwner::Session(Arc::downgrade(&a));
        assert!(view.apply((1, 1), &old));
        let mut new = old.clone();
        new.document.owner = SaveOwner::Session(Arc::downgrade(&b));
        drop(a);
        assert!(!view.observe(&mut World::new()));
        assert!(view.get(0).unwrap()[0].stale);
        assert!(view.apply((2, 2), &new));
        old.state = Written;
        assert!(!view.apply((1, 3), &old));
        assert_eq!(view.len(), 2);
        let mut delete = new.clone();
        delete.operation = SaveOperation::Delete;
        delete.state = Written;
        assert!(!view.apply((4, 4), &delete));
        new.state = Written;
        assert!(view.apply((5, 5), &new));
        assert_eq!(view.len(), 1);
        assert!(view.get(0).unwrap()[0].stale);
    }
}

// 沿用宿主地表草稿与原工程队列，核对文件回执和工程错误最终在问题面板呈现几组。
#[cfg(test)]
mod queue_tests {
    use super::*;
    use feathrise_editor_core::preset_catalog::CatalogFailure;
    use feathrise_editor_domain_api::project_save::{ProjectSaveSources, types::SaveTarget};
    use feathrise_editor_project_save::{ProjectSavePlugin, cancel_project_save, request_save_all};
    use feathrise_editor_scene::standalone::{ProjectCloseSaveAdapters, install_project_save_sources};
    use feathrise_editor_surface_model::SurfacePresetEditorState as Surface;

    const CAUSE: &str = "派生纹理已被替换";

    fn dispatch(surface: fn(&mut World, u64) -> Result<(), String>) -> App {
        let mut app = App::new();
        install_project_save_sources(&mut app);
        app.add_plugins(ProjectSavePlugin)
            .insert_resource(crate::native_authoring_validation::dirty_surface_fixture())
            .insert_resource(ProjectCloseSaveAdapters { surface });
        request_save_all(app.world_mut()).unwrap();
        app.update();
        app
    }

    // 仅在原作者单槽提供受控输入，不触碰磁盘。工程身份关联、轮询和最终状态由 Last 原系统产生。
    fn begin(world: &mut World, tab: u64) -> Result<(), String> {
        let plan = (world.resource::<ProjectSaveSources>().planned)(world, &SaveTarget::Surface(tab));
        let file = &plan[0];
        world.resource_mut::<Surface>().catalog_save.begin(
            "surface", tab, file.document.revision, file.path.clone(),
        );
        Ok(())
    }

    #[test]
    fn linked_tail_replaces_summary_and_a_manual_retry_cannot_resurrect_it() {
        let mut app = dispatch(begin);
        let mut cursor = app.world().resource::<Messages<SaveFilesObserved>>().get_cursor();
        let tab = app.world().resource::<Surface>().tabs[0].id;
        let mut derived = (1..ROWS).map(|i| (format!("{i}.ktx2").into(), SaveState::RolledBack))
            .collect::<Vec<_>>();
        derived.push(("east.ktx2".into(), SaveState::Conflict));
        derived.push(("south.ktx2".into(), SaveState::Failed));
        {
            let mut surface = app.world_mut().resource_mut::<Surface>();
            surface.status = surface.catalog_save.failed(CatalogFailure {
                state: SaveState::Skipped, detail: CAUSE.into(), derived,
            });
        }
        app.update();
        let original = cursor.read(app.world().resource::<Messages<SaveFilesObserved>>()).next().unwrap().clone();
        assert_eq!(project_save_failed_request(app.world()), Some(original.request));
        let mut view = Failures::default();
        assert!(view.observe(app.world_mut()));
        assert_eq!(view.len(), 1);
        assert_eq!(view.get(0).unwrap()[0].heading, "project.save.failed");

        // 原消息已过保留期。首帧只读完跳过和回滚，末尾两个同因位置仍须一起替换汇总。
        app.update();
        app.update();
        assert!(app.world().resource::<Messages<SaveFilesObserved>>().is_empty());
        assert!(view.observe(app.world_mut()));
        assert_eq!(view.len(), 1);
        let group = view.get(0).unwrap();
        assert_eq!(group.len(), 2);
        for path in ["east.ktx2", "south.ktx2"] {
            assert!(group.iter().any(|row| row.target.0.ends_with(path) && row.detail == CAUSE));
        }
        assert!(!view.observe(app.world_mut()));

        // 单独重试文件成功时，原工程队列仍停在失败。下一帧及原消息重送都不能使其重现。
        begin(app.world_mut(), tab).unwrap();
        app.world_mut().resource_mut::<Surface>().catalog_save.published(
            vec!["east.ktx2".into(), "south.ktx2".into()],
        );
        app.update();
        assert_eq!(project_save_failed_request(app.world()), Some(original.request));
        assert!(view.observe(app.world_mut()));
        assert_eq!(view.len(), 0);
        let request = original.request;
        app.world_mut().write_message(original);
        assert!(!view.observe(app.world_mut()));
        assert_eq!(view.len(), 0);

        // 原队列复验前取消，F1 仍保留旧失败阻止退出。已通过独立文件重试的行不能因此复活。
        revert_label(&mut app);
        request_save_all(app.world_mut()).unwrap();
        view.observe(app.world_mut());
        cancel_project_save(app.world_mut());
        assert_eq!(project_save_failed_request(app.world()), Some(request));
        assert!(!view.observe(app.world_mut()));
        assert_eq!(view.len(), 0);
    }

    #[test]
    fn queue_prefixes_keep_the_full_cause_and_only_lookup_two_keys() {
        let row = Failure { target: ("assets/a.glb".into(), "a.glb".into()), ..default() };
        let reason = "导出：失败；请检查".repeat(512);
        for (prefix, expected) in [
            ("工程设置：", true), ("动画：a.glb：", true), ("动画：b.glb：", false),
            ("文件文档（含隐藏草稿）：部分文档未完成保存或采用：a.glb：", true),
            ("文件文档（含隐藏草稿）：部分文档未完成保存或采用：b.glb：", false),
            ("场景：东院 [east]：原场景保存没有成功回执，修改保留：", true),
            ("全局环境/天体配置：原场景保存没有成功回执，修改保留：", true),
            ("地表预设：草 [g]：地表正式目录采用失败：", true),
            ("植被预设：竹 [b]：植被保存未完成：", true),
            ("水体预设：海 [s]：水体目录采用失败：", true),
            ("建筑预设：塔 [t]：建筑保存未完成：", true),
            ("地表预设：草 [g]：地表保存未完成：另一个错误与", false),
            ("地表预设：草 [g]：地表保存未完成：另一个错误：", false),
            ("地表预设：草 [g]：建筑保存未完成：", false),
            ("自定义作者：任意说明：", false),
        ] {
            let calls = std::cell::Cell::new(0);
            let matched = summary_matches(&format!("{prefix}{reason}"), |key| {
                calls.set(calls.get() + 1);
                (key == reason.as_str()).then_some(&row)
            });
            assert_eq!(matched, expected, "{prefix}");
            assert!(calls.get() <= 2);
        }
    }

    #[test]
    fn matching_request_alone_never_masks_a_different_queue_error() {
        for written in [false, true] {
            let mut app = dispatch(begin);
            {
                let mut surface = app.world_mut().resource_mut::<Surface>();
                if written {
                    let tab = surface.tabs[0].id;
                    surface.catalog_save.published(Vec::new());
                    surface.catalog_save.adoption(Some(tab), true, None);
                } else {
                    surface.catalog_save.failed(CAUSE.into());
                }
                // 地表轮询还会包装“地表保存未完成”。原因内部的冒号不能再次解包。
                surface.status = format!("另一个错误：{CAUSE}");
            }
            app.update();
            let request = project_save_failed_request(app.world()).unwrap();
            if !written {
                // 先处理原文件，后见工程汇总。下方 observe 再走通常的汇总先到顺序。
                let mut early = Failures::default();
                let messages = app.world().resource::<Messages<SaveFilesObserved>>();
                let mut cursor = messages.get_cursor();
                let event = cursor.read(messages).filter(|e| e.request == request).last().unwrap();
                assert!(early.apply((request, event.observation), &event.files[0]));
                assert!(early.observe(app.world_mut()));
                assert_eq!(early.len(), 2);
                assert_eq!(early.get(0).unwrap()[0].detail, CAUSE);
                assert!(early.get(1).unwrap()[0].detail.ends_with(&format!("另一个错误：{CAUSE}")));
            }
            let mut view = Failures::default();
            assert!(view.observe(app.world_mut()));
            assert_eq!(view.len(), if written { 1 } else { 2 });
            assert!((0..view.len()).any(|i| view.get(i).unwrap()[0].heading == "project.save.failed"));
            if written {
                // 另一次原作者保存即使逐字复述旧失败，也不能替换已关联到上一请求的汇总。
                let detail = view.get(0).unwrap()[0].detail.clone();
                let tab = app.world().resource::<Surface>().tabs[0].id;
                begin(app.world_mut(), tab).unwrap();
                app.world_mut().resource_mut::<Surface>().catalog_save.failed(detail.clone().into());
                app.update();
                assert_eq!(project_save_failed_request(app.world()), Some(request));
                assert!(view.observe(app.world_mut()));
                assert_eq!(view.len(), 2);
                assert!((0..2).all(|i| view.get(i).unwrap()[0].detail == detail));

                // 重验原队列只复用第一笔回执，未发新写入。两次读取之间完成也只能撤下工程汇总。
                revert_label(&mut app);
                request_save_all(app.world_mut()).unwrap();
                app.update();
                assert_eq!(project_save_progress(app.world()), ProjectSaveProgress::Succeeded);
                assert!(!app.world().resource::<ProjectSaveReport>().is_empty());
                assert!(view.observe(app.world_mut()));
                assert_eq!(view.len(), 1);
                assert_eq!(view.get(0).unwrap()[0].heading, "save.list.failed");
            }
        }
    }

    fn revert_label(app: &mut App) {
        let mut surface = app.world_mut().resource_mut::<Surface>();
        let draft = &mut surface.tabs[0].draft;
        draft.descriptor.label.clone_from(&draft.baseline.label);
    }

    #[test]
    fn stale_success_cannot_clear_a_close_rejection_but_a_fresh_empty_retry_can() {
        let mut app = App::new();
        install_project_save_sources(&mut app);
        app.add_plugins(ProjectSavePlugin);
        request_save_all(app.world_mut()).unwrap();
        app.update();
        let mut view = Failures::default();
        assert!(!view.observe(app.world_mut()));
        let success = project_save_progress(app.world());
        assert_eq!(success, ProjectSaveProgress::Succeeded);
        assert!(view.update_project(Some("预检拒绝"), success, None, None));
        view.observe(app.world_mut());
        assert_eq!(view.len(), 1);
        request_save_all(app.world_mut()).unwrap();
        // 与宿主同样只在 Update 查看一次，下一帧已经越过 Running。
        app.update();
        assert!(view.observe(app.world_mut()));
        assert_eq!(view.len(), 0);
    }

    #[test]
    fn unlinked_rejection_survives_identical_file_error_until_queue_retry() {
        // 未装地表运行目录，原作者在提交前拒绝。另一笔文件失败即使全文相同也没有关联。
        let mut app = dispatch(feathrise_editor_surface::request_project_save);
        let ProjectSaveProgress::Failed { detail } = project_save_progress(app.world()) else {
            panic!("未加载目录时须在派发前拒绝");
        };
        assert_eq!(project_save_failed_request(app.world()), None);
        let tab = app.world().resource::<Surface>().tabs[0].id;
        begin(app.world_mut(), tab).unwrap();
        app.world_mut().resource_mut::<Surface>().catalog_save.failed(detail.clone().into());
        app.update();
        let mut view = Failures::default();
        assert!(view.observe(app.world_mut()));
        assert_eq!(view.len(), 2);
        assert!((0..2).all(|i| view.get(i).unwrap()[0].detail == detail));

        // 撤回夹具唯一的名称修改，队列重新核对无待写项后成功，不能顺便撤下独立文件错误。
        revert_label(&mut app);
        request_save_all(app.world_mut()).unwrap();
        view.observe(app.world_mut());
        app.update();
        assert_eq!(project_save_progress(app.world()), ProjectSaveProgress::Succeeded);
        assert!(view.observe(app.world_mut()));
        assert_eq!(view.len(), 1);
        assert_eq!(view.get(0).unwrap()[0].heading, "save.list.failed");
    }
}
