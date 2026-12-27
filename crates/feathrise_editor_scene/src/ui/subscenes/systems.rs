//! 连续虚拟列表回显、引用增删、后台循环校验与源场景文档入口；不复制任何内部资产。

use crate::ui::scene_context_menu::SceneObjectAccess;
use feathrise_editor_ui::InteractionButton;
use feathrise_editor_ui::EditorButtonClick;
use bevy::{prelude::*, tasks::futures::check_ready};
use feathrise_scene_content::{SceneCatalogAsset, SceneInstanceAuthorPreview, SceneInstanceId, SceneInstancePlacement, SceneInstanceTransform};
use feathrise_editor_scene_model::subscenes::{SubsceneOperations, SubscenePanel};
use std::sync::Arc;
use super::{components::*, resources::*};
use super::SceneReferenceCoordinates;
use crate::{authoring::{EditorAuthoringSession, EditorCommand, GlobalEnvironmentAuthoringState},
    resources::{SceneBrowserState, SceneDeletionTask, SceneEditorState}};

pub(super) fn enabled(editor: &SceneEditorState, session: &EditorAuthoringSession, state: &SubsceneEditorState) -> bool {
    editor.open && !session.saving && !editor.save_requested && !editor.close_requested
        && !editor.new_scene_dialog_open && !editor.scene_transition_in_progress
        && editor.pending_scene_transition.is_none() && !editor.unsaved_changes_confirmation_open()
        && state.pending.is_none() && state.rename.is_none() && session.draft.is_some()
}

/// 高亮的目录项与正在创作的父场景分别核对；多选、选中文件夹或父场景自身时没有引用目标。
fn creation_source<'a>(editor: &SceneEditorState, session: &EditorAuthoringSession, browser: &'a SceneBrowserState) -> Option<&'a feathrise_scene_content::SceneId> {
    let draft = session.draft.as_ref()?;
    let crate::types::SceneBrowserItem::Scene(source) = browser.selected_item.as_ref()? else { return None; };
    (!browser.selection_pending && browser.selection_count() == 1
        && editor.selected_scene_id.as_ref() == Some(&draft.scene_id) && source != &draft.scene_id).then_some(source)
}

fn creation_page(sidebar: &crate::ui::sidebars::SceneEditorSidebarState) -> bool {
    sidebar.scene_browser_visible() && sidebar.right == crate::ui::sidebars::EditorRightSidebarTab::SceneEntry
}

pub(super) fn sync_creation(
    editor: Res<SceneEditorState>, session: Res<EditorAuthoringSession>, state: Res<SubsceneEditorState>,
    browser: Res<SceneBrowserState>, sidebar: Res<crate::ui::sidebars::SceneEditorSidebarState>,
    workspace: Option<Res<feathrise_editor_core::PresetWorkspaceState>>,
    mut slots: Query<(&mut Node, &mut Visibility), With<CreationSlot>>,
) {
    let visible = workspace.is_none_or(|w| w.active_tab == feathrise_editor_core::PresetWorkspaceTab::Scene)
        && enabled(&editor, &session, &state) && creation_page(&sidebar)
        && creation_source(&editor, &session, &browser).is_some();
    let (display, shown) = if visible { (Display::Flex, Visibility::Inherited) } else { (Display::None, Visibility::Hidden) };
    for (mut node, mut visibility) in &mut slots {
        if node.display != display { node.display = display; }
        if *visibility != shown { *visibility = shown; }
    }
}

pub(crate) fn apply(session: &mut EditorAuthoringSession, editor: &mut SceneEditorState,
    after: Arc<[SceneInstancePlacement]>) {
    let draft = session.draft.as_mut().unwrap();
    let before = draft.manifest.subscenes.clone();
    if before == after { return; }
    draft.manifest.subscenes = after.clone();
    // 整体引用同样进入原线性历史，撤销不触碰源场景自己的作者值。
    session.undo.push(EditorCommand::SubscenesChanged { before, after });
    session.redo.clear();
    session.mark_changed(editor);
}

#[allow(clippy::too_many_arguments)]
pub(super) fn input(mut editor: ResMut<SceneEditorState>, mut session: ResMut<EditorAuthoringSession>,
    mut state: ResMut<SubsceneEditorState>,
    registry: Option<Res<feathrise_scene_content::SceneContentRegistry>>, catalogs: Res<Assets<SceneCatalogAsset>>, deletion: Res<SceneDeletionTask>,
    global: Res<GlobalEnvironmentAuthoringState>,
    mut context: ParamSet<(crate::viewport::placement_move::MoveInputContext,
        (ResMut<crate::viewport::LayerCandidateState>, ResMut<SceneBrowserState>))>,
    menu: Option<Res<crate::ui::scene_context_menu::SceneContextMenuState>>,
    sidebars: Option<Res<crate::ui::sidebars::SceneEditorSidebarState>>,
    layout: Option<Res<crate::resources::SceneEditorLayoutState>>,
    coordinates: Res<SceneReferenceCoordinates>, operations: Res<SubsceneOperations>,
    instances: Query<(&feathrise_scene::SubsceneInstance, &GlobalTransform)>,
    active_batches: Query<(), With<feathrise_scene::SubsceneActive>>,
    buttons: Query<(&EditorButtonClick, &ActionButton), (With<InteractionButton>, Changed<EditorButtonClick>)>) {
    if !enabled(&editor, &session, &state) || state.scrub.is_some() || !context.p0().scene_commands_available(&editor) { return; }
    let (mut candidates, mut browser) = context.p1();
    let properties_visible = sidebars.as_ref().is_none_or(|state| state.right == crate::ui::sidebars::EditorRightSidebarTab::Scene)
        && layout.as_ref().is_none_or(|state| state.inspector_shown());
    let creation_visible = sidebars.as_deref().is_none_or(creation_page)
        && creation_source(&editor, &session, &browser).is_some()
        && layout.as_ref().is_none_or(|state| state.inspector_shown());
    let catalog = registry.as_deref().and_then(|registry| catalogs.get(&registry.catalog));
    let menu_action = menu.as_ref().and_then(|menu| menu.ready.as_ref()).and_then(|request| {
        use crate::ui::scene_context_menu::{SceneMenuAction, SceneObjectKey};
        let SceneObjectKey::Subscene { index, .. } = &request.target.key else { return None; };
        if !request.target.current(&editor, &session) || !request.target.allows(request.action) { return None; }
        let action = match request.action { SceneMenuAction::Copy => Action::Duplicate,
            SceneMenuAction::Delete => Action::Remove, _ => return None };
        Some((action, Some(*index)))
    }); // 原引用增删流程接收精确下标，不能借旧属性选择改派右键动作。
    let actions = buttons.iter().filter_map(|(interaction, action)|
        (interaction.is_clicked()).then_some((action.0, None))).chain(menu_action);
    for (action, menu_index) in actions {
        // 显隐与提交共用当前目录身份，旧按钮释放不会向错误的父场景加入引用。
        if menu_index.is_none() && !(if matches!(action, Action::Add) { creation_visible } else { properties_visible }) { continue; }
        let draft = session.draft.as_ref().unwrap();
        let index = menu_index.or_else(|| state.selected.as_ref().and_then(|id| draft.manifest.subscenes.iter().position(|record| &record.id == id)));
        match action {
            Action::OpenSource => {
                let Some(index) = index else { continue; };
                let reference = &draft.manifest.subscenes[index];
                let frame = match (operations.freeze)(&coordinates, &draft.scene_id, reference, &|entity| {
                    let (instance, pose) = instances.get(entity).ok()?;
                    // 只读取该实体所属的已发布批次，候选根和退役根不能提供进入源场景的姿态。
                    active_batches.contains(instance.batch).then_some((&instance.path, &instance.source_scene_id, pose))
                }) {
                    Ok(frame) => frame,
                    Err(error) => { editor.status = error; continue; }
                };
                let source = reference.source_scene_id.clone();
                editor.scene_list_selection_id = Some(source.clone());
                browser.select_only(Some(crate::types::SceneBrowserItem::Scene(source.clone())));
                crate::ui::rows::request_selected_scene_entry(&mut editor, &deletion,
                    catalog, &session, &global, true);
                if editor.pending_scene_transition.as_ref() == Some(&source) {
                    editor.pending_reference_coordinates = Some(frame);
                }
            }
            Action::Remove => {
                let Some(index) = index else { continue; };
                let mut references = draft.manifest.subscenes.to_vec(); references.remove(index);
                apply(&mut session, &mut editor, references.into()); state.selected = None; candidates.clear_for_scene_tree();
            }
            Action::Add | Action::Duplicate => {
                let manifest = draft.manifest.clone(); let scene_id = draft.scene_id.clone();
                let mut record = if matches!(action, Action::Duplicate) {
                    let Some(index) = index else { continue; }; manifest.subscenes[index].clone()
                } else {
                    let Some(source) = creation_source(&editor, &session, &browser).cloned() else { continue; };
                    let label = catalog.and_then(|catalog| catalog.scenes.iter()
                        .find(|entry| entry.id == source)).map(|entry| entry.display_name.clone()).unwrap_or_else(|| source.to_string());
                    SceneInstancePlacement { id: SceneInstanceId("pending".into()), source_scene_id: source,
                        label, transform: SceneInstanceTransform::default() }
                };
                // 本地唯一身份与源场景ID分离，同一源可拥有任意合法的不同引用。
                loop {
                    session.next_serial = session.next_serial.wrapping_add(1);
                    record.id = SceneInstanceId(format!("sub-{}", session.next_serial));
                    if manifest.subscenes.iter().all(|other| other.id != record.id) { break; }
                }
                let selected = record.id.clone();
                state.pending = Some(Pending { scene_id, revision: session.revision, selected,
                    task: (operations.add)(manifest, record, matches!(action, Action::Duplicate)) });
                editor.status = "正在检查完整子场景引用链".into();
                break; // 同一帧只占一个引用校验槽。
            }
        }
    }
}

pub(super) fn poll(mut editor: ResMut<SceneEditorState>, mut session: ResMut<EditorAuthoringSession>, mut state: ResMut<SubsceneEditorState>, modes: Res<crate::viewport::modes::ViewportModeState>,
    deletion: Res<SceneDeletionTask>,
    characters: Res<crate::game_authoring::scene_interaction::SceneInteractionState>,
    mut candidates: ResMut<crate::viewport::LayerCandidateState>) {
    let Some(pending) = state.pending.as_mut() else { return; };
    let Some(result) = check_ready(&mut pending.task) else { return; };
    let pending = state.pending.take().unwrap();
    if deletion.busy() || session.saving || editor.save_requested || editor.close_requested || session.revision != pending.revision || session.draft.as_ref().is_none_or(|draft| draft.scene_id != pending.scene_id) {
        editor.status = "引用校验期间父场景已变更，请重新添加".into(); return;
    }
    match result {
        Ok(references) => { apply(&mut session, &mut editor, references); if modes.mode == crate::viewport::modes::ViewportMode::Select { candidates.confirm_subscene(&pending.selected,
            &session, characters.observed_generation, modes.selection_filter(&editor)); state.scene_id = Some(pending.scene_id); state.selected = Some(pending.selected); }
            editor.status = "已添加完整子场景；内部内容通过源场景编辑".into(); }
        Err(error) => { editor.status = error; }
    }
}

pub(super) fn publish(session: Res<EditorAuthoringSession>, mut preview: ResMut<SceneInstanceAuthorPreview>,
    transform: Option<Res<crate::viewport::subscenes::SubsceneTransformState>>) {
    if session.draft.is_none() && preview.scene_id.is_none() && preview.instances.is_empty() { return; }
    let (scene_id, references) = session.draft.as_ref().map_or((None, Arc::from([])),
        |draft| (Some(draft.scene_id.clone()), transform.as_ref().and_then(|state| state.preview(&session)).unwrap_or(&draft.manifest.subscenes).clone()));
    let terrains = session.draft.as_ref().and_then(|draft| draft.manifest.terrains.clone());
    let same_terrains = match (&preview.terrains, &terrains) { (None, None) => true,
        (Some(before), Some(after)) => Arc::ptr_eq(before, after), _ => false };
    if preview.scene_id != scene_id || !Arc::ptr_eq(&preview.instances, &references) || !same_terrains {
        preview.scene_id = scene_id; preview.instances = references; preview.terrains = terrains; preview.revision = preview.revision.wrapping_add(1);
    }
}

/// 不复制引用数组。拖动中读取当前手柄预览，结束后回到同一份作者清单。
pub(super) fn prepare_panel(
    editor: Res<SceneEditorState>, session: Res<EditorAuthoringSession>,
    mut state: ResMut<SubsceneEditorState>, mut panel: ResMut<SubscenePanel>,
    transform: Option<Res<crate::viewport::subscenes::SubsceneTransformState>>,
    tree_reveal: Option<Res<crate::ui::gltf_browser::TreeReveal>>,
) {
    let scene_id = session.draft.as_ref().map(|draft| draft.scene_id.clone());
    if state.scene_id != scene_id {
        state.scene_id = scene_id;
        state.selected = None;
    }
    let references = transform.as_ref().and_then(|drag| drag.preview(&session))
        .or_else(|| session.draft.as_ref().map(|draft| &draft.manifest.subscenes));
    let reveal = tree_reveal.as_ref().and_then(|reveal| {
        let (scene, crate::ui::scene_context_menu::SceneObjectKey::Subscene { index, id }) = reveal.object()? else { return None; };
        (state.scene_id.as_ref() == Some(scene) && references?.get(*index).is_some_and(|record| &record.id == id)).then_some(*index)
    });
    let enabled = enabled(&editor, &session, &state);
    if panel.scene_id == state.scene_id && panel.revision == session.revision && panel.selected == state.selected
        && panel.enabled == enabled && panel.checking == state.pending.is_some() && panel.reveal == reveal
        && references.map_or_else(|| panel.references.is_empty(), |items| Arc::ptr_eq(&panel.references, items)) {
        return;
    }
    *panel = SubscenePanel {
        scene_id: state.scene_id.clone(), revision: session.revision, selected: state.selected.clone(),
        references: references.cloned().unwrap_or_default(), enabled, checking: state.pending.is_some(), reveal,
    };
}
