//! 同一个完整终端在工程日志与导出表单间挂载；缓存和阅读状态各自保存，显示与交互只有一套。

use super::{components::*, resources::{ProjectLogChannel, ProjectLogState}, search::LogSearch, types::LogTaskKind};
use bevy::prelude::*;

#[derive(Resource)]
pub(super) struct LogViews {
    pub inactive: ProjectLogState,
    pub exporting: bool,
    home: Option<Entity>,
    search: LogSearch,
    search_query: String,
}

impl LogViews {
    pub fn new(channel: &ProjectLogChannel) -> Self {
        let mut inactive = ProjectLogState::new(channel, "");
        inactive.task_filter = Some(LogTaskKind::Export);
        Self { inactive, exporting: false, home: None, search: LogSearch::default(), search_query: String::new() }
    }
}

pub(super) fn route(
    mut commands: Commands, mut views: ResMut<LogViews>, mut state: ResMut<ProjectLogState>,
    mut search: ResMut<LogSearch>, export: Option<Res<crate::project_export::resources::ExportState>>,
    host: Query<Entity, With<crate::project_export::components::ExportLogHost>>,
    panels: Query<(Entity, &ChildOf), With<LogPanel>>,
    mut tools: Query<(&LogAction, &mut Node)>,
    mut panes: Query<&mut ScrollPosition, With<LogScroll>>,
    mut focus: ResMut<bevy::input_focus::InputFocus>,
    fields: Query<(), Or<(With<LogBody>, With<LogSearchInput>)>>,
    mut search_fields: Query<&mut bevy::text::EditableText, With<LogSearchInput>>,
) {
    let Ok((panel, parent)) = panels.single() else { return; };
    if views.home.is_none() { views.home = Some(parent.parent()); }
    let exporting = export.is_some_and(|export| export.open);
    if exporting != views.exporting {
        let target = if exporting { host.single().ok() } else { views.home };
        let Some(target) = target else { return; };
        commands.entity(target).add_child(panel);
        std::mem::swap(&mut *state, &mut views.inactive);
        std::mem::swap(&mut *search, &mut views.search);
        for mut field in &mut search_fields {
            let query = std::mem::replace(&mut views.search_query, field.value().to_string());
            field.clear();
            field.editor.set_text(&query);
        }
        views.exporting = exporting;
        state.dirty = true;
        for mut pane in &mut panes { pane.y = state.last_scroll_y; pane.x = 0.; }
        if focus.get().is_some_and(|entity| fields.contains(entity)) { focus.clear(); }
        for (action, mut node) in &mut tools {
            node.display = if exporting && !matches!(action, LogAction::CopyAll | LogAction::Follow | LogAction::Wrap) {
                Display::None
            } else { Display::Flex };
        }
    }
    if exporting { state.show(); }
}
