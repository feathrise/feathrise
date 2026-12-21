//! 资产引用是可切回的中央工作页。与文件栏搜索各自保留查询，扫描仍走同一后台槽。

use super::resources::AssetSearchState;
use feathrise_editor_core::{AssetPreviewFocus, SceneEditorPresetTabScroll};
use feathrise_editor_documents_model::{
    project_search::{OpenAssetReferences, ReferenceTabAction, REFERENCES_TAB as TAB, SearchIntent},
    session::{DocumentContext, DocumentState},
};
use feathrise_editor_domain_api::mounts::PresetWorkspaceEditorHost;
use feathrise_editor_file_manager_model::resources::FileManagerState;
use bevy::{ecs::system::SystemParam, input_focus::InputFocus, prelude::*};
use feathrise_editor_ui::workspace_tabs::{TabKey, TabList};
use feathrise_editor_core::{PresetWorkspaceState, PresetWorkspaceTab, WorkspaceDomainState};
use feathrise_editor_documents_model::DocumentScenes;
use feathrise_editor_documents_model::search::components::ReferencePanel;
use feathrise_editor_ui::{EditorButtonClick, localization::EditorLocale};
use std::path::PathBuf;

#[derive(Resource, Default)]
pub struct ReferenceWorkspace {
    pub search: AssetSearchState,
    origin: Option<(PathBuf, PresetWorkspaceTab)>,
}

impl ReferenceWorkspace {
    pub fn active(&self, tab: PresetWorkspaceTab) -> bool {
        self.origin.is_some() && tab == TAB
    }
}

#[derive(SystemParam)]
pub struct PanelScope<'w, 's> {
    roots: Query<'w, 's, (), With<ReferencePanel>>,
    parents: Query<'w, 's, &'static ChildOf>,
}

impl PanelScope<'_, '_> {
    pub fn is_reference(&self, entity: Entity) -> bool {
        self.roots.contains(entity)
            || (!self.roots.is_empty()
                && self.parents.iter_ancestors(entity).any(|parent| self.roots.contains(parent)))
    }
}

pub(super) fn input(
    editor: Res<DocumentContext>,
    documents: Res<DocumentState>,
    mut intent: ResMut<SearchIntent>,
    mut workspace: ResMut<PresetWorkspaceState>,
    mut domains: ResMut<WorkspaceDomainState>,
    mut preview: ResMut<AssetPreviewFocus>,
    mut focus: ResMut<InputFocus>,
    mut files: Option<ResMut<FileManagerState>>,
    mut tab: ResMut<ReferenceWorkspace>,
    mut requests: MessageReader<OpenAssetReferences>,
    clicks: Query<(&ReferenceTabAction, &EditorButtonClick), Changed<EditorButtonClick>>,
) {
    let request = requests.read().last();
    let action = clicks.iter().find_map(|(action, click)| click.is_clicked().then_some(*action));
    let ready = editor.open && !editor.close_requested;
    let stale = tab.origin.as_ref().is_some_and(|(root, _)| root != documents.asset_root());
    if (!ready || stale || action == Some(ReferenceTabAction::Close))
        && let Some((_, previous)) = tab.origin.take()
    {
        domains.open_tabs.retain(|id| *id != TAB);
        tab.search.open = false;
        tab.search.invalidate("");
        if workspace.active_tab == TAB {
            workspace.active_tab = if stale {
                PresetWorkspaceTab::Scene
            } else {
                intent.review_return = true;
                previous
            };
            focus.clear();
        }
        workspace.touch_ui();
    }
    if !ready {
        return;
    }
    if let Some(request) = request.filter(|request| request.root == documents.asset_root()) {
        if !domains.is_open(TAB) {
            domains.open_tabs.push(TAB);
        }
        if workspace.active_tab != TAB {
            tab.origin = Some((request.root.clone(), workspace.active_tab));
        }
        tab.search.request_references(request.path.clone(), request.root.clone());
    } else if action != Some(ReferenceTabAction::Activate) || tab.origin.is_none() {
        return;
    }
    workspace.activate(TAB);
    preview.show_workspace();
    // 文件窗浮在工作区上方。沿用状态栏最小化，使引用立即可见并保留各窗目录和位置。
    if let Some(files) = files.as_mut() { files.minimize_file_windows(); }
    focus.clear();
}

pub(super) fn present(
    mut commands: Commands,
    scenes: Res<DocumentScenes>,
    tab: Res<ReferenceWorkspace>,
    workspace: Res<PresetWorkspaceState>,
    locale: Option<Res<EditorLocale>>,
    server: Res<AssetServer>,
    hosts: (Query<Entity, With<SceneEditorPresetTabScroll>>, Query<Entity, With<PresetWorkspaceEditorHost>>),
    mut tabs: Local<TabList>,
    panels: Query<Entity, With<ReferencePanel>>,
    mut previous: Local<Option<(Entity, bool, EditorLocale)>>,
) {
    let (Ok(tab_host), Ok(body_host)) = (hosts.0.single(), hosts.1.single()) else { return; };
    let open = tab.origin.is_some();
    if !open {
        for entity in &panels {
            commands.entity(entity).try_despawn();
        }
        if previous.take().is_none() { return; }
    } else if panels.is_empty() {
        commands.spawn_scene((scenes.search_panel)()).insert((ReferencePanel, ChildOf(body_host)));
    }
    let locale = locale.as_deref().copied().unwrap_or_default();
    let active = tab.active(workspace.active_tab);
    let key = (tab_host, active, locale);
    if *previous == Some(key) { return; }
    *previous = open.then_some(key);
    let font = feathrise_editor_core::editor_font(&server, feathrise_editor_core::FONT_PATH);
    commands.entity(tab_host).with_children(|parent| {
        tabs.sync(parent, (), &font, |row| {
            if open {
                row.tab(TabKey::Preset(TAB), locale.text("asset.search.references"), false, active, false,
                    || (ReferenceTabAction::Activate, ReferenceTabAction::Close));
            }
        });
    });
}
