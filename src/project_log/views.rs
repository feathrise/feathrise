//! 同一个终端在工程日志和两类导出间挂载，切换时保留各自的阅读位置和选区。

use super::{
    components::*,
    resources::{ProjectLogChannel, ProjectLogState, RecentLine},
    search::LogSearch,
    stream::ProjectLogSink,
    types::LogTaskKind,
};
use bevy::prelude::*;

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum LogView {
    Workspace,
    Export,
    Movie,
}

struct ReadingView {
    state: ProjectLogState,
    search: LogSearch,
    query: String,
}

#[derive(Resource)]
pub(crate) struct LogViews {
    current: LogView,
    parked: [Option<ReadingView>; 3],
    home: Option<Entity>,
}

impl LogViews {
    pub(super) fn new(channel: &ProjectLogChannel) -> Self {
        let task_view = |kind| {
            let mut state = ProjectLogState::new(channel, "");
            state.task_filter = Some(kind);
            Some(ReadingView { state, search: LogSearch::default(), query: String::new() })
        };
        Self {
            current: LogView::Workspace,
            parked: [None, task_view(LogTaskKind::Export), task_view(LogTaskKind::Movie)],
            home: None,
        }
    }

    pub(super) fn inactive(&mut self) -> impl Iterator<Item = &mut ProjectLogState> {
        self.parked.iter_mut().flatten().map(|view| &mut view.state)
    }

    pub(super) fn state_for<'a>(&'a self, active: &'a ProjectLogState, view: LogView) -> &'a ProjectLogState {
        self.parked[view as usize].as_ref().map_or(active, |view| &view.state)
    }

    pub(crate) fn movie_latest<'a>(
        &'a self,
        active: &'a ProjectLogState,
        task: &ProjectLogSink,
    ) -> Option<&'a RecentLine> {
        self.state_for(active, LogView::Movie).latest_for(task)
    }
}

pub(super) fn route(
    mut commands: Commands, mut views: ResMut<LogViews>, mut state: ResMut<ProjectLogState>,
    mut search: ResMut<LogSearch>, export: Option<Res<crate::project_export::resources::ExportState>>,
    hosts: (
        Query<Entity, With<crate::project_export::components::ExportLogHost>>,
        Query<Entity, With<crate::cinematic_movie::MovieLogHost>>,
    ),
    movie: Option<Res<crate::cinematic_movie::MoviePanel>>,
    panels: Query<(Entity, &ChildOf), With<LogPanel>>,
    mut tools: Query<(&LogAction, &mut Node)>,
    mut panes: Query<&mut ScrollPosition, With<LogScroll>>,
    mut focus: ResMut<bevy::input_focus::InputFocus>,
    fields: Query<(), Or<(With<LogBody>, With<LogSearchInput>)>>,
    mut search_fields: Query<&mut bevy::text::EditableText, With<LogSearchInput>>,
) {
    let Ok((panel, parent)) = panels.single() else { return; };
    if views.home.is_none() { views.home = Some(parent.parent()); }
    let (next, target) = if movie.is_some_and(|movie| movie.shows_log()) {
        (LogView::Movie, hosts.1.single().ok())
    } else if export.is_some_and(|export| export.open) {
        (LogView::Export, hosts.0.single().ok())
    } else {
        (LogView::Workspace, views.home)
    };
    let embedded = next != LogView::Workspace;
    if next != views.current {
        let Some(target) = target else { return; };
        commands.entity(target).add_child(panel);
        let mut reading = views.parked[next as usize].take().unwrap();
        std::mem::swap(&mut *state, &mut reading.state);
        std::mem::swap(&mut *search, &mut reading.search);
        for mut field in &mut search_fields {
            let query = std::mem::replace(&mut reading.query, field.value().to_string());
            field.clear();
            field.editor.set_text(&query);
        }
        let previous = std::mem::replace(&mut views.current, next);
        views.parked[previous as usize] = Some(reading);
        state.dirty = true;
        for mut pane in &mut panes { pane.y = state.last_scroll_y; pane.x = 0.; }
        if focus.get().is_some_and(|entity| fields.contains(entity)) { focus.clear(); }
        for (action, mut node) in &mut tools {
            node.display = if embedded && !matches!(action, LogAction::CopyAll | LogAction::Follow | LogAction::Wrap) {
                Display::None
            } else { Display::Flex };
        }
    }
    if embedded { state.show(); }
}
