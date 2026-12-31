//! 选区依赖、整份 GLB 体检与清理预览共用文档工作槽、结果页与树定位。翻页只读一项和一处使用者。

use super::{view::{button, wrap}, *};
use crate::resources::{AnimationDocumentVersion, CleanupReferences, DependencyReport, HealthFile, InspectionReport};
use bevy::tasks::AsyncComputeTaskPool;
use feathrise_editor_animation_model::{
    data::GlbResourceId, media::{AssetPreviewContent, AssetPreviewPhase}, request::RevealGlbResource,
};
use feathrise_editor_animation_model::host::{AnimationHost, AnimationProjectIdentity};
use feathrise_editor_core::retirement::AuthoringRetirement;
use feathrise_editor_ui::localization::EditorLocale;
use std::sync::atomic::{AtomicBool, Ordering};

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Action { Open, Health, Cleanup, ConfirmCleanup, Previous, Next, PreviousUser, NextUser, Locate, Close }

mod cleanup;
mod health;
pub use health::{GlbHealth, GlbHealthAction};
pub(super) use health::act_on_health;
#[cfg(test)]
mod cleanup_tests;
pub(super) use cleanup::can_clean;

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
                @button(Button::Dependency(Locate), "定位")--
                @button(Button::Dependency(ConfirmCleanup), "确认清理")--
                @button(Button::Dependency(Close), "关闭检查") ] ] }
}

pub(super) struct Inspection {
    preview_failed: bool,
    version: AnimationDocumentVersion,
    project: AnimationProjectIdentity,
    revision: u64,
    generation: Option<u64>,
    tab: Option<u64>,
    target: Option<u64>,
    cancel: Arc<AtomicBool>,
    request: Action,
    applied: bool,
    report: Option<InspectionReport>,
    requires_references: bool,
    references: Option<Result<(), String>>,
    page: usize,
    user: usize,
}

impl Inspection {
    fn current(&self, state: &AnimationEditorState, host: &AnimationHost, preview: &AssetPreviewState,
        selection: &GlbTreeSelection, media: &AssetPreviewWorkspace) -> bool {
        host.open && !host.closing && !host.switching_scene && !host.weights_own_viewport
            && host.project_identity.as_ref() == Some(&self.project) && preview.selected_tab == self.tab
            && state.failed != state.active && state.rig_preview.is_none()
            && (self.request != Action::Open || selection.path == state.active)
            && selection.revision == self.revision && !self.cancel.load(Ordering::Acquire)
            && (!matches!(self.request, Action::Cleanup | Action::ConfirmCleanup) || can_clean(state, host, preview, media))
            && generation(state) == self.generation
            && active_target(host, preview, media, state).is_ok_and(|target| target == self.target)
            && state.active.as_ref().and_then(|path| state.sessions.get(path))
                .is_some_and(|s| self.version.matches(s) && !s.source_changed && s.pose.is_none())
    }

    fn row(&self) -> Option<&crate::data::GlbDependency> {
        let InspectionReport::Dependencies(report, _) = self.report.as_ref()? else { return None; };
        let row = self.page.checked_sub(report.data.issues.len())?;
        report.data.resources.get(*report.rows.get(row)?)
    }

    fn location(&self) -> Option<GlbResourceId> {
        let report = match self.report.as_ref()? {
            InspectionReport::Dependencies(report, _) => report,
            InspectionReport::Cleanup(review) => {
                // 确认前定位原行，采用后已删除的编号不能再指向新占位者。
                let row = cleanup::row(review, self.page)?;
                let mut id = row.id;
                if self.applied { id.index = row.new_index?; }
                return Some(id);
            }
        };
        // 坏引用定位到持有字段的对象，不能选中不存在的目标。依赖页则跟随正在查看的使用者。
        let owner = if let Some(issue) = report.data.issues.get(self.page) {
            issue.owner
        } else {
            let row = self.row()?;
            row.users.get(self.user).map_or(row.id, |usage| usage.owner)
        };
        health::locatable(owner).then_some(owner)
    }

    fn can(&self, action: Action) -> bool {
        if self.request == Action::ConfirmCleanup { return action == Action::Close; }
        let Some(report) = &self.report else { return action == Action::Close; };
        match action {
            Action::Open | Action::Health | Action::Cleanup => false,
            Action::Locate => self.location().is_some(),
            Action::ConfirmCleanup => !self.applied && matches!(report, InspectionReport::Cleanup(r) if r.preview.candidate.is_some())
                && self.references == Some(Ok(())),
            Action::Previous => self.page > 0,
            Action::Next => self.page + 1 < match report {
                InspectionReport::Dependencies(r, _) => r.rows.len() + r.data.issues.len(),
                InspectionReport::Cleanup(r) => r.preview.removed.len() + r.preview.renumbered.len(),
            },
            Action::PreviousUser => self.user > 0,
            Action::NextUser => self.row().is_some_and(|row| self.user + 1 < row.users.len()),
            Action::Close => true,
        }
    }

    fn caption(&self, locale: EditorLocale) -> String {
        let report = match &self.report {
            Some(InspectionReport::Dependencies(report, _)) => report,
            Some(InspectionReport::Cleanup(review)) => return cleanup::caption(self, review, locale),
            None => return locale.text(match self.request {
                Action::Cleanup => "animation.cleanup.running",
                Action::Health => "animation.deps.health_running",
                _ => "animation.deps.running",
            }).to_owned(),
        };
        let issues = &report.data.issues;
        let mut text = if self.request == Action::Health {
            if self.preview_failed && issues.is_empty() {
                return locale.text("animation.deps.preview_failed").to_owned();
            }
            let mut summary = locale.format("animation.deps.health_summary", &[
                ("resources", report.resource_count.to_string()), ("issues", issues.len().to_string()),
            ]);
            // 预览器与作者文档有不同的加载边界。保留能读到的问题，不能把加载失败显示成体检合格。
            if self.preview_failed || issues.is_empty() {
                summary.push('\n');
                summary.push_str(locale.text(if self.preview_failed {
                    "animation.deps.preview_failed"
                } else { "animation.deps.no_issues" }));
            }
            if issues.is_empty() { return summary; }
            summary
        } else {
            locale.format("animation.deps.summary", &[
                ("selected", report.selected.to_string()), ("included", (report.rows.len() - report.selected).to_string()),
                ("issues", issues.len().to_string()),
            ])
        };
        text.push_str(&format!("\n{} / {}  ", self.page + 1, report.rows.len() + issues.len()));
        if let Some(issue) = issues.get(self.page) {
            text.push_str(&locale.editor_notice(&issue.reason));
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
    if action == Action::Cleanup { return !panel.load_failed && panel.inspection.is_none() && panel.cleanable; }
    if matches!(action, Action::Open | Action::Health) {
        return !panel.load_failed && panel.inspection.is_none() && (action == Action::Health
            || selection.has_items() && panel.path.as_deref().zip(panel.shown.as_deref())
                .is_some_and(|(path, doc)| selection.matches_document(path, doc)))
            && panel.path.as_ref().and_then(|p| p.extension()).is_some_and(|ext| ext.eq_ignore_ascii_case("glb"));
    }
    panel.inspection.as_ref().is_some_and(|inspection| inspection.can(action))
}

fn inspect(doc: &AnimationDocument, spans: Option<&[ContentSpan]>, root: &Path, cancel: &AtomicBool) -> Result<DependencyReport, String> {
    // 整份检查包含未挂接的库资源。空选区仍走原有拒绝路径，不能隐式扩展为整份检查。
    let Some(spans) = spans else {
        if cancel.load(Ordering::Acquire) { return Err("GLB 资源操作已取消".into()); }
        let check = |glb: &crate::data::GlbStructure| glb.resource_dependencies_in(Some(root), cancel);
        let mut data = if doc.read_only { check(doc.source_structure())? } else { doc.inspect_structure(check)? };
        // 非 GLB 输入也能被作者读取器降级为只读。没有任何可定位的问题时仍须说明降级原因。
        if doc.read_only && data.issues.is_empty() {
            return Err(doc.warnings.first().cloned().unwrap_or_else(|| "GLB 加载失败，无法检查。请重新加载文件。".into()));
        }
        let groups = health::groups(&data, cancel)?;
        let resource_count = data.resources.len();
        data.resources = Vec::new();
        return Ok(DependencyReport { data, resource_count, groups, rows: Vec::new(), selected: 0 });
    };
    // 稳定动画编号只在文档工作槽内转换。依赖检查与复制、另存使用同一份完整选区。
    let rows = doc.tree_rows_checked(spans, || cancel.load(Ordering::Acquire))?;
    let items = doc.resolve_content_cancellable(&rows, cancel)?;
    let data = doc.selection_dependencies_in(&items, Some(root), cancel)?;
    let mut rows: Vec<_> = data.resources.iter().enumerate().filter_map(|(i, r)| r.selected.then_some(i)).collect();
    let selected = rows.len();
    rows.extend(data.resources.iter().enumerate().filter_map(|(i, r)| (r.included && !r.selected).then_some(i)));
    Ok(DependencyReport { resource_count: data.resources.len(), data, groups: Vec::new(), rows, selected })
}

pub(super) fn input(action: Action, panel: &mut State, state: &mut AnimationEditorState,
    selection: &GlbTreeSelection, host: &AnimationHost, preview: &AssetPreviewState, media: &AssetPreviewWorkspace,
    references: Option<&CleanupReferences>, retirement: Option<&mut AuthoringRetirement>, commands: &mut Commands) -> Result<(), String> {
    if !visible(panel, action, selection) { return Ok(()); }
    if action == Action::Close {
        close(panel, retirement);
        return Ok(());
    }
    if let Some(view) = panel.inspection.as_mut() {
        if !view.current(state, host, preview, selection, media) {
            return if action == Action::ConfirmCleanup { Err("清理预览已过期，请重新检查未使用资源".into()) } else { Ok(()) };
        }
        match action {
            Action::ConfirmCleanup => {
                cleanup::confirm(view, state, references)?;
                panel.show_feedback = true;
            }
            Action::Locate => {
                if let Some(owner) = view.location() {
                    commands.trigger(RevealGlbResource {
                        owner, version: view.version.clone(), tab: view.tab, target: view.target,
                        generation: view.generation, revision: view.revision,
                        cancel: Arc::downgrade(&view.cancel),
                    });
                }
            }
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
    if state.failed.as_ref() == Some(&path) { return Err("GLB 加载失败，无法检查。请重新加载文件。".into()); }
    if state.rig_preview.is_some() { return Err("请先退出外部动作预览".into()); }
    let target = active_target(host, preview, media, state)?;
    let project = host.project_identity.clone().ok_or("工程已切换")?;
    let session = state.sessions.get(&path).filter(|s| !s.source_changed && s.pose.is_none())
        .ok_or("请先处理来源更新或未插帧的临时姿势")?;
    let doc = session.document.clone();
    let source = if action == Action::Cleanup {
        if !can_clean(state, host, preview, media) { return Err("清理预览已过期，请重新检查未使用资源".into()); }
        if preview.model.as_ref().is_some_and(|m| m.target != feathrise_editor_animation_model::media::AssetPreviewModelTarget::Scene0) {
            return Err("请先返回完整模型预览，再清理未使用资源".into());
        }
        Some(preview.selected_path.clone().ok_or("请先选择 GLB 内容")?)
    } else { None };
    let spans = (action == Action::Open).then(|| selection.frozen_spans_in(&path, &doc));
    if spans.as_ref().is_some_and(|spans| spans.is_empty()) || selection.revision != panel.selection_revision.unwrap_or_default() {
        return Err("请选择要检查的 GLB 内容".into());
    }
    let cancel = Arc::new(AtomicBool::new(false));
    let generation = generation(state);
    let root = project.asset_root.clone();
    let version = AnimationDocumentVersion::capture(session);
    let health = (action == Action::Health).then(|| {
        let previous = panel.health.as_ref().filter(|old| old.project == project)
            .map(|old| old.files.clone()).unwrap_or_default();
        (previous, path.clone(), version.cursor)
    });
    panel.inspection = Some(Inspection {
        request: action, applied: false, requires_references: false, references: None, preview_failed: false,
        version, project, revision: selection.revision,
        generation, target, tab: preview.selected_tab, cancel: cancel.clone(), report: None, page: 0, user: 0,
    });
    panel.show_feedback = false;
    state.work = Some(Work { path, generation, task: AsyncComputeTaskPool::get().spawn(async move {
        TaskResult::Dependencies(if let Some(source) = source {
            cleanup::inspect(&doc, source, &root, &cancel)
        } else {
            inspect(&doc, spans.as_deref(), &root, &cancel).map(Arc::new).and_then(|report| {
                let files = if let Some((previous, path, cursor)) = health {
                    health::merge(&previous, HealthFile { path, generation, cursor, report: report.clone(), end: 0 }, &cancel)?
                } else { Arc::default() };
                Ok(InspectionReport::Dependencies(report, files))
            })
        })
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
    mut commands: Commands,
    context: AnimationContext, preview: Res<AssetPreviewState>, selection: Res<GlbTreeSelection>,
    media: Res<AssetPreviewWorkspace>,
    mut references: Option<ResMut<CleanupReferences>>,
    keys: Option<Res<ButtonInput<KeyCode>>>, mut retirement: Option<ResMut<AuthoringRetirement>>) {
    let escape = context.cancel_requested(keys.as_deref());
    if panel.dependency_busy && !state.busy() { panel.dependency_busy = false; }
    if panel.inspection.as_ref().is_some_and(|v| v.request == Action::ConfirmCleanup)
        && state.composition_ticket.is_none()
    {
        cleanup::receipt(panel.inspection.as_mut().unwrap(), &state, &selection);
        if let Some(refs) = references.as_deref_mut() { *refs = CleanupReferences::default(); }
    }
    if let Some(view) = &panel.inspection && (escape || !view.current(&state, &context.host, &preview, &selection, &media)
        || view.request == Action::ConfirmCleanup && state.composition_ticket.is_none()
        || view.report.is_none() && state.ready_dependencies.is_none() && state.work.is_none()) {
        close(&mut panel, retirement.as_deref_mut());
    }
    if references.as_ref().is_none_or(|r| r.is_changed())
        && let Some(view) = panel.inspection.as_ref().filter(|v| v.request == Action::Cleanup && !v.applied && v.requires_references)
        && let Some(InspectionReport::Cleanup(review)) = &view.report
    {
        // 即使重放或保存被拒绝、文档未换代，新请求也已取代原许可。撤下确认按钮，提示重新检查。
        let current = references.as_deref().filter(|r| r.review.as_ptr() == Arc::as_ptr(&review.impact))
            .map_or_else(|| Some(Err("场景草稿已变化，请重新检查引用".into())), |r| r.result.clone());
        if view.references != current { panel.inspection.as_mut().unwrap().references = current; }
    }
    let failed = matches!(preview.content, AssetPreviewContent::Model { phase: AssetPreviewPhase::Failed, .. });
    if panel.inspection.as_ref().is_some_and(|view| view.request == Action::Health && view.preview_failed != failed) {
        if let Some(view) = panel.inspection.as_mut() { view.preview_failed = failed; }
    }
    if state.ready_dependencies.is_none() { return; }
    let Some(result) = state.ready_dependencies.take() else { return; };
    let panel = &mut *panel;
    let Some(view) = panel.inspection.as_mut() else {
        if let Some(retirement) = retirement.as_deref_mut() { retirement.push(result); }
        return;
    };
    match result {
        Ok(report) => {
            // 只有当前整份检查的成功回执才能替换问题列表。关闭或取消只会撤回旧定位资格。
            if view.request == Action::Health && let InspectionReport::Dependencies(_, files) = &report {
                let health = GlbHealth::from_view(view, files.clone());
                if let Some(old) = panel.health.replace(health.clone())
                    && let Some(retire) = retirement.as_deref_mut() { retire.push(old); }
                commands.insert_resource(health);
            }
            if let InspectionReport::Cleanup(review) = &report && review.preview.candidate.is_some() {
                view.references = None;
                if let Some(references) = references.as_deref_mut() {
                    view.requires_references = true;
                    *references = CleanupReferences { review: Arc::downgrade(&review.impact), result: None };
                } else {
                    // 纯动画编辑器未挂载场景宿主，没有跨场景摆放。
                    view.references = Some(Ok(()));
                }
            }
            view.report = Some(report);
        }
        Err(error) => {
            let whole_file = view.request == Action::Health;
            close(panel, retirement.as_deref_mut());
            panel.show_feedback = true;
            state.status = if whole_file { format!("整份 GLB 检查未完成。{error}") } else { error };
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

    pub(super) fn inspect_material() -> (App, crate::data::tests::TemporaryDirectory, PathBuf) {
        let (mut app, dir, path) = super::super::quality_tests::panel(ContentItem { kind: ContentKind::Material, id: 0 });
        app.world_mut().resource_mut::<AnimationHost>().project_identity =
            Some(AnimationProjectIdentity { asset_root: dir.0.clone(), context: Some(1) });
        app.add_systems(Update, poll.after(drive::drive).before(sync));
        app.update(); // 先由面板绑定新工程，下一帧才接收该工程的首个选区。
        (app, dir, path)
    }

    pub(super) fn command(app: &mut App, action: Action) {
        app.world_mut().resource_scope(|world, mut state: Mut<AnimationEditorState>| {
            world.resource_scope(|world, mut panel: Mut<State>| {
                let mut queue = bevy::ecs::world::CommandQueue::default();
                input(action, &mut panel, &mut state, world.resource(), world.resource(), world.resource(), world.resource(),
                    world.get_resource(), None, &mut Commands::new(&mut queue, world)).unwrap();
                queue.apply(world);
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
        let report = inspect(&doc, Some(&spans), &dir.0, &AtomicBool::new(false)).unwrap();
        assert_eq!(report.selected, 2);
        assert!(report.data.get("nodes", 1).unwrap().selected);
        assert_eq!(report.data.get("animations", 1).unwrap().name, "出鞘");
        assert!(report.data.get("animations", 1).unwrap().selected);
        assert!(!report.data.get("animations", 0).unwrap().selected);
        assert!(inspect(&doc, Some(&spans), &dir.0, &AtomicBool::new(true)).is_err());
    }

    #[test]
    fn paste_while_busy_and_ime_escape_keep_the_current_health_check() {
        use bevy::ecs::system::RunSystemOnce;
        let (mut app, _dir, _) = inspect_material();
        command(&mut app, Action::Health);
        let world = app.world_mut();
        world.insert_resource(feathrise_editor_core::EditorTextInputGuard { block_shortcuts: true });
        world.resource_mut::<ButtonInput<KeyCode>>().press(KeyCode::Escape);
        world.spawn((Button::PasteObjects, EditorButtonClick::triggered()));
        // 在驱动系统取回结果前检查忙碌提示，避免依赖后台计算的耗时。
        world.run_system_once(super::super::input).unwrap();
        assert!(world.resource::<State>().dependency_busy);
        run_until_idle(&mut app);
        let panel = app.world().resource::<State>();
        assert!(!panel.dependency_busy);
        assert!(panel.inspection.as_ref().is_some_and(|v| v.request == Action::Health && v.report.is_some()));
        assert!(app.world().resource::<AnimationEditorState>().current().unwrap().history.is_empty());
    }

    #[test]
    fn health_includes_unselected_broken_material_and_missing_image_in_read_only_file() {
        let (_app, dir, _) = inspect_material();
        let path = dir.0.join("health.glb");
        let mut glb = bevy::gltf::gltf::Glb::from_slice(include_bytes!(
            "../../../tests/fixtures/animation_preview/skinned_animated_rig.glb")).unwrap();
        let mut json: serde_json::Value = serde_json::from_slice(&glb.json).unwrap();
        json["materials"].as_array_mut().unwrap().extend([
            serde_json::json!({"name":"FixtureMaterial","normalTexture":{"index":99}}),
            serde_json::json!({"name":"FixtureMaterial","extensions":{"VENDOR_health_probe":{}}}),
        ]);
        json["images"] = serde_json::json!([{"uri":"missing-health.png"}]);
        glb.json = serde_json::to_vec(&json).unwrap().into();
        let original = glb.to_vec().unwrap();
        std::fs::write(&path, &original).unwrap();
        let doc = AnimationDocument::load(&path).unwrap();
        assert!(doc.read_only);
        let cancel = AtomicBool::new(false);
        let selected = [ContentSpan { kind: ContentKind::Material, first: 0, last: 0 }];
        let part = inspect(&doc, Some(&selected), &dir.0, &cancel).unwrap();
        // 选区外的未知扩展可能另存使用者。两种模式都必须保留这条提示。
        assert!(part.data.issues.iter().any(|issue| issue.reason.contains("VENDOR_health_probe")));
        assert!(!part.data.issues.iter().any(|issue| issue.reason.contains("textures[99]") || issue.reason.contains("missing-health.png")));
        let all = inspect(&doc, None, &dir.0, &cancel).unwrap();
        assert!(all.rows.is_empty() && all.selected == 0);
        for (kind, index, field) in [("materials", 1, "/normalTexture/index"), ("materials", 2, "VENDOR_health_probe"),
            ("images", 0, "/uri missing-health.png")] {
            assert!(all.data.issues.iter().any(|issue| issue.owner == GlbResourceId { kind, index }
                && issue.reason.contains(field)), "{:?}", all.data.issues);
        }
        assert!(inspect(&doc, Some(&[]), &dir.0, &cancel).is_err());
        cancel.store(true, Ordering::Release);
        assert!(inspect(&doc, None, &dir.0, &cancel).is_err());
        assert_eq!(original, std::fs::read(path).unwrap());
    }

    #[test]
    fn health_at_file_root_has_no_synthetic_result_or_history_on_failure() {
        let (mut app, dir, path) = inspect_material();
        app.world_mut().resource_mut::<GlbTreeSelection>().select(path.clone(), None, false, false, false);
        app.update();
        let version = AnimationDocumentVersion::capture(app.world().resource::<AnimationEditorState>().current().unwrap());
        command(&mut app, Action::Health);
        run_until_idle(&mut app);
        {
            let mut panel = app.world_mut().resource_mut::<State>();
            let view = panel.inspection.as_mut().unwrap();
            assert!(view.request == Action::Health && matches!(&view.report, Some(InspectionReport::Dependencies(r, _)) if r.rows.is_empty()));
            view.preview_failed = true;
            let locale = EditorLocale::default();
            let text = view.caption(locale);
            assert!(text.contains(locale.text("animation.deps.preview_failed")) && !text.contains(locale.text("animation.deps.no_issues")));
            assert!(!text.contains("1 / 0"));
        }
        let projected = app.world().resource::<GlbHealth>().clone();
        assert!(projected.current());
        let current = projected.files.last().unwrap();
        assert_eq!(current.path, path);
        let view = app.world().resource::<State>().inspection.as_ref().unwrap();
        assert!(matches!(&view.report, Some(InspectionReport::Dependencies(r, _)) if Arc::ptr_eq(r, &current.report)));
        command(&mut app, Action::Close);
        assert!(!projected.current(), "关闭原检查必须撤销问题面板的旧定位资格");
        let session = app.world().resource::<AnimationEditorState>().current().unwrap();
        assert!(version.matches(session) && session.history.is_empty() && !session.dirty());
        let invalid = dir.0.join("invalid.glb");
        std::fs::write(&invalid, b"glTF").unwrap();
        assert!(AnimationDocument::load(&invalid).is_err());
        std::fs::write(&invalid, br#"{"asset":{"version":"2.0"}}"#).unwrap();
        let fallback = AnimationDocument::load(&invalid).unwrap();
        assert!(inspect(&fallback, None, &dir.0, &AtomicBool::new(false)).is_err());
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
        assert_eq!(view.location(), Some(GlbResourceId { kind: "meshes", index: 0 }));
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
        bindings_discard_late_reports(Action::Open);
        bindings_discard_late_reports(Action::Health);
    }

    fn bindings_discard_late_reports(action: Action) {
        for case in 0..7 {
            let (mut app, _dir, path) = inspect_material();
            command(&mut app, action);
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
