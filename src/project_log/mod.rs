//! 工程构建/游戏实际stdout、stderr的只读终端；输出采集与浮窗生命周期彼此独立。

mod components;
mod display;
mod fonts;
mod resources;
mod scrollbar_feedback;
mod reading;
mod scene;
mod search;
mod search_paint;
mod stream;
mod systems;
mod types;
mod wrapping;
mod views;
#[cfg(test)]
mod tests;
#[cfg(test)]
mod stream_tests;
#[cfg(test)]
mod reading_tests;
#[cfg(test)]
mod ui_tests;
#[cfg(test)]
pub(crate) mod gpu_tests;

pub(crate) use resources::{ProjectLogChannel, ProjectLogState};
pub(crate) use stream::{LogDecoder, LogReader, ProjectLogSink};
pub(crate) use types::{LogSource, LogTaskKind};

/// 显式验收只观察本次生产日志与实际排版，不注入输出或制造成功状态。
#[cfg(feature = "validation")]
pub(crate) fn export_validation_probe(world: &mut bevy::prelude::World) -> serde_json::Value {
    use bevy::prelude::*;
    fn bounds<M: Component>(world: &mut World) -> Option<Rect> {
        world.query_filtered::<(&ComputedNode, &UiGlobalTransform), With<M>>().single(world).ok()
            .map(|(node, transform)| Rect::from_center_size(transform.translation, node.size()))
    }
    let state = world.resource::<ProjectLogState>();
    let text: Vec<_> = state.lines.iter().rev().take(12).map(|line| line.text.clone()).collect();
    let output = state.task_filter == Some(LogTaskKind::Export) && state.lines.iter()
        .any(|line| line.task.kind == LogTaskKind::Export && matches!(line.source, LogSource::Stdout | LogSource::Stderr));
    let sizes: Vec<_> = world.query_filtered::<&bevy::prelude::ComputedNode, bevy::prelude::With<components::LogScroll>>()
        .iter(world).map(|node| node.size().to_array()).collect();
    let host = bounds::<crate::project_export::components::ExportLogHost>(world);
    let panel = bounds::<components::LogPanel>(world);
    let pane = bounds::<components::LogScroll>(world);
    let display = bounds::<components::LogDisplay>(world);
    let content = world.query_filtered::<&ChildOf, With<crate::project_export::components::ExportLogHost>>()
        .single(world).ok().map(ChildOf::parent).and_then(|parent|
            world.get::<ComputedNode>(parent).zip(world.get::<UiGlobalTransform>(parent))
                .map(|(node, transform)| Rect::from_center_size(transform.translation, node.size())));
    let fits = host.zip(panel).is_some_and(|(host, panel)|
        panel.min.cmpge(host.min - Vec2::splat(1.1)).all() && panel.max.cmple(host.max + Vec2::splat(1.1)).all());
    let glyphs = world.query_filtered::<&bevy::text::TextLayoutInfo, With<components::LogDisplay>>()
        .single(world).ok().is_some_and(|layout| !layout.glyphs.is_empty());
    // 收到输出不代表看得见；同时核对终端容器与字形所在正文没有被表单裁到屏幕之外。
    let visible = display.zip(pane).zip(host).zip(content).is_some_and(|(((display, pane), host), content)|
        display.intersect(pane).intersect(host).intersect(content).size().min_element() > 2.) && glyphs;
    serde_json::json!({"has_build_output":output,"last_lines":text,"scroll_sizes":sizes,
        "panel_fits_host":fits,"visible_text":visible})
}

/// 跨模块回归只拿发送端，邮箱及内部事件类型仍封装在工程日志模块内。
#[cfg(test)]
pub(crate) fn fixture_channel(project: &str) -> ProjectLogChannel { ProjectLogChannel::new(project).0 }

/// 跨模块回放真实工具字节时保留正式有界收件端；不伪造日志或绕过生产发送预算。
#[cfg(test)]
pub(crate) fn fixture_log_probe(project: &str) -> (ProjectLogSink, FixtureLogProbe) {
    let (channel, inbox) = ProjectLogChannel::new(project);
    let sink = channel.begin();
    (sink, FixtureLogProbe { channel, inbox })
}

#[cfg(test)]
pub(crate) struct FixtureLogProbe {
    channel: ProjectLogChannel,
    inbox: resources::ProjectLogInbox,
}

#[cfg(test)]
pub(crate) struct FixtureLogEvent {
    pub kind: &'static str,
    pub text: String,
    pub source: LogSource,
    pub sequence: u64,
    pub task: u64,
    pub target: LogTaskKind,
}

#[cfg(test)]
impl FixtureLogProbe {
    pub(crate) fn channel(&self) -> ProjectLogChannel { self.channel.clone() }

    pub(crate) fn drain(&self) -> Vec<FixtureLogEvent> {
        self.inbox.0.try_iter().map(|event| FixtureLogEvent {
            kind: match event.kind { types::LogEventKind::Line => "line", types::LogEventKind::Tail => "tail" },
            text: event.text, source: event.source, sequence: event.sequence,
            task: event.task.number, target: event.task.kind,
        }).collect()
    }

    pub(crate) fn dropped(&self) -> u64 { self.channel.dropped.load(std::sync::atomic::Ordering::Acquire) }
}

use bevy::prelude::*;
use feathrise_editor_core::EditorSettings;
use feathrise_editor_ui::localization::{EditorLocale, EditorSystemLocale};

#[derive(SystemSet, Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub(crate) struct ProjectLogInput;

pub(crate) struct ProjectLogPlugin {
    project_id: String,
    project_name: String,
}

impl ProjectLogPlugin {
    pub(crate) fn new(project: &crate::project::Project) -> Self {
        Self { project_id: project.id.clone(), project_name: project.name.clone() }
    }
}

impl Plugin for ProjectLogPlugin {
    fn build(&self, app: &mut App) {
        let (channel, inbox) = ProjectLogChannel::new(&self.project_id);
        let world = app.world();
        channel.set_locale(log_locale(world.get_resource::<EditorSettings>(), world.get_resource::<EditorSystemLocale>()));
        let state = ProjectLogState::new(&channel, &self.project_name);
        app.insert_resource(views::LogViews::new(&channel));
        app.insert_resource(channel).insert_resource(state).insert_non_send(inbox)
            .init_resource::<search::LogSearch>()
            .add_systems(PreUpdate, sync_log_locale)
            .add_systems(Update, scene::mount.before(systems::present))
            .add_systems(Update, views::route.after(scene::mount).before(systems::collect))
            .add_systems(Update, reading::readonly.before(bevy::text::apply_text_edits).before(systems::collect))
            .add_systems(PostUpdate, reading::readonly.before(bevy::text::apply_text_edits))
            .add_systems(Update, reading::remember_selection.after(bevy::text::apply_text_edits).before(systems::collect))
            .add_systems(Update, systems::collect.before(systems::control))
            .add_systems(Update, wrapping::sync.after(systems::collect).before(systems::control))
            .add_systems(Update, search::sync.after(systems::collect)
                .after(bevy::text::apply_text_edits).before(systems::control))
            .add_systems(Update, systems::control.in_set(ProjectLogInput)
                .after(crate::native_project_close::ProjectCloseInput)
                .before(feathrise_editor_ui::EditorUiSystemSet::NumericInput)
                .before(feathrise_editor_core::SceneEditorSystemSet::Input))
            .add_systems(Update, reading::copy.after(systems::control).before(systems::present))
            .add_systems(Update, systems::present.after(systems::control))
            .add_systems(Update, search::present.after(systems::control))
            .add_systems(Update, scrollbar_feedback::sync.after(systems::control))
            .add_systems(PostUpdate, fonts::fallback
                .after(bevy::text::load_font_assets_into_font_collection)
                .before(bevy::text::detect_text_needs_rerender)
                .before(bevy::text::apply_text_edits))
            .add_systems(PostUpdate, systems::measure_width.after(bevy::ui::UiSystems::PostLayout));
        app.add_systems(PostUpdate, search_paint::paint.after(bevy::ui::UiSystems::PostLayout));
    }
}

fn sync_log_locale(
    settings: Option<Res<EditorSettings>>,
    system: Option<Res<EditorSystemLocale>>,
    channel: Res<ProjectLogChannel>,
) {
    if channel.is_added() || settings.as_ref().is_some_and(|settings| settings.is_changed())
        || system.as_ref().is_some_and(|system| system.is_changed())
    {
        channel.set_locale(log_locale(settings.as_deref(), system.as_deref()));
    }
}

fn log_locale(settings: Option<&EditorSettings>, system: Option<&EditorSystemLocale>) -> EditorLocale {
    let system = system.copied().unwrap_or_default().0;
    settings.map_or_else(EditorLocale::default, |settings| EditorLocale::resolve(settings.ui_locale, system))
}
