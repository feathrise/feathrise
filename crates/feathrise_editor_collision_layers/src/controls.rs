//! 分栏、矩阵共用同一个输入与后台采用流程。
use super::*;

pub(super) fn input(
    mut panel: ResMut<Panel>,
    mut expanded: ResMut<selector::Expanded>,
    catalog: Res<CollisionCatalog>,
    mut sources: ResMut<CollisionWork>,
    mut work: ResMut<PresetWorkspaceState>,
    mut domains: ResMut<WorkspaceDomainState>,
    mut preview: ResMut<AssetPreviewFocus>,
    mut focus: ResMut<bevy::input_focus::InputFocus>,
    opens: Query<&EditorButtonClick, (Changed<EditorButtonClick>, With<OpenCollisionSettings>)>,
    clicks: Query<(&Action, &EditorButtonClick), Changed<EditorButtonClick>>,
    mut fields: Query<(Entity, &Field, &mut EditableText)>,
) {
    if opens.iter().any(EditorButtonClick::is_clicked) {
        if !domains.is_open(TAB) {
            domains.open_tabs.push(TAB);
        }
        if work.active_tab != TAB {
            panel.return_tab = Some(work.active_tab);
        }
        work.active_tab = TAB;
        work.touch_ui();
        preview.show_workspace();
        focus.clear();
        panel.load_visible_references(&mut sources);
        panel.refresh();
    }
    let action = clicks
        .iter()
        .find_map(|(a, c)| c.is_clicked().then_some(*a));
    if matches!(action, Some(Action::Close)) {
        expanded.close_response();
        panel.name_edit = None;
        domains.open_tabs.retain(|t| *t != TAB);
        let previous = panel.return_tab.take();
        if work.active_tab == TAB {
            work.active_tab = previous
                .filter(|t| !matches!(t, PresetWorkspaceTab::Domain(..)) || domains.is_open(*t))
                .unwrap_or(PresetWorkspaceTab::Scene);
            focus.clear();
        }
        work.touch_ui();
        return;
    }
    if work.active_tab != TAB {
        return;
    }
    for (_, field, input) in &fields {
        if *field == Field::Search && input.value() != panel.search.as_str() {
            panel.search = input.value().to_string();
            panel.refresh();
        }
    }
    let Some(action) = action else {
        return;
    };
    if fields.iter().any(|(_, _, f)| f.is_composing()) {
        return;
    }
    // 保存或查询在后台时，纯视图切换仍可用，内容由原操作的回执更新。
    match action {
        Action::Layout(layout) if panel.layout != layout => {
            panel.layout = layout;
        }
        Action::DetailPage(page) if panel.layout == Layout::Details => {
            panel.detail_page = page;
        }
        _ => {}
    }
    if matches!(action, Action::Layout(_) | Action::DetailPage(_)) {
        expanded.close_response();
        panel.load_visible_references(&mut sources);
        panel.refresh();
        return;
    }
    if sources.writing() && panel.pending != Some(Pending::ReferenceRead) {
        return;
    }
    let id = panel.selected;
    match action {
        Action::Close | Action::Layout(_) | Action::DetailPage(_) => return,
        Action::Select(id) => {
            if panel.selected == id || catalog.layer(id).is_none() {
                return;
            }
            panel.cancel_reference_read(&mut sources);
            panel.selected = id;
            panel.clear_references();
            panel.name_edit = None;
            focus.clear();
            expanded.close_response();
            panel.status.clear();
            panel.load_visible_references(&mut sources);
            panel.refresh();
            return;
        }
        Action::ReferenceScope(scope) => {
            if panel.reference_scope == scope && panel.pending == Some(Pending::ReferenceRead) {
                return;
            }
            panel.reference_scope = scope;
            expanded.close_response();
            panel.scan_references(&mut sources, false);
            return;
        }
        Action::Delete => {
            panel.name_edit = None;
            focus.clear();
            expanded.close_response();
            panel.scan_references(&mut sources, true);
            return;
        }
        Action::Reload => {
            let root = workspace_asset_root();
            expanded.close_response();
            panel.cancel_reference_read(&mut sources);
            panel.clear_references();
            sources.disk_busy = true;
            panel.task = Some(
                IoTaskPool::get()
                    .spawn(async move { Ok(Outcome::Saved(CollisionCatalog::read(&root)?, id)) }),
            );
            panel.status = "正在重新读取碰撞配置…".into();
            panel.refresh();
            return;
        }
        Action::EditName(edit) => {
            for (entity, kind, mut field) in &mut fields {
                if *kind == Field::Name {
                    field.clear();
                    if edit == NameEdit::Rename
                        && let Some(layer) = catalog.layer(id)
                    {
                        field.editor.set_text(&layer.name);
                    }
                    focus.set(entity, bevy::input_focus::FocusCause::Navigated);
                }
            }
            panel.name_edit = Some(edit);
            panel.status.clear();
            expanded.close_response();
            panel.refresh();
            return;
        }
        Action::CancelName => {
            panel.name_edit = None;
            panel.status.clear();
            focus.clear();
            panel.refresh();
            return;
        }
        Action::SaveName | Action::Rule(..) => {}
    }
    let mut updated = catalog.clone();
    let result = match action {
        Action::SaveName => {
            let Some(edit) = panel.name_edit else { return };
            let Some((_, _, input)) = fields.iter().find(|(_, kind, _)| **kind == Field::Name)
            else {
                return;
            };
            let name = input.value().to_string();
            match edit {
                NameEdit::Add => updated.add(&name),
                NameEdit::Rename => updated.rename(id, &name).map(|_| id),
            }
        }
        Action::Rule(from, to, response) => {
            if (panel.layout == Layout::Details && from != id)
                || catalog.response(from, to) == response
            {
                return;
            }
            // 矩阵单元格可以编辑任意一对层，保存后仍聚焦原先的层及其引用。
            updated.set_response(from, to, response).map(|_| id)
        }
        _ => return,
    };
    match result {
        Ok(selected) => {
            panel.cancel_reference_read(&mut sources);
            let baseline = catalog.clone();
            let root = workspace_asset_root();
            sources.disk_busy = true;
            panel.task =
                Some(IoTaskPool::get().spawn(async move {
                    persistence::transact(&root, &baseline, updated, selected)
                }));
            panel.pending = matches!(action, Action::SaveName).then_some(Pending::Name);
            panel.status = "正在保存碰撞配置…".into();
        }
        Err(error) => panel.status = error,
    }
    panel.refresh();
}

pub(super) fn poll(
    mut panel: ResMut<Panel>,
    mut catalog: ResMut<CollisionCatalog>,
    mut sources: ResMut<CollisionWork>,
    workspace: Res<PresetWorkspaceState>,
    mut focus: ResMut<bevy::input_focus::InputFocus>,
) {
    if panel.reference_scope == ReferenceScope::Current
        && panel
            .references
            .as_ref()
            .is_some_and(|refs| !refs.source.matches(&sources.source))
    {
        panel.clear_references();
        if workspace.active_tab == TAB {
            panel.load_visible_references(&mut sources);
        }
        panel.refresh();
    }
    if let Some(result) = sources.scan.as_mut().and_then(|scan| scan.result.take()) {
        match result {
            Ok(()) => {
                let scan = sources.scan.take().unwrap();
                let baseline = catalog.clone();
                let root = workspace_asset_root();
                sources.disk_busy = true;
                panel.task = Some(
                    IoTaskPool::get()
                        .spawn(async move { persistence::scan_disk(&root, baseline, scan) }),
                );
            }
            Err(error) => {
                let scan = sources.scan.take();
                IoTaskPool::get().spawn(async move { drop(scan) }).detach();
                sources.deleting = None;
                if panel.pending.take() == Some(Pending::ReferenceRead) {
                    panel.reference_status = error;
                } else {
                    panel.status = error;
                }
                panel.refresh();
            }
        }
    }
    let Some(result) = panel.task.as_mut().and_then(check_ready) else {
        return;
    };
    panel.task = None;
    sources.disk_busy = false;
    let pending = panel.pending.take();
    let deletion = sources.deleting.take().is_some();
    match result {
        Ok(Outcome::Saved(table, id)) => {
            catalog.set_if_neq(table);
            let selected = if catalog.layer(id).is_some() {
                id
            } else {
                CollisionLayerId::WORLD
            };
            if panel.selected != selected {
                panel.selected = selected;
                panel.clear_references();
            }
            if pending == Some(Pending::Name) {
                panel.name_edit = None;
                focus.clear();
            }
            panel.status = if deletion {
                "已删除无引用的碰撞层"
            } else {
                "碰撞配置已同步"
            }
            .into();
            if workspace.active_tab == TAB {
                panel.load_visible_references(&mut sources);
            }
        }
        Ok(Outcome::References(result)) => {
            let count = result.rows.len();
            let stale = !result.source.matches(&sources.source);
            panel.references = Some(result);
            if deletion {
                panel.detail_page = DetailPage::References;
                panel.reference_scope = ReferenceScope::All;
                panel.status = format!("仍有 {count} 条引用，无法删除");
            } else if stale {
                panel.clear_references();
                panel.reference_status = "场景草稿已变化，请重新检查引用".into();
            } else {
                panel.reference_status.clear();
            }
        }
        Err(error) if pending == Some(Pending::ReferenceRead) => panel.reference_status = error,
        Err(error) => {
            panel.status = error;
            if workspace.active_tab == TAB {
                panel.load_visible_references(&mut sources);
            }
        }
    }
    panel.refresh();
}
