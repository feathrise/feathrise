//! 工程全局碰撞工作页；物理位只存在于 SDK 的目录和运行时适配中。
mod persistence;
pub(crate) mod selector;
mod view;

use crate::ui::vegetation_preset_editor::VegetationPresetEditorState;
use crate::{
    SceneEditorSystemSet,
    authoring::{EditorAuthoringSession, workspace_asset_root},
    ui::scene_documents::SceneDocuments,
};
use bevy::{
    prelude::*,
    tasks::{IoTaskPool, Task, block_on, futures_lite::future},
    text::EditableText,
};
use feathrise_editor_core::{AssetPreviewFocus, PresetWorkspaceTab, WorkspaceDomainState};
use feathrise_editor_ui::{EditorButtonClick, InteractionButton, colors};
use feathrise_scene_content::{CollisionCatalog, CollisionLayerId, CollisionResponse};
use persistence::{Outcome, ReferenceResults, Scan};

const TAB: PresetWorkspaceTab = PresetWorkspaceTab::Domain("feathrise.collision-layers", 0);

#[derive(Clone, Copy, Default, PartialEq, Eq)]
pub(crate) enum ReferenceScope {
    #[default]
    Current,
    All,
}

#[derive(Component, Clone, Copy, Default)]
pub struct OpenCollisionSettings;
#[derive(Component, Clone, Copy)]
pub(crate) enum Action {
    Close,
    Select(CollisionLayerId),
    Rule(CollisionLayerId, CollisionLayerId, CollisionResponse),
    Add,
    Rename,
    Delete,
    References(Option<ReferenceScope>),
    Reload,
}
#[derive(Component, Clone, Copy, PartialEq, Eq)]
enum Field {
    Search,
    Name,
}

#[derive(Resource, Default)]
pub(crate) struct Panel {
    selected: CollisionLayerId,
    search: String,
    status: String,
    references: Option<ReferenceResults>,
    references_open: bool,
    reference_scope: ReferenceScope,
    scan: Option<Scan>,
    task: Option<Task<Result<Outcome, String>>>,
    deleting: Option<CollisionLayerId>,
    return_tab: Option<PresetWorkspaceTab>,
    revision: u64,
}

impl Panel {
    pub(crate) fn writing(&self) -> bool {
        self.task.is_some() || self.scan.is_some()
    }
    fn deleting(&self, id: CollisionLayerId) -> bool {
        self.deleting == Some(id)
    }
    fn clear_references(&mut self) {
        if let Some(old) = self.references.take() {
            // 旧查询可能包含整个工程的对象名称，换层时让后台回收旧结果。
            IoTaskPool::get().spawn(async move { drop(old) }).detach();
        }
    }
    fn refresh(&mut self) {
        self.revision = self.revision.wrapping_add(1);
    }
}

/// 创建与检查器在采用动作时复核，防止正在删除的层通过其他入口重新写入草稿。
#[derive(bevy::ecs::system::SystemParam)]
pub(crate) struct LayerSelection<'w> {
    catalog: Option<Res<'w, CollisionCatalog>>,
    panel: Option<Res<'w, Panel>>,
}

impl LayerSelection<'_> {
    pub(crate) fn available(&self, id: CollisionLayerId) -> bool {
        self.catalog
            .as_ref()
            .map_or(id.is_world(), |c| c.layer(id).is_some())
            && !self.panel.as_ref().is_some_and(|panel| panel.deleting(id))
    }
}

pub(crate) fn install(app: &mut App) {
    selector::install(app);
    view::install(app);
    app.init_resource::<CollisionCatalog>()
        .init_resource::<Panel>()
        .add_systems(Update, input.in_set(SceneEditorSystemSet::Input))
        .add_systems(Update, poll.in_set(SceneEditorSystemSet::Tasks));
}

fn visible(node: &mut Node, show: bool) {
    let display = if show { Display::Flex } else { Display::None };
    if node.display != display {
        node.display = display;
    }
}

fn button<'a>(
    parent: &'a mut ChildSpawnerCommands,
    font: &Handle<Font>,
    label: &str,
    mark: impl Component,
) -> EntityCommands<'a> {
    let style = feathrise_editor_ui::dialog_button_style(false);
    let mut command = parent.spawn((
        InteractionButton,
        mark,
        style.node,
        style.colors,
        BackgroundColor(style.colors.normal),
        BorderColor::all(colors::DIALOG_BORDER),
    ));
    command.with_child(view::text(font, label));
    command
}

fn input(
    mut panel: ResMut<Panel>,
    mut expanded: ResMut<selector::Expanded>,
    catalog: Res<CollisionCatalog>,
    session: Res<EditorAuthoringSession>,
    mut work: ResMut<VegetationPresetEditorState>,
    mut domains: ResMut<WorkspaceDomainState>,
    mut preview: ResMut<AssetPreviewFocus>,
    mut focus: ResMut<bevy::input_focus::InputFocus>,
    opens: Query<&EditorButtonClick, (Changed<EditorButtonClick>, With<OpenCollisionSettings>)>,
    clicks: Query<(&Action, &EditorButtonClick), Changed<EditorButtonClick>>,
    mut fields: Query<(&Field, &mut EditableText)>,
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
        panel.refresh();
    }
    let action = clicks
        .iter()
        .find_map(|(a, c)| c.is_clicked().then_some(*a));
    if matches!(action, Some(Action::Close)) {
        expanded.close_response();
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
    let mut name = String::new();
    for (field, input) in &fields {
        if *field == Field::Name {
            if matches!(action, Some(Action::Add | Action::Rename)) {
                name = input.value().to_string();
            }
        } else if input.value() != panel.search.as_str() {
            panel.search = input.value().to_string();
            panel.refresh();
        }
    }
    let Some(action) = action else {
        return;
    };
    if panel.writing() || fields.iter().any(|(_, f)| f.is_composing()) {
        return;
    }
    let id = panel.selected;
    let root = workspace_asset_root();
    let mut updated = catalog.clone();
    let result = match action {
        Action::Close => return,
        Action::Select(id) => {
            panel.selected = id;
            panel.clear_references();
            panel.references_open = false;
            expanded.close_response();
            panel.status.clear();
            if let Some(layer) = catalog.layer(id) {
                for (kind, mut field) in &mut fields {
                    if *kind == Field::Name {
                        field.clear();
                        field.editor.set_text(&layer.name);
                    }
                }
            }
            panel.refresh();
            return;
        }
        Action::References(_) | Action::Delete => {
            let delete = matches!(action, Action::Delete);
            if let Action::References(Some(scope)) = action {
                panel.reference_scope = scope;
            }
            panel.clear_references();
            panel.references_open = !delete;
            expanded.close_response();
            let current = !delete && panel.reference_scope == ReferenceScope::Current;
            if current && session.draft.is_none() {
                panel.status = "当前没有打开的场景".into();
            } else {
                panel.deleting = delete.then_some(id);
                panel.scan = Some(Scan::new(id, panel.reference_scope, delete, &session));
                panel.status = if current {
                    "正在检查当前场景…"
                } else {
                    "正在检查所有场景和工程引用…"
                }
                .into();
            }
            panel.refresh();
            return;
        }
        Action::Reload => {
            panel.task = Some(
                IoTaskPool::get()
                    .spawn(async move { Ok(Outcome::Saved(CollisionCatalog::read(&root)?, id)) }),
            );
            return;
        }
        Action::Add => updated.add(&name),
        Action::Rename => updated.rename(id, &name).map(|_| id),
        Action::Rule(from, to, response) => {
            if from != id || catalog.response(from, to) == response {
                return;
            }
            updated.set_response(from, to, response).map(|_| id)
        }
    };
    match result {
        Ok(selected) => {
            let baseline = catalog.clone();
            panel.task =
                Some(IoTaskPool::get().spawn(async move {
                    persistence::transact(&root, &baseline, updated, selected)
                }));
            panel.status = "正在保存碰撞配置…".into();
        }
        Err(error) => panel.status = error,
    }
    panel.refresh();
}

fn poll(
    mut panel: ResMut<Panel>,
    mut catalog: ResMut<CollisionCatalog>,
    session: Res<EditorAuthoringSession>,
    docs: Res<SceneDocuments>,
) {
    let active_scene = session.draft.as_ref().map(|draft| &draft.scene_id);
    if panel.reference_scope == ReferenceScope::Current
        && panel
            .references
            .as_ref()
            .is_some_and(|refs| refs.active_scene.as_ref() != active_scene)
    {
        panel.clear_references();
        panel.status = "当前场景已切换，请重新查看引用".into();
        panel.refresh();
    }
    if let Some(scan) = panel.scan.as_mut() {
        match scan.advance(&session, &docs) {
            Ok(true) => {
                let scan = panel.scan.take().unwrap();
                let baseline = catalog.clone();
                let root = workspace_asset_root();
                panel.task = Some(
                    IoTaskPool::get()
                        .spawn(async move { persistence::scan_disk(&root, baseline, scan) }),
                );
            }
            Ok(false) => (),
            Err(error) => {
                let scan = panel.scan.take();
                IoTaskPool::get().spawn(async move { drop(scan) }).detach();
                panel.deleting = None;
                panel.status = error;
                panel.refresh();
            }
        }
    }
    let Some(result) = panel
        .task
        .as_mut()
        .and_then(|t| block_on(future::poll_once(t)))
    else {
        return;
    };
    panel.task = None;
    let deletion = panel.deleting.take().is_some();
    match result {
        Ok(Outcome::Saved(table, id)) => {
            catalog.set_if_neq(table);
            panel.selected = if catalog.layer(id).is_some() {
                id
            } else {
                CollisionLayerId::WORLD
            };
            panel.clear_references();
            panel.references_open = false;
            panel.status = if deletion {
                "已删除无引用的碰撞层"
            } else {
                "碰撞配置已同步"
            }
            .into();
        }
        Ok(Outcome::References(result)) => {
            let count = result.rows.len();
            let stale =
                result.revision != session.revision || result.active_scene.as_ref() != active_scene;
            panel.references = Some(result);
            if deletion {
                panel.references_open = true;
                panel.reference_scope = ReferenceScope::All;
                panel.status = format!("仍有 {count} 条引用，无法删除");
            } else if stale {
                panel.clear_references();
                panel.status = "场景草稿已变化，请重新检查引用".into();
            } else {
                panel.status = format!("找到 {count} 条引用");
            }
        }
        Err(error) => panel.status = error,
    }
    panel.refresh();
}
