//! 选区依赖和整份 GLB 体检共用文档工作槽、结果页与树定位。翻页只读一项和一处使用者。

use super::{view::{button, wrap}, *};
use crate::resources::{AnimationDocumentVersion, DependencyReport};
use bevy::tasks::AsyncComputeTaskPool;
use feathrise_editor_animation_model::{
    data::GlbResourceId, media::{AssetPreviewContent, AssetPreviewPhase}, request::RevealGlbResource,
};
use feathrise_editor_animation_model::host::{AnimationHost, AnimationProjectIdentity};
use feathrise_editor_core::retirement::AuthoringRetirement;
use feathrise_editor_ui::localization::EditorLocale;
use std::sync::atomic::{AtomicBool, Ordering};

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Action { Open, Health, Previous, Next, PreviousUser, NextUser, Locate, Close }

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
                @button(Button::Dependency(Close), "关闭检查") ] ] }
}

pub(super) struct Inspection {
    whole_file: bool,
    preview_failed: bool,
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
            && state.failed != state.active && state.rig_preview.is_none()
            && (self.whole_file || selection.path == state.active) && selection.revision == self.revision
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

    fn location(&self) -> Option<GlbResourceId> {
        let report = self.report.as_ref()?;
        // 坏引用定位到持有字段的对象，不能选中不存在的目标。依赖页则跟随正在查看的使用者。
        let owner = if let Some(issue) = report.data.issues.get(self.page) {
            issue.owner
        } else {
            let row = self.row()?;
            row.users.get(self.user).map_or(row.id, |usage| usage.owner)
        };
        matches!(owner.kind, "nodes" | "animations" | "meshes" | "skins" | "materials"
            | "textures" | "images" | "cameras").then_some(owner)
    }

    fn can(&self, action: Action) -> bool {
        let Some(report) = &self.report else { return action == Action::Close; };
        match action {
            Action::Open | Action::Health => false,
            Action::Locate => self.location().is_some(),
            Action::Previous => self.page > 0,
            Action::Next => self.page + 1 < report.rows.len() + report.data.issues.len(),
            Action::PreviousUser => self.user > 0,
            Action::NextUser => self.row().is_some_and(|row| self.user + 1 < row.users.len()),
            Action::Close => true,
        }
    }

    fn caption(&self, locale: EditorLocale) -> String {
        let Some(report) = &self.report else {
            return locale.text(if self.whole_file { "animation.deps.health_running" } else { "animation.deps.running" }).to_owned();
        };
        let issues = &report.data.issues;
        let mut text = if self.whole_file {
            if self.preview_failed && issues.is_empty() {
                return locale.text("animation.deps.preview_failed").to_owned();
            }
            let mut summary = locale.format("animation.deps.health_summary", &[
                ("resources", report.data.resources.len().to_string()), ("issues", issues.len().to_string()),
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
    if matches!(action, Action::Open | Action::Health) {
        return !panel.load_failed && panel.inspection.is_none() && (action == Action::Health || selection.path == panel.path && selection.has_items())
            && panel.path.as_ref().and_then(|p| p.extension()).is_some_and(|ext| ext.eq_ignore_ascii_case("glb"));
    }
    panel.inspection.as_ref().is_some_and(|inspection| inspection.can(action))
}

fn inspect(doc: &AnimationDocument, spans: Option<&[ContentSpan]>, root: &Path, cancel: &AtomicBool) -> Result<DependencyReport, String> {
    // 整份检查包含未挂接的库资源。空选区仍走原有拒绝路径，不能隐式扩展为整份检查。
    let Some(spans) = spans else {
        if cancel.load(Ordering::Acquire) { return Err("GLB 资源操作已取消".into()); }
        let check = |glb: &crate::data::GlbStructure| glb.resource_dependencies_in(Some(root), cancel);
        let data = if doc.read_only { check(doc.source_structure())? } else { doc.inspect_structure(check)? };
        // 非 GLB 输入也能被作者读取器降级为只读。没有任何可定位的问题时仍须说明降级原因。
        if doc.read_only && data.issues.is_empty() {
            return Err(doc.warnings.first().cloned().unwrap_or_else(|| "GLB 加载失败，无法检查。请重新加载文件。".into()));
        }
        return Ok(DependencyReport { data, rows: Vec::new(), selected: 0 });
    };
    let items = doc.resolve_content(spans)?;
    let data = doc.selection_dependencies_in(&items, Some(root), cancel)?;
    let mut rows: Vec<_> = data.resources.iter().enumerate().filter_map(|(i, r)| r.selected.then_some(i)).collect();
    let selected = rows.len();
    rows.extend(data.resources.iter().enumerate().filter_map(|(i, r)| (r.included && !r.selected).then_some(i)));
    Ok(DependencyReport { data, rows, selected })
}

pub(super) fn input(action: Action, panel: &mut State, state: &mut AnimationEditorState,
    selection: &GlbTreeSelection, host: &AnimationHost, preview: &AssetPreviewState, media: &AssetPreviewWorkspace,
    retirement: Option<&mut AuthoringRetirement>, commands: &mut Commands) -> Result<(), String> {
    if !visible(panel, action, selection) { return Ok(()); }
    if action == Action::Close {
        close(panel, retirement);
        return Ok(());
    }
    if let Some(view) = panel.inspection.as_mut() {
        if !view.current(state, host, preview, selection, media) { return Ok(()); }
        match action {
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
    let whole_file = action == Action::Health;
    let spans: Option<Arc<[ContentSpan]>> = (!whole_file).then(|| selection.document_spans(&path, &doc).into());
    if spans.as_ref().is_some_and(|spans| spans.is_empty()) || selection.revision != panel.selection_revision.unwrap_or_default() {
        return Err("请选择要检查的 GLB 内容".into());
    }
    let cancel = Arc::new(AtomicBool::new(false));
    let generation = generation(state);
    let root = project.asset_root.clone();
    panel.inspection = Some(Inspection {
        whole_file, preview_failed: false,
        version: AnimationDocumentVersion::capture(session), project, revision: selection.revision,
        generation, target, tab: preview.selected_tab, cancel: cancel.clone(), report: None, page: 0, user: 0,
    });
    panel.show_feedback = false;
    state.work = Some(Work { path, generation, task: AsyncComputeTaskPool::get().spawn(async move {
        TaskResult::Dependencies(inspect(&doc, spans.as_deref(), &root, &cancel))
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
    host: Res<AnimationHost>, preview: Res<AssetPreviewState>, selection: Res<GlbTreeSelection>,
    media: Res<AssetPreviewWorkspace>,
    keys: Option<Res<ButtonInput<KeyCode>>>, mut retirement: Option<ResMut<AuthoringRetirement>>) {
    let escape = keys.as_deref().is_some_and(|keys| keys.just_pressed(KeyCode::Escape));
    if panel.dependency_busy && !state.busy() { panel.dependency_busy = false; }
    if let Some(view) = &panel.inspection && (escape || !view.current(&state, &host, &preview, &selection, &media)
        || view.report.is_none() && state.ready_dependencies.is_none() && state.work.is_none()) {
        close(&mut panel, retirement.as_deref_mut());
    }
    let failed = matches!(preview.content, AssetPreviewContent::Model { phase: AssetPreviewPhase::Failed, .. });
    if panel.inspection.as_ref().is_some_and(|view| view.whole_file && view.preview_failed != failed) {
        if let Some(view) = panel.inspection.as_mut() { view.preview_failed = failed; }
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
            let whole_file = view.whole_file;
            close(&mut panel, retirement.as_deref_mut());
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
                let mut queue = bevy::ecs::world::CommandQueue::default();
                input(action, &mut panel, &mut state, world.resource(), world.resource(), world.resource(), world.resource(),
                    None, &mut Commands::new(&mut queue, world)).unwrap();
                queue.apply(world);
            });
        });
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
            assert!(view.whole_file && view.report.as_ref().unwrap().rows.is_empty());
            view.preview_failed = true;
            let locale = EditorLocale::default();
            let text = view.caption(locale);
            assert!(text.contains(locale.text("animation.deps.preview_failed")) && !text.contains(locale.text("animation.deps.no_issues")));
            assert!(!text.contains("1 / 0"));
        }
        command(&mut app, Action::Close);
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
            (None, Display::Flex), (Some(true), Display::None),
            (Some(false), Display::None), (None, Display::Flex),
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
