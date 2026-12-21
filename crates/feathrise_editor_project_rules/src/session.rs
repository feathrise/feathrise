//! 按文档修订解析规则并采用编辑结果，过期回执不能覆盖当前表单。
use super::*;

pub(super) fn active_document(docs: &DocumentState) -> Option<&Document> {
    if !docs.rules_in_sidebar() {
        return None;
    }
    docs.rules_sidebar_document().filter(|doc| {
        !(docs.visible
            && docs.in_center()
            && docs.active.as_deref() == Some(&doc.path)
            && doc.mode == ViewMode::Edit)
    })
}

pub(super) fn active_document_mut(docs: &mut DocumentState) -> Option<&mut Document> {
    let index = active_document(docs)
        .and_then(|doc| docs.documents.iter().position(|d| d.path == doc.path))?;
    docs.documents.get_mut(index)
}

pub(super) fn active(docs: &DocumentState) -> Option<Identity> {
    active_document(docs).map(Identity::of)
}

pub(super) fn shown_document<'a>(s: &Studio, docs: &'a DocumentState) -> Option<&'a Document> {
    if !sidebar_page_matches(s, docs) || !docs.sidebar_rules.error.is_empty() {
        return None;
    }
    active_document(docs).filter(|doc| s.key.as_ref().is_some_and(|key| key.matches(doc)))
}

/// 新修订解析或重载时继续显示同一磁盘文件的完整列表，写入仍按精确修订校验。
pub(super) fn listed_document<'a>(s: &Studio, docs: &'a DocumentState) -> Option<&'a Document> {
    if !sidebar_page_matches(s, docs) || s.sheet.is_none() {
        return None;
    }
    let path = s.sheet_path.as_deref()?;
    docs.rules_sidebar_document()
        .filter(|doc| doc.disk.path == path)
}

pub(super) fn sidebar_page_matches(s: &Studio, docs: &DocumentState) -> bool {
    docs.sidebar_rules
        .page
        .as_ref()
        .is_some_and(|page| s.matches_page(page))
}
pub(super) fn start(
    s: &mut Studio,
    docs: &DocumentState,
    input: Option<Submission>,
    save: bool,
    target: Option<Selection>,
) -> Result<(), String> {
    let doc = active_document(docs).ok_or("工程规则尚未载入")?;
    let key = Identity::of(doc);
    if s.job.is_some() {
        return Err("正在处理上一笔规则编辑".into());
    }
    if input.is_some()
        && (s.key.as_ref() != Some(&key)
            || docs.is_loading(&doc.path)
            || docs.file_change_pending(&doc.path))
    {
        return Err("文件正在变更，完成后可继续编辑".into());
    }
    let source = doc.source.clone();
    let old = s.sheet.clone();
    // 行尾删除冻结被点击的行，表单和当前选中行无需参与导航。
    let sel = target.unwrap_or(s.sel);
    let pages = input.as_ref().map(|_| doc.pages.clone());
    let scene = s.scene(sel.tab).map(str::to_owned);
    let want = sel
        .item
        .and_then(|i| old.as_ref()?.id(sel.tab, scene.as_deref(), i))
        .map(str::to_owned);
    let change = input.as_ref().map(|submission| submission.change);
    let deleted = (change == Some(Change::Delete))
        .then(|| want.clone())
        .flatten();
    let want = if deleted.is_some() {
        // 删除后的分页仍以同标签的相邻记录定位，隐藏行不能把列表带回第一页。
        old.as_ref().and_then(|sheet| {
            let rows = s.rows(sheet, sel.tab);
            let i = scope::neighbor(rows, sel.item?)?;
            sheet.id(sel.tab, scene.as_deref(), i).map(str::to_owned)
        })
    } else {
        want
    };
    s.job = Some(Job {
        key,
        change,
        deleted,
        save,
        submitted: input.as_ref().map(|submission| submission.form.clone()),
        task: AsyncComputeTaskPool::get()
            .spawn(async move { worker::prepare(source, old, sel, scene, want, input, pages) }),
    });
    Ok(())
}
pub(super) fn sync(
    mut s: ResMut<Studio>,
    mut docs: ResMut<DocumentState>,
    mut focus: ResMut<InputFocus>,
    fields: Query<&bevy::text::EditableText, With<Field>>,
) {
    if s.saving() {
        persistence::poll(&mut s, &mut docs, &mut focus);
    }
    if s.job.is_some()
        && let Some(job) = s.job.as_mut()
        && let Some(result) = check_ready(&mut job.task)
    {
        let job = s.job.take().unwrap();
        let shown = active(&docs).as_ref() == Some(&job.key);
        // 切走中央页只停放视图。回执仍属于这份表单，保留提交后继续输入的字段。
        let owns_form = shown || s.key.as_ref() == Some(&job.key);
        // 已经确认的编辑即使切走仍只进入提交时的那份草稿。重载、撤销或其它写入会使旧修订失效。
        if let Some(d) = docs.documents.iter_mut().find(|d| {
            d.path == job.key.path
                && d.generation == job.key.generation
                && d.revision == job.key.revision
        }) {
            match result {
                Ok(reply) => {
                    let deletion =
                        (job.change == Some(Change::Delete)).then(|| s.retain_deletion(d));
                    if let Some((text, pages)) = reply.text {
                        if owns_form {
                            s.remember(d);
                        }
                        d.replace_content(text, pages, default());
                        if owns_form {
                            s.track_edit(d);
                        }
                    }
                    if job.save && d.dirty() {
                        let noun = reply.selection.tab.noun();
                        let id = job.submitted.as_ref().map(|f| f.id.trim()).unwrap_or("");
                        let status = if job.change == Some(Change::Delete) {
                            let original = job.deleted.as_deref().unwrap_or(id);
                            format!("已删除{noun}「{original}」")
                        } else {
                            format!("{noun}「{id}」已保存")
                        };
                        s.queue_write(d, status, deletion);
                    }
                    let revision = d.revision;
                    if owns_form {
                        s.key = Some(Identity {
                            revision,
                            ..job.key
                        });
                        s.sheet_path = Some(d.disk.path.clone());
                        let mut selection = reply.selection;
                        if selection.tab != Tab::Locations {
                            selection.list_page =
                                scope::page(selection, s.rows(&reply.sheet, selection.tab));
                        }
                        s.sheet = Some(reply.sheet);
                        s.sel = selection;
                        // 写盘准备期间作者可能已输入下一个值，只采用已确认版本为新基线。
                        let keep_fields =
                            matches!(job.change, Some(Change::RuleUp | Change::RuleDown))
                                && s.form != s.baseline;
                        let newer = (keep_fields
                            || (job.change != Some(Change::Delete)
                                && job.submitted.as_ref().is_some_and(|f| f != &s.form)))
                        .then(|| std::mem::take(&mut s.form));
                        s.notice.clear();
                        s.hydrate();
                        if let Some(newer) = newer {
                            s.form = newer;
                        }
                        if job.save && !d.dirty() {
                            if let Some((selection, edit, id)) =
                                s.files.next.take().filter(|_| s.form == s.baseline)
                            {
                                s.select(selection, edit, id.filter(|_| shown), &mut focus);
                            } else {
                                s.editing_item = s.form != s.baseline;
                                s.notice = format!("当前{}没有需要保存的修改", s.sel.tab.noun());
                            }
                        }
                    }
                }
                Err(e) => {
                    if owns_form {
                        s.files.next = None;
                        s.notice = e;
                        if job.change.is_none() {
                            s.key = Some(job.key);
                            s.sheet_path = None;
                            s.sheet = None;
                            s.hydrate();
                        }
                    }
                }
            }
        }
    }
    if let Some(key) = active(&docs)
        && s.key.as_ref() != Some(&key)
        && s.job.is_none()
    {
        if s.key
            .as_ref()
            .is_some_and(|old| old.path != key.path || old.generation != key.generation)
        {
            s.parked = default();
            s.picker = None;
            s.editing_item = false;
            s.return_to = None;
            if active_document(&docs)
                .is_some_and(|doc| s.sheet_path.as_ref() != Some(&doc.disk.path))
            {
                s.scene_scope = None;
                s.tags = default();
                s.sel.item = None;
                s.sel.list_page = 0;
            }
        }
        s.forget_stale_checkpoint(&key);
        let _ = start(&mut s, &docs, None, false, None);
    }
    if let Some(page) = docs.sidebar_rules.page.as_ref()
        && !s.matches_page(page)
        && active(&docs)
            .as_ref()
            .is_some_and(|key| s.key.as_ref() == Some(key))
        && s.job.is_none()
        && !s.saving()
        && !fields
            .iter()
            .any(|f| f.is_composing() || f.pending_paste.is_some() || !f.pending_edits.is_empty())
    {
        if focus.get().is_some_and(|id| fields.get(id).is_ok()) {
            focus.clear();
        }
        s.switch_page(page.clone(), &mut focus);
    }
    if let Some((target, index)) = &s.reveal {
        let index = *index;
        if !docs.documents.iter().any(|doc| target.matches(doc)) {
            s.reveal = None;
        } else if active(&docs).as_ref() == Some(target)
            && s.key.as_ref() == Some(target)
            && s.job.is_none()
            && s.sel.tab == Tab::Rules
            && s.scene_scope.is_none()
            && sidebar_page_matches(&s, &docs)
        {
            if s.sheet
                .as_ref()
                .is_some_and(|sheet| index < sheet.len(Tab::Rules, None))
            {
                // 时间线绑定写入工程级规则，定位时同步恢复这组行的身份和筛选。
                s.tags[Tab::Rules as usize] = TagFilter::All;
                s.parked.remove(&SidebarPage {
                    tab: Tab::Rules,
                    scene: None,
                });
                s.select(
                    Selection {
                        tab: Tab::Rules,
                        item: Some(index),
                        list_page: index / view::ROWS,
                        ..default()
                    },
                    true,
                    None,
                    &mut focus,
                );
            }
            s.reveal = None;
        }
    }
}
pub(super) fn protect_form_input(
    s: Res<Studio>,
    mut docs: ResMut<DocumentState>,
    fields: Query<Ref<bevy::text::EditableText>, With<Field>>,
) {
    if !s.is_changed() && !fields.iter().any(|field| field.is_changed()) {
        return;
    }
    let key = if s.editing_item
        && fields.iter().any(|field| {
            field.is_composing() || field.pending_paste.is_some() || !field.pending_edits.is_empty()
        }) {
        s.key.as_ref().map(|k| SourceKey {
            path: k.path.clone(),
            generation: k.generation,
        })
    } else {
        s.unsaved_source_key()
    };
    if docs.sidebar_rules.edit_pending != s.edit_pending() {
        docs.sidebar_rules.edit_pending = s.edit_pending();
    }
    if docs.rules_form_input != key {
        docs.rules_form_input = key;
    }
}
/// 演出回执可能在切页、重开或外部重载之后抵达。写入之前必须同时核对演出和规则版本。
pub(super) fn bind(
    mut requests: MessageReader<StageBoundRule>,
    mut studio: ResMut<Studio>,
    mut docs: ResMut<DocumentState>,
    mut show: MessageWriter<ShowBoundRule>,
    mut status: MessageWriter<DocumentNotice>,
) {
    for request in requests.read() {
        if cinematic::active(&docs).as_ref() != Some(&request.film) {
            continue;
        }
        if !docs
            .rules_sidebar_document()
            .is_some_and(|doc| request.target.matches(doc))
            || docs.file_change_pending(&request.target.path)
            || docs.is_loading(&request.target.path)
        {
            status.write(DocumentNotice(
                "工程规则在绑定期间已变化，请重新操作".into(),
            ));
            continue;
        }
        let Some(doc) = docs
            .documents
            .iter_mut()
            .find(|doc| request.target.matches(doc))
        else {
            continue;
        };
        if let Err(error) =
            studio.stage_bound_rule(doc, request.source.clone(), request.pages.clone())
        {
            status.write(DocumentNotice(error));
            continue;
        }
        doc.mode = ViewMode::Preview;
        studio.reveal = Some((Identity::of(doc), request.index));
        select_loaded_sidebar_project_rules_section(&mut docs, Tab::Rules);
        show.write(ShowBoundRule);
        status.write(DocumentNotice(
            "已绑定演出，点击「保存规则」写入工程".into(),
        ));
    }
}
