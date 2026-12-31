//! 可见诊断行按结果与滚动代次换绑；旧按下/释放不得导航到新文件，静止帧不重排整份诊断。

use feathrise_editor_ui::UiInteraction;
use super::{components::*, resources::*};
use super::super::resources::CodeIterationState;
use super::super::types::CodeIterationPhase;
use crate::compiler_diagnostics::{CompilerDiagnostic, DiagnosticLevel};
use crate::viewport_mode::AutoCompileOnSave;
use bevy::{input::mouse::MouseWheel, input_focus::InputFocus, prelude::*, ui::{InteractionDisabled, RelativeCursorPosition}};
use feathrise_editor_core::{EditorSettings, editor_scroll_delta};
use feathrise_editor_scene::{standalone::OpenProjectSourceLocation,
    workbench::{WorkbenchFloatingPanels, WorkbenchHostPageState}};
use feathrise_editor_ui::{EditorButtonClick, colors as c, localization::EditorLocale};

pub(super) fn current(row: &DiagnosticRow, state: &CodeIterationState, view: &DiagnosticsOverlayState, scroll: Vec2) -> bool {
    row.revision == state.diagnostic_revision && row.window_revision == view.window_revision
        && view.scroll == scroll && row.index.is_some_and(|index| index < view.count(state))
}

pub(super) fn control(
    mut state: ResMut<CodeIterationState>, mut view: ResMut<DiagnosticsOverlayState>,
    settings: Option<Res<EditorSettings>>,
    blockers: (
        Option<Res<crate::native_project_close::NativeProjectCloseState>>,
        Option<Res<crate::native_plugins::management::PluginManagerState>>,
        Option<Res<crate::project_export::ui::ExportOverlayState>>,
        Option<Res<crate::workspace_ui::AboutState>>,
        Option<Res<WorkbenchHostPageState>>,
        Option<Res<feathrise_editor_core::EditorHostOverlay>>,
    ),
    focus: Option<Res<InputFocus>>,
    mut keys: ResMut<ButtonInput<KeyCode>>, mut wheels: MessageReader<MouseWheel>,
    panels: WorkbenchFloatingPanels, overlays: Query<(), With<DiagnosticsOverlay>>,
    closes: Query<&EditorButtonClick, With<DiagnosticsClose>>,
    rows: Query<(&DiagnosticRow, &EditorButtonClick)>,
    (mut panes, mut details): (
        Query<(&RelativeCursorPosition, &ComputedNode, &mut ScrollPosition), With<DiagnosticsPane>>,
        Query<(&RelativeCursorPosition, &ComputedNode, &mut ScrollPosition), (With<IssueScroll>, Without<DiagnosticsPane>)>,
    ),
    actions: Query<(&IssueAction, &Node, &EditorButtonClick)>,
    mut commands: Commands,
    mut open: MessageWriter<OpenProjectSourceLocation>,
) {
    let (close, plugins, export, about, host_page, host_overlay) = blockers;
    if close.is_some_and(|close| close.captures_input())
        || export.is_some_and(|export| export.captures_input())
        || plugins.is_some_and(|plugins| plugins.captures_input())
        || about.is_some_and(|about| about.captures_input())
        || host_page.is_some_and(|page| page.settings_open) {
        state.diagnostics_open = false;
    }
    let hovered = panels.hovered().is_some_and(|entity| overlays.contains(entity))
        && !host_overlay.is_some_and(|overlay| overlay.active);
    let settings = settings.as_deref();
    for wheel in wheels.read() {
        if !state.diagnostics_open || !hovered { continue; }
        for (cursor, node, mut scroll) in &mut panes {
            if cursor.cursor_over() && !node.is_empty() {
                let delta = editor_scroll_delta(settings, wheel.unit, wheel.y, ROW_HEIGHT * 3.);
                let height = node.content_box().height() * node.inverse_scale_factor();
                let maximum = (view.count(&state) as f32 * ROW_HEIGHT - height).max(0.);
                scroll.y = (scroll.y + delta).clamp(0., maximum);
            }
        }
        for (cursor, node, mut scroll) in &mut details {
            if cursor.cursor_over() && !node.is_empty() {
                scroll.y += editor_scroll_delta(settings, wheel.unit, wheel.y, ROW_HEIGHT);
            }
        }
    }
    if state.diagnostics_open {
        let escape = hovered && focus.is_none_or(|focus| focus.get().is_none())
            && keys.clear_just_pressed(KeyCode::Escape);
        if escape || closes.iter().any(EditorButtonClick::is_clicked) {
            state.diagnostics_open = false;
        } else if view.revision == Some(state.diagnostic_revision)
            && let Some((&action, _, _)) = actions.iter().find(|(_, node, click)| node.display != Display::None && click.is_clicked()) {
            if view.issues.action(action, &mut commands) { state.diagnostics_open = false; }
        } else {
            let scroll = panes.single().ok().map(|(_, _, scroll)| scroll.0).unwrap_or_default();
            for (row, click) in &rows {
                if !click.is_clicked() || !current(row, &state, &view, scroll) { continue; }
                let index = row.index.unwrap();
                let code = view.active_code(&state);
                if index >= code.len() {
                    view.issues.select(index - code.len());
                    break;
                }
                let Some(location) = code[index].location.as_ref() else {
                    view.issues.select_code(index);
                    break;
                };
                open.write(OpenProjectSourceLocation {
                    context: state.source_context,
                    project_root: state.project_root.clone(), path: location.path.clone(), line: location.line, column: location.column,
                });
                state.diagnostics_open = false;
                break;
            }
        }
    }
}

pub(super) fn present(
    mut commands: Commands, state: Res<CodeIterationState>, mut view: ResMut<DiagnosticsOverlayState>,
    locale: Option<Res<EditorLocale>>,
    auto_compile: Option<Res<AutoCompileOnSave>>,
    mut presented_locale: Local<Option<EditorLocale>>,
    mut overlays: Query<&mut Node, With<DiagnosticsOverlay>>,
    mut panes: Query<(&ComputedNode, &mut ScrollPosition), With<DiagnosticsPane>>,
    mut contents: Query<&mut Node, (With<DiagnosticsContent>, Without<DiagnosticsOverlay>, Without<DiagnosticRow>, Without<DiagnosticsEmpty>)>,
    mut rows: Query<(Entity, &mut DiagnosticRow, &mut Node, &mut EditorButtonClick, &mut UiInteraction, Has<InteractionDisabled>),
        (Without<DiagnosticsOverlay>, Without<DiagnosticsContent>, Without<DiagnosticsEmpty>)>,
    mut labels: Query<(&DiagnosticRowLabel, &mut Text, &mut TextColor), (Without<DiagnosticsStatus>, Without<DiagnosticsFooter>)>,
    mut statuses: Query<&mut Text, (With<DiagnosticsStatus>, Without<DiagnosticRowLabel>, Without<DiagnosticsFooter>)>,
    mut footers: Query<&mut Text, (With<DiagnosticsFooter>, Without<DiagnosticRowLabel>, Without<DiagnosticsStatus>)>,
    mut empties: Query<&mut Node, (With<DiagnosticsEmpty>, Without<DiagnosticsOverlay>, Without<DiagnosticsContent>, Without<DiagnosticRow>)>,
) {
    for mut overlay in &mut overlays {
        let display = if state.diagnostics_open { Display::Flex } else { Display::None };
        if overlay.display != display { overlay.display = display; }
    }
    if !state.diagnostics_open { return; }
    let locale = locale.as_deref().copied().unwrap_or_default();
    let locale_changed = *presented_locale != Some(locale);
    *presented_locale = Some(locale);
    let reset = view.revision != Some(state.diagnostic_revision);
    let count = view.count(&state);
    let mut scroll = Vec2::ZERO;
    for (node, mut position) in &mut panes {
        let height = node.content_box().height() * node.inverse_scale_factor();
        let maximum = (count as f32 * ROW_HEIGHT - height).max(0.);
        position.y = if reset { 0. } else { position.y.clamp(0., maximum) };
        scroll = position.0;
    }
    let first = (scroll.y.max(0.) / ROW_HEIGHT).floor() as usize;
    if reset || view.first != first || view.scroll != scroll {
        view.revision = Some(state.diagnostic_revision);
        view.first = first;
        view.scroll = scroll;
        view.window_revision = view.window_revision.wrapping_add(1);
    }
    for mut node in &mut contents {
        let height = px(count as f32 * ROW_HEIGHT);
        if node.height != height { node.height = height; }
    }
    for (entity, mut binding, mut node, mut click, mut interaction, disabled) in &mut rows {
        let index = first.saturating_add(binding.slot);
        let next = (index < count).then_some(index);
        let rebind = binding.index != next || binding.revision != state.diagnostic_revision
            || binding.window_revision != view.window_revision;
        if !rebind && !locale_changed { continue; }
        // 单独刷新语言时保留诊断行的点击身份和滚动位置。
        if rebind {
            binding.index = next;
            binding.revision = state.diagnostic_revision;
            binding.window_revision = view.window_revision;
            click.invalidate();
            *interaction = UiInteraction::None;
            node.display = if next.is_some() { Display::Flex } else { Display::None };
            node.top = px(index as f32 * ROW_HEIGHT);
            let can_open = next.is_some();
            if can_open == disabled {
                if can_open { commands.entity(entity).remove::<InteractionDisabled>(); }
                else { commands.entity(entity).insert(InteractionDisabled); }
            }
        }
        for (label, mut text, mut color) in &mut labels {
            if label.slot != binding.slot { continue; }
            let code = view.active_code(&state);
            let value = next.map_or_else(String::new, |index| match code.get(index) {
                Some(diagnostic) => row_text(diagnostic, label.message, locale),
                None => view.issues.caption(index - code.len(), label.message, locale),
            });
            if text.as_str() != value { **text = value; }
            color.0 = if label.message { c::TEXT_PRIMARY } else {
                match next.and_then(|index| code.get(index).map(|d| d.level)) {
                    Some(DiagnosticLevel::Error) => Color::srgb(0.92, 0.45, 0.40),
                    Some(DiagnosticLevel::Warning) => Color::srgb(0.87, 0.72, 0.39),
                    _ => c::TEXT_MUTED,
                }
            };
        }
    }
    // state.status 保留原构建失败上下文，可能含多行 stderr 和 ANSI；状态行只投影阶段，
    // 不把终端正文交给普通 Text 排版，也不另写一套终端转义解析器。
    let status = match state.phase {
        CodeIterationPhase::Watching if auto_compile.is_none_or(|settings| !settings.0) =>
            "保存后自动编译已关闭",
        CodeIterationPhase::Watching => "保存代码后自动编译",
        CodeIterationPhase::Waiting => "等待代码编译",
        CodeIterationPhase::Building => "正在后台编译代码",
        CodeIterationPhase::Failed => "代码构建或应用失败 · 完整输出见日志",
        CodeIterationPhase::Ready => "编译完成，可应用并重启预览",
        CodeIterationPhase::Applying => "正在应用新代码并重启预览",
        CodeIterationPhase::Applied => "新代码版本已应用",
        CodeIterationPhase::Stopping => "正在收口代码构建任务",
    };
    let status = locale.editor_label(status);
    for mut text in &mut statuses { if text.as_str() != status { **text = status.into(); } }
    let footer = view.issues.footer(count, locale);
    for mut text in &mut footers { if text.as_str() != footer { **text = footer.clone(); } }
    for mut node in &mut empties {
        let display = if count == 0 { Display::Flex } else { Display::None };
        if node.display != display { node.display = display; }
    }
}

pub(super) fn row_text(diagnostic: &CompilerDiagnostic, message: bool, locale: EditorLocale) -> String {
    if message {
        // 诊断保留完整有界文本供数据验证；固定行只准备首段和有限字形，完整上下文仍由原终端呈现。
        return summary(&diagnostic.message);
    }
    let code = diagnostic.code.as_deref().map_or(String::new(), |code| format!(" {code}"));
    let position = diagnostic.location.as_ref().map_or_else(|| locale.text("diagnostics.no_location").into(),
        |location| format!("{}:{}:{}", location.path.display(), location.line, location.column));
    format!("{}{code} · {position}", locale.editor_label(diagnostic.level.label()))
}

pub(super) fn summary(message: &str) -> String {
    let mut end = message.len().min(1024);
    while !message.is_char_boundary(end) { end -= 1; }
    let first = message[..end].lines().next().unwrap_or_default();
    if end == message.len() { first.to_owned() } else { format!("{first}…") }
}
