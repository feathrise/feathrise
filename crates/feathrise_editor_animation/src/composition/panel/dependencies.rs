//! 右栏按当前选区查看依赖和每一处直接引用。大表由文档工作槽生成，翻页只查一个资源和一个使用者。

use super::{view::{button, wrap}, *};
use crate::resources::{AnimationDocumentVersion, DependencyReport};
use bevy::tasks::AsyncComputeTaskPool;
use feathrise_editor_animation_model::host::{AnimationHost, AnimationProjectIdentity};
use feathrise_editor_core::retirement::AuthoringRetirement;
use feathrise_editor_ui::localization::EditorLocale;
use std::sync::atomic::{AtomicBool, Ordering};

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Action { Open, Previous, Next, PreviousUser, NextUser, Close }

#[derive(Component, Clone, Copy, Default)]
pub(super) struct Caption;

#[derive(Component, Clone, Copy, Default)]
pub(super) struct Pane;

pub(super) fn scene() -> impl Scene {
    use Action::*;
    bsn! { Pane Node { display: Display::None, width: percent(100), min_width: px(0),
        flex_shrink: 0., flex_direction: FlexDirection::Column, row_gap: px(2) }
        Children [
            Caption Text("") Pickable::IGNORE TextColor(colors::TEXT_PRIMARY)
                Node { width: percent(100), min_width: px(0) }
                TextFont { font: FontSourceTemplate::Handle(feathrise_editor_core::editor_font_template(FONT_PATH)),
                    font_size: px(metrics::FONT_CONTROL) }--
            ~{wrap()} Children [
                @button(Button::Dependency(Previous), "上一项")-- @button(Button::Dependency(Next), "下一项")--
                @button(Button::Dependency(PreviousUser), "上一使用者")-- @button(Button::Dependency(NextUser), "下一使用者")--
                @button(Button::Dependency(Close), "关闭检查") ] ] }
}

pub(super) struct Inspection {
    version: AnimationDocumentVersion,
    project: AnimationProjectIdentity,
    revision: u64,
    generation: Option<u64>,
    tab: Option<u64>,
    target: Option<u64>,
    cancel: Arc<AtomicBool>,
    report: Option<DependencyReport>,
    page: usize,
    user: usize,
}

impl Inspection {
    fn current(&self, state: &AnimationEditorState, host: &AnimationHost, preview: &AssetPreviewState,
        selection: &GlbTreeSelection, media: &AssetPreviewWorkspace) -> bool {
        host.open && !host.closing && !host.switching_scene && !host.weights_own_viewport
            && host.project_identity.as_ref() == Some(&self.project) && preview.selected_tab == self.tab
            && selection.path == state.active && selection.revision == self.revision
            && generation(state) == self.generation
            && active_target(host, preview, media, state).is_ok_and(|target| target == self.target)
            && state.active.as_ref().and_then(|path| state.sessions.get(path))
                .is_some_and(|s| self.version.matches(s) && !s.source_changed && s.pose.is_none())
    }

    fn row(&self) -> Option<&crate::data::GlbDependency> {
        let report = self.report.as_ref()?;
        let row = self.page.checked_sub(report.data.issues.len())?;
        report.data.resources.get(*report.rows.get(row)?)
    }

    fn can(&self, action: Action) -> bool {
        let Some(report) = &self.report else { return action == Action::Close; };
        match action {
            Action::Open => false,
            Action::Previous => self.page > 0,
            Action::Next => self.page + 1 < report.rows.len() + report.data.issues.len(),
            Action::PreviousUser => self.user > 0,
            Action::NextUser => self.row().is_some_and(|row| self.user + 1 < row.users.len()),
            Action::Close => true,
        }
    }

    fn caption(&self, locale: EditorLocale) -> String {
        let Some(report) = &self.report else { return locale.text("animation.deps.running").to_owned(); };
        let issues = &report.data.issues;
        let mut text = locale.format("animation.deps.summary", &[
            ("selected", report.selected.to_string()), ("included", (report.rows.len() - report.selected).to_string()),
            ("issues", issues.len().to_string()),
        ]);
        text.push_str(&format!("\n{} / {}  ", self.page + 1, report.rows.len() + issues.len()));
        if let Some(reason) = issues.get(self.page) {
            text.push_str(&locale.editor_notice(&reason.reason));
        } else if let Some(row) = self.row() {
            let label = locale.text(if row.selected { "animation.deps.selected" } else { "animation.deps.required" });
            text.push_str(&format!("{label} · {}[{}] {}", row.id.kind, row.id.index, row.name));
            if let Some(usage) = row.users.get(self.user) {
                let owner = usage.owner;
                let name = report.data.get(owner.kind, owner.index).map_or("", |r| r.name.as_str());
                text.push_str(&format!("\n{} {}/{} · {}[{}] {}\n{}", locale.text("animation.deps.user"),
                    self.user + 1, row.users.len(), owner.kind, owner.index, name, usage.field));
            } else {
                text.push('\n');
                text.push_str(locale.text(if issues.is_empty() { "animation.deps.no_user" } else { "animation.deps.unknown_users" }));
            }
        }
        text
    }
}

fn active_target(host: &AnimationHost, preview: &AssetPreviewState, media: &AssetPreviewWorkspace,
    state: &AnimationEditorState) -> Result<Option<u64>, String> {
    let path = preview.selected_path.as_deref().ok_or("请先选择 GLB 内容")?;
    if state.active.as_ref() != Some(&host.asset_root.join(path)) || preview.external_preview.is_some() {
        return Err("请选择要检查的 GLB 内容".into());
    }
    match media.animation_target(host.tab) {
        Some((id, shown)) if shown == path && preview.selected_tab.is_none_or(|tab| tab == id) => Ok(Some(id)),
        None if host.sidebar_assets_visible && preview.selected_path == host.selected_asset => Ok(None),
        _ => Err("请选择要检查的 GLB 内容".into()),
    }
}

fn generation(state: &AnimationEditorState) -> Option<u64> {
    state.model_generation.as_ref().filter(|(path, _)| Some(path) == state.active.as_ref()).map(|(_, id)| *id)
}

pub(super) fn visible(panel: &State, action: Action, selection: &GlbTreeSelection) -> bool {
    if action == Action::Open {
        return panel.inspection.is_none() && selection.path == panel.path && selection.has_items()
            && panel.path.as_ref().and_then(|p| p.extension()).is_some_and(|ext| ext.eq_ignore_ascii_case("glb"));
    }
    panel.inspection.as_ref().is_some_and(|inspection| inspection.can(action))
}

fn inspect(doc: &AnimationDocument, spans: &[ContentSpan], root: &Path, cancel: &AtomicBool) -> Result<DependencyReport, String> {
    // 稳定动画编号只在文档工作槽内转换。依赖检查与复制、另存使用同一份完整选区。
    let rows = doc.tree_rows_checked(spans, || cancel.load(Ordering::Acquire))?;
    let items = doc.resolve_content_cancellable(&rows, cancel)?;
    let data = doc.selection_dependencies_in(&items, Some(root), cancel)?;
    let mut rows: Vec<_> = data.resources.iter().enumerate().filter_map(|(i, r)| r.selected.then_some(i)).collect();
    let selected = rows.len();
    rows.extend(data.resources.iter().enumerate().filter_map(|(i, r)| (r.included && !r.selected).then_some(i)));
    Ok(DependencyReport { data, rows, selected })
}

pub(super) fn input(action: Action, panel: &mut State, state: &mut AnimationEditorState,
    selection: &GlbTreeSelection, host: &AnimationHost, preview: &AssetPreviewState, media: &AssetPreviewWorkspace,
    retirement: Option<&mut AuthoringRetirement>) -> Result<(), String> {
    if !visible(panel, action, selection) { return Ok(()); }
    if action == Action::Close {
        close(panel, retirement);
        return Ok(());
    }
    if let Some(view) = panel.inspection.as_mut() {
        match action {
            Action::Previous => { view.page -= 1; view.user = 0; }
            Action::Next => { view.page += 1; view.user = 0; }
            Action::PreviousUser => view.user -= 1,
            Action::NextUser => view.user += 1,
            _ => {}
        }
        return Ok(());
    }
    if state.busy() { return Err("请等待当前动画任务完成".into()); }
    let path = state.active.clone().ok_or("请先选择 GLB 内容")?;
    let target = active_target(host, preview, media, state)?;
    let project = host.project_identity.clone().ok_or("工程已切换")?;
    let session = state.sessions.get(&path).filter(|s| !s.source_changed && s.pose.is_none())
        .ok_or("请先处理来源更新或未插帧的临时姿势")?;
    let doc = session.document.clone();
    let spans = selection.frozen_spans(&path);
    if spans.is_empty() || selection.revision != panel.selection_revision.unwrap_or_default() {
        return Err("请选择要检查的 GLB 内容".into());
    }
    let cancel = Arc::new(AtomicBool::new(false));
    let generation = generation(state);
    let root = project.asset_root.clone();
    panel.inspection = Some(Inspection {
        version: AnimationDocumentVersion::capture(session), project, revision: selection.revision,
        generation, target, tab: preview.selected_tab, cancel: cancel.clone(), report: None, page: 0, user: 0,
    });
    panel.show_feedback = false;
    state.work = Some(Work { path, generation, task: AsyncComputeTaskPool::get().spawn(async move {
        TaskResult::Dependencies(inspect(&doc, &spans, &root, &cancel))
    }) });
    Ok(())
}

pub(super) fn close(panel: &mut State, retirement: Option<&mut AuthoringRetirement>) {
    if let Some(view) = panel.inspection.take() {
        view.cancel.store(true, Ordering::Release);
        if let Some(retirement) = retirement { retirement.push(view.report); }
    }
}

/// 任务归还前不释放文档信用。发起后换选区、重开同路径、热重载或取消时，整份结果随旧版本退役。
pub(super) fn poll(mut panel: ResMut<State>, mut state: ResMut<AnimationEditorState>,
    context: AnimationContext, preview: Res<AssetPreviewState>, selection: Res<GlbTreeSelection>,
    media: Res<AssetPreviewWorkspace>,
    keys: Option<Res<ButtonInput<KeyCode>>>, mut retirement: Option<ResMut<AuthoringRetirement>>) {
    let escape = context.cancel_requested(keys.as_deref());
    if panel.dependency_busy && !state.busy() { panel.dependency_busy = false; }
    if let Some(view) = &panel.inspection && (escape || !view.current(&state, &context.host, &preview, &selection, &media)
        || view.report.is_none() && state.ready_dependencies.is_none() && state.work.is_none()) {
        close(&mut panel, retirement.as_deref_mut());
    }
    if state.ready_dependencies.is_none() { return; }
    let Some(result) = state.ready_dependencies.take() else { return; };
    let Some(view) = panel.inspection.as_mut() else {
        if let Some(retirement) = retirement.as_deref_mut() { retirement.push(result); }
        return;
    };
    match result {
        Ok(report) => view.report = Some(report),
        Err(error) => {
            close(&mut panel, retirement.as_deref_mut());
            panel.show_feedback = true;
            state.status = error;
        }
    }
}

pub(super) fn labels(panel: Res<State>, locale: Option<Res<EditorLocale>>,
    mut panes: Query<&mut Node, With<Pane>>, mut captions: Query<&mut Text, With<Caption>>, added: Query<(), Added<Pane>>) {
    if !panel.is_changed() && !locale.as_ref().is_some_and(|l| l.is_changed())
        && added.is_empty() { return; }
    // 试播沿用原文档和选区。临时片段没有文件资源编号，返回原片段后再显示已有报告。
    let inspection = panel.inspection.as_ref().filter(|_| panel.motion.is_none());
    for mut node in &mut panes { node.display = if inspection.is_some() { Display::Flex } else { Display::None }; }
    if let Some(view) = inspection {
        let label = view.caption(locale.as_deref().copied().unwrap_or_default());
        for mut text in &mut captions {
            if text.as_str() != label { **text = label.clone(); }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{data::ContentItem, drive, editor_tests::run_until_idle};

    fn inspect_material() -> (App, crate::data::tests::TemporaryDirectory, PathBuf) {
        let (mut app, dir, path) = super::super::quality_tests::panel(ContentItem { kind: ContentKind::Material, id: 0 });
        app.world_mut().resource_mut::<AnimationHost>().project_identity =
            Some(AnimationProjectIdentity { asset_root: dir.0.clone(), context: Some(1) });
        app.add_systems(Update, poll.after(drive::drive).before(sync));
        (app, dir, path)
    }

    fn command(app: &mut App, action: Action) {
        app.world_mut().resource_scope(|world, mut state: Mut<AnimationEditorState>| {
            world.resource_scope(|world, mut panel: Mut<State>| {
                input(action, &mut panel, &mut state, world.resource(), world.resource(), world.resource(), world.resource(), None).unwrap();
            });
        });
    }

    #[test]
    fn mixed_dependencies_resolve_the_frozen_reverse_selection_in_the_worker() {
        let dir = crate::data::tests::TemporaryDirectory::new();
        let path = dir.0.join("反选.glb");
        crate::data::tests::write_directory_clip_fixture(&path, "出鞘");
        let mut doc = AnimationDocument::load(&path).unwrap();
        doc.clips.reverse();
        let doc = Arc::new(doc);
        let mut selection = GlbTreeSelection::default();
        let clip = Some(ContentItem { kind:ContentKind::Animation, id:0 });
        selection.select(path.clone(), clip, false, false, false);
        selection.all_in_document(&doc, ContentKind::Animation);
        selection.select(path.clone(), clip, true, false, false);
        selection.select(path.clone(), Some(ContentItem { kind:ContentKind::Node, id:1 }), true, false, false);
        let spans = selection.frozen_spans(&path);
        assert!(!selection.only_animations() && Arc::ptr_eq(&spans, &selection.frozen_spans(&path)));
        selection.clear();
        let panel = State { path: Some(path.clone()), shown: Some(doc.clone()), ..default() };
        let row = GlbTreeRow { path, item: clip.unwrap() };
        assert!(panel.freeze_row(&selection, &row).is_some(), "倒序目录未选中单行的拖入仍按稳定编号查找");
        let report = inspect(&doc, &spans, &dir.0, &AtomicBool::new(false)).unwrap();
        assert_eq!(report.selected, 2);
        assert!(report.data.get("nodes", 1).unwrap().selected);
        assert_eq!(report.data.get("animations", 1).unwrap().name, "出鞘");
        assert!(report.data.get("animations", 1).unwrap().selected);
        assert!(!report.data.get("animations", 0).unwrap().selected);
        assert!(inspect(&doc, &spans, &dir.0, &AtomicBool::new(true)).is_err());
    }

    #[test]
    fn reads_material_user_without_changing_document_or_history() {
        let (mut app, _dir, path) = inspect_material();
        let before = std::fs::read(&path).unwrap();
        let version = AnimationDocumentVersion::capture(app.world().resource::<AnimationEditorState>().current().unwrap());
        command(&mut app, Action::Open);
        assert!(app.world().resource::<AnimationEditorState>().busy());
        run_until_idle(&mut app);
        let view = app.world().resource::<State>().inspection.as_ref().expect("当前依赖报告");
        let caption = view.caption(EditorLocale::default());
        assert!(caption.contains("materials[0]") && caption.contains("meshes[0]") && caption.contains("/primitives/0/material"), "{caption}");
        command(&mut app, Action::Close);
        let session = app.world().resource::<AnimationEditorState>().current().unwrap();
        assert!(version.matches(session) && session.history.is_empty() && !session.dirty());
        assert_eq!(before, std::fs::read(path).unwrap());
    }

    #[test]
    fn trial_hides_the_original_files_dependencies_until_the_original_clip_returns() {
        use bevy::ecs::system::RunSystemOnce;
        let (mut app, _dir, _) = inspect_material();
        command(&mut app, Action::Open);
        run_until_idle(&mut app);
        let world = app.world_mut();
        let pane = world.spawn((Pane, Node::default())).id();
        for (motion, expected) in [
            (None, Display::Flex), (Some((true, false, false)), Display::None),
            (Some((false, true, true)), Display::None), (None, Display::Flex),
        ] {
            world.resource_mut::<State>().motion = motion;
            world.run_system_once(labels).unwrap();
            assert_eq!(world.get::<Node>(pane).unwrap().display, expected, "{motion:?}");
        }
    }

    #[test]
    fn close_escape_and_changed_bindings_discard_late_reports_and_release_the_slot() {
        for case in 0..7 {
            let (mut app, _dir, path) = inspect_material();
            command(&mut app, Action::Open);
            let token = app.world().resource::<State>().inspection.as_ref().unwrap().cancel.clone();
            match case {
                0 => command(&mut app, Action::Close),
                1 => app.world_mut().resource_mut::<ButtonInput<KeyCode>>().press(KeyCode::Escape),
                2 => app.world_mut().resource_mut::<GlbTreeSelection>().select(path, None, false, false, false),
                3 => app.world_mut().resource_mut::<AnimationHost>().project_identity.as_mut().unwrap().context = Some(2),
                4 => app.world_mut().resource_mut::<AssetPreviewState>().selected_tab = Some(100),
                5 => {
                    // 即使末次又选回同一项，前一份检查也不能认领新选区。
                    for id in [1, 0] {
                        app.world_mut().resource_mut::<GlbTreeSelection>().select(path.clone(),
                            Some(ContentItem { kind: ContentKind::Material, id }), false, false, false);
                    }
                }
                _ => {
                    let reopened = crate::resources::Session::new(AnimationDocument::load(&path).unwrap());
                    app.world_mut().resource_mut::<AnimationEditorState>().sessions.insert(path, reopened);
                }
            }
            assert!(app.world().resource::<AnimationEditorState>().busy(), "取消不得提前借出第二个任务槽");
            run_until_idle(&mut app);
            assert!(token.load(Ordering::Acquire), "case {case}");
            assert!(app.world().resource::<State>().inspection.is_none());
            let state = app.world().resource::<AnimationEditorState>();
            assert!(state.ready_dependencies.is_none() && state.current().unwrap().history.is_empty());
        }
    }
}
