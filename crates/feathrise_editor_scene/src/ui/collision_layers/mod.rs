//! 工程全局碰撞工作页；物理位只存在于 SDK 的目录和运行时适配中。
mod matrix;
mod persistence;
mod references;
mod response;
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
pub(crate) use matrix::MatrixHorizontalScroll;
use persistence::{Outcome, ReferenceResults, Scan};

const TAB: PresetWorkspaceTab = PresetWorkspaceTab::Domain("feathrise.collision-layers", 0);

#[derive(Clone, Copy, Default, PartialEq, Eq)]
pub(crate) enum ReferenceScope {
    #[default]
    Current,
    All,
}

#[derive(Clone, Copy, Default, PartialEq, Eq)]
pub(crate) enum Layout {
    #[default]
    Details,
    Matrix,
}

#[derive(Clone, Copy, Default, PartialEq, Eq)]
pub(crate) enum DetailPage {
    #[default]
    Relations,
    References,
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum NameEdit {
    Add,
    Rename,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Pending {
    ReferenceRead,
    Name,
}

#[derive(Component, Clone, Copy, Default)]
pub struct OpenCollisionSettings;
#[derive(Component, Clone, Copy)]
pub(crate) enum Action {
    Close,
    Layout(Layout),
    DetailPage(DetailPage),
    Select(CollisionLayerId),
    Rule(CollisionLayerId, CollisionLayerId, CollisionResponse),
    EditName(NameEdit),
    SaveName,
    CancelName,
    Delete,
    ReferenceScope(ReferenceScope),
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
    layout: Layout,
    detail_page: DetailPage,
    name_edit: Option<NameEdit>,
    search: String,
    status: String,
    references: Option<ReferenceResults>,
    reference_status: String,
    reference_scope: ReferenceScope,
    scan: Option<Scan>,
    task: Option<Task<Result<Outcome, String>>>,
    pending: Option<Pending>,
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
    fn shows_references(&self) -> bool {
        self.layout == Layout::Matrix || self.detail_page == DetailPage::References
    }
    fn clear_references(&mut self) {
        self.reference_status.clear();
        if let Some(old) = self.references.take() {
            // 旧查询可能包含整个工程的对象名称，换层时让后台回收旧结果。
            IoTaskPool::get().spawn(async move { drop(old) }).detach();
        }
    }
    fn refresh(&mut self) {
        self.revision = self.revision.wrapping_add(1);
    }

    fn cancel_reference_read(&mut self) {
        if self.pending == Some(Pending::ReferenceRead) {
            self.pending = None;
            self.reference_status.clear();
            let job = (self.scan.take(), self.task.take());
            // 快速切层或修改规则时只撤销旧的只读请求，避免在交互帧回收大量引用。
            IoTaskPool::get().spawn(async move { drop(job) }).detach();
        }
    }

    fn scan_references(&mut self, session: &EditorAuthoringSession, delete: bool) {
        self.cancel_reference_read();
        self.clear_references();
        let current = !delete && self.reference_scope == ReferenceScope::Current;
        if current && session.draft.is_none() {
            self.reference_status = "当前没有打开的场景".into();
        } else {
            // 视图只决定显示位置。范围、查询与删除校验始终由同一条主流程维护。
            self.deleting = delete.then_some(self.selected);
            self.scan = Some(Scan::new(
                self.selected,
                self.reference_scope,
                delete,
                session,
            ));
            self.pending = (!delete).then_some(Pending::ReferenceRead);
            let message = if current {
                "正在检查当前场景…"
            } else {
                "正在检查所有场景和工程引用…"
            };
            if delete {
                self.status = message.into();
            } else {
                self.reference_status = message.into();
            }
        }
        self.refresh();
    }

    fn load_visible_references(&mut self, session: &EditorAuthoringSession) {
        if self.shows_references()
            && !self.writing()
            && self
                .references
                .as_ref()
                .is_none_or(|result| result.revision != session.revision)
        {
            self.scan_references(session, false);
        }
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
    matrix::install(app);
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
    styled_button(
        parent,
        font,
        label,
        mark,
        feathrise_editor_ui::dialog_button_style(false),
    )
}

fn styled_button<'a>(
    parent: &'a mut ChildSpawnerCommands,
    font: &Handle<Font>,
    label: &str,
    mark: impl Component,
    style: feathrise_editor_ui::TextButtonStyle,
) -> EntityCommands<'a> {
    let mut command = parent.spawn((
        InteractionButton,
        mark,
        style.node,
        style.colors,
        BackgroundColor(style.colors.normal),
        BorderColor::all(style.border_color.unwrap_or(colors::DIALOG_BORDER)),
    ));
    command.with_child(view::label(font, label, style.font_size, style.text_color));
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
    mut fields: Query<(Entity, &Field, &mut EditableText)>,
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
        panel.load_visible_references(&session);
        panel.refresh();
    }
    let action = clicks
        .iter()
        .find_map(|(a, c)| c.is_clicked().then_some(*a));
    if matches!(action, Some(Action::Close)) {
        expanded.close_response();
        panel.name_edit = None;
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
    for (_, field, input) in &fields {
        if *field == Field::Search && input.value() != panel.search.as_str() {
            panel.search = input.value().to_string();
            panel.refresh();
        }
    }
    let Some(action) = action else {
        return;
    };
    if fields.iter().any(|(_, _, f)| f.is_composing()) {
        return;
    }
    // 保存或查询在后台时，纯视图切换仍可用，内容由原操作的回执更新。
    match action {
        Action::Layout(layout) if panel.layout != layout => {
            panel.layout = layout;
        }
        Action::DetailPage(page) if panel.layout == Layout::Details => {
            panel.detail_page = page;
        }
        _ => {}
    }
    if matches!(action, Action::Layout(_) | Action::DetailPage(_)) {
        expanded.close_response();
        panel.load_visible_references(&session);
        panel.refresh();
        return;
    }
    if panel.writing() && panel.pending != Some(Pending::ReferenceRead) {
        return;
    }
    let id = panel.selected;
    match action {
        Action::Close | Action::Layout(_) | Action::DetailPage(_) => return,
        Action::Select(id) => {
            if panel.selected == id || catalog.layer(id).is_none() {
                return;
            }
            panel.cancel_reference_read();
            panel.selected = id;
            panel.clear_references();
            panel.name_edit = None;
            focus.clear();
            expanded.close_response();
            panel.status.clear();
            panel.load_visible_references(&session);
            panel.refresh();
            return;
        }
        Action::ReferenceScope(scope) => {
            if panel.reference_scope == scope && panel.pending == Some(Pending::ReferenceRead) {
                return;
            }
            panel.reference_scope = scope;
            expanded.close_response();
            panel.scan_references(&session, false);
            return;
        }
        Action::Delete => {
            panel.name_edit = None;
            focus.clear();
            expanded.close_response();
            panel.scan_references(&session, true);
            return;
        }
        Action::Reload => {
            let root = workspace_asset_root();
            expanded.close_response();
            panel.cancel_reference_read();
            panel.clear_references();
            panel.task = Some(
                IoTaskPool::get()
                    .spawn(async move { Ok(Outcome::Saved(CollisionCatalog::read(&root)?, id)) }),
            );
            panel.status = "正在重新读取碰撞配置…".into();
            panel.refresh();
            return;
        }
        Action::EditName(edit) => {
            for (entity, kind, mut field) in &mut fields {
                if *kind == Field::Name {
                    field.clear();
                    if edit == NameEdit::Rename
                        && let Some(layer) = catalog.layer(id)
                    {
                        field.editor.set_text(&layer.name);
                    }
                    focus.set(entity, bevy::input_focus::FocusCause::Navigated);
                }
            }
            panel.name_edit = Some(edit);
            panel.status.clear();
            expanded.close_response();
            panel.refresh();
            return;
        }
        Action::CancelName => {
            panel.name_edit = None;
            panel.status.clear();
            focus.clear();
            panel.refresh();
            return;
        }
        Action::SaveName | Action::Rule(..) => {}
    }
    let mut updated = catalog.clone();
    let result = match action {
        Action::SaveName => {
            let Some(edit) = panel.name_edit else { return };
            let Some((_, _, input)) = fields.iter().find(|(_, kind, _)| **kind == Field::Name)
            else {
                return;
            };
            let name = input.value().to_string();
            match edit {
                NameEdit::Add => updated.add(&name),
                NameEdit::Rename => updated.rename(id, &name).map(|_| id),
            }
        }
        Action::Rule(from, to, response) => {
            if (panel.layout == Layout::Details && from != id)
                || catalog.response(from, to) == response
            {
                return;
            }
            // 矩阵单元格可以编辑任意一对层，保存后仍聚焦原先的层及其引用。
            updated.set_response(from, to, response).map(|_| id)
        }
        _ => return,
    };
    match result {
        Ok(selected) => {
            panel.cancel_reference_read();
            let baseline = catalog.clone();
            let root = workspace_asset_root();
            panel.task =
                Some(IoTaskPool::get().spawn(async move {
                    persistence::transact(&root, &baseline, updated, selected)
                }));
            panel.pending = matches!(action, Action::SaveName).then_some(Pending::Name);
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
    workspace: Res<VegetationPresetEditorState>,
    mut focus: ResMut<bevy::input_focus::InputFocus>,
) {
    let active_scene = session.draft.as_ref().map(|draft| &draft.scene_id);
    if panel.reference_scope == ReferenceScope::Current
        && panel
            .references
            .as_ref()
            .is_some_and(|refs| refs.active_scene.as_ref() != active_scene)
    {
        panel.clear_references();
        if workspace.active_tab == TAB {
            panel.load_visible_references(&session);
        }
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
                if panel.pending.take() == Some(Pending::ReferenceRead) {
                    panel.reference_status = error;
                } else {
                    panel.status = error;
                }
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
    let pending = panel.pending.take();
    let deletion = panel.deleting.take().is_some();
    match result {
        Ok(Outcome::Saved(table, id)) => {
            catalog.set_if_neq(table);
            let selected = if catalog.layer(id).is_some() {
                id
            } else {
                CollisionLayerId::WORLD
            };
            if panel.selected != selected {
                panel.selected = selected;
                panel.clear_references();
            }
            if pending == Some(Pending::Name) {
                panel.name_edit = None;
                focus.clear();
            }
            panel.status = if deletion {
                "已删除无引用的碰撞层"
            } else {
                "碰撞配置已同步"
            }
            .into();
            if workspace.active_tab == TAB {
                panel.load_visible_references(&session);
            }
        }
        Ok(Outcome::References(result)) => {
            let count = result.rows.len();
            let stale =
                result.revision != session.revision || result.active_scene.as_ref() != active_scene;
            panel.references = Some(result);
            if deletion {
                panel.detail_page = DetailPage::References;
                panel.reference_scope = ReferenceScope::All;
                panel.status = format!("仍有 {count} 条引用，无法删除");
            } else if stale {
                panel.clear_references();
                panel.reference_status = "场景草稿已变化，请重新检查引用".into();
            } else {
                panel.reference_status.clear();
            }
        }
        Err(error) if pending == Some(Pending::ReferenceRead) => panel.reference_status = error,
        Err(error) => {
            panel.status = error;
            if workspace.active_tab == TAB {
                panel.load_visible_references(&session);
            }
        }
    }
    panel.refresh();
}
