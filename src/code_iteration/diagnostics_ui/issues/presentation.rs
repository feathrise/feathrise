//! 版本更新和用户翻页才重新排版详情。文本选择、滚轮和虚拟行仍使用原诊断浮窗。
use super::*;

pub(in crate::code_iteration::diagnostics_ui) fn observe(world: &mut World) {
    world.resource_scope(|world, mut view: Mut<DiagnosticsOverlayState>| {
        let issues = &mut view.bypass_change_detection().issues;
        let mut changed = issues.save.observe(world);
        let state = world.resource::<CodeIterationState>();
        let scope = world.get_resource::<WorkbenchModel>();
        let missing = world.get_resource::<MissingAssetReport>();
        let health = world.get_resource::<GlbHealth>().filter(|h| {
            missing.is_some_and(|r| h.project.asset_root == r.root && h.project.context == r.context)
        });
        let mut retired = (None, None, None);
        if let Some(report) = missing && (report.ticket != issues.missing.ticket
            || report.status != issues.missing.status || report.context != issues.missing.context
            || report.root != issues.missing.root || !Arc::ptr_eq(&report.rows, &issues.missing.rows)) {
            retired.0 = Some(std::mem::replace(&mut issues.missing, report.clone()));
            changed = true;
        }
        let valid = health.is_some_and(GlbHealth::current);
        if valid != issues.health_valid || match (&issues.health, health) {
            (Some(old), Some(new)) => !Arc::ptr_eq(&old.files, &new.files),
            (None, None) => false,
            _ => true,
        } {
            retired.1 = std::mem::replace(&mut issues.health, health.cloned());
            issues.health_valid = valid;
            changed = true;
        }
        let same_root = scope.and_then(|model| model.project_root.as_ref()).is_none_or(|root| root == &state.project_root);
        let current = same_root && scope.map_or(0, |model| model.context) == state.source_context;
        if issues.code_detached == current {
            issues.code_detached = !current;
            changed = true;
        }
        // 等待、编译、取消和启动失败没有给出新的检查结果，不能将它们当成修复回执。
        if !same_root && !issues.code.is_empty() {
            retired.2 = Some(std::mem::take(&mut issues.code));
            changed = true;
        } else if current && (!state.diagnostics.is_empty() || matches!(state.phase, CodeIterationPhase::Ready | CodeIterationPhase::Applied))
            && !Arc::ptr_eq(&issues.code, &state.diagnostics) {
            retired.2 = Some(std::mem::replace(&mut issues.code, state.diagnostics.clone()));
            issues.generation = state.generation;
            changed = true;
        }
        if changed || view.revision.is_some_and(|old| old != state.diagnostic_revision) {
            view.issues.selected = None;
            view.issues.code_detail = None;
            view.issues.changed = true;
            view.revision = None;
            view.window_revision = view.window_revision.wrapping_add(1);
            if (retired.0.is_some() || retired.1.is_some() || retired.2.is_some())
                && let Some(mut queue) = world.get_resource_mut::<AuthoringRetirement>() { queue.push(retired); }
        }
    });
}

pub(in crate::code_iteration::diagnostics_ui) fn detail(
    state: Res<CodeIterationState>, mut view: ResMut<DiagnosticsOverlayState>,
    locale: Option<Res<EditorLocale>>, mut previous: Local<Option<EditorLocale>>,
    mut labels: Query<&mut Text, With<IssueDetail>>,
    mut panels: Query<(&mut Node, &mut ScrollPosition), (With<IssueScroll>, Without<IssueAction>)>,
    mut actions: Query<(&IssueAction, &mut EditorButtonClick, &mut Node)>,
) {
    if !state.diagnostics_open { *previous = None; return; }
    let locale = locale.as_deref().copied().unwrap_or_default();
    let issues = &mut view.issues;
    let reset = issues.changed;
    if !reset && *previous == Some(locale) { return; }
    *previous = Some(locale);
    issues.changed = false;
    let selected = issues.selected.and_then(|index| issues.group(index));
    let code = issues.code_detail.and_then(|index| state.diagnostics.get(index));
    for (mut panel, mut scroll) in &mut panels {
        panel.display = if selected.is_some() || code.is_some() { Display::Flex } else { Display::None };
        scroll.0 = Vec2::ZERO;
    }
    for mut text in &mut labels {
        text.0 = selected.as_ref().map_or_else(|| code.map_or_else(String::new, |d|
            format!("{} · #{}\n{}", state.project_root.display(), state.generation, d.message)), |g| g.text(issues.position, locale));
    }
    for (button, mut click, mut node) in &mut actions {
        let show = match button {
            IssueAction::Recheck => !issues.missing.root.as_os_str().is_empty() && issues.missing.status != Status::Checking,
            IssueAction::Previous | IssueAction::Next => selected.as_ref().is_some_and(|g| g.count() > 1),
            IssueAction::Locate => selected.as_ref().is_some_and(|g| g.can_locate(issues.position)),
            IssueAction::Health => matches!(selected, Some(Group::Health(h, file, _)) if h.active(file)),
        };
        let next = if show { Display::Flex } else { Display::None };
        if reset || node.display != next { click.invalidate(); node.display = next; }
    }
}
