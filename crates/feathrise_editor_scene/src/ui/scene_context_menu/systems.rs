//! 右键冻结可见行或场景树空白的根级目标，关闭后经静默门分派。

use crate::ui::scene_context_menu::SceneObjectAccess;
use feathrise_editor_ui::UiInteraction;
use super::{components::*, resources::SceneContextMenuState, types::*};
use crate::{
    authoring::{
        EditorAuthoringSession,
        blender_mesh::{BlenderMainSceneAction, BlenderMeshAction},
    },
    components::SceneEditorRoot,
    resources::{SceneEditorNumericScrubMouseGuard, SceneCursorHit, SceneEditorState},
    ui::file_manager::{FileAction, FileManagerCommand, FileManagerState, OpenManagedFile},
    ui::scene_motion::OpenSceneAnimation,
    ui::{asset_preview::{AssetPreviewState, tree_eyes::AssetTreeEyes, gltf_tree::{Slot as AssetSlot, TreeView}},
        gltf_browser::{EditorGltfBrowserState, SceneEditorGltfBrowserRow, SceneTreeContents,
            TreeEyePress, current_row_target, tree_branches::{BranchCommand, BranchSubject}}, scene_inspector::InspectorTree},
};
use bevy::{
    ecs::query::QueryFilter,
    ecs::system::SystemParam,
    input::mouse::MouseWheel,
    input_focus::{FocusCause, InputFocus},
    picking::pointer::{PointerButton, PointerInput},
    prelude::*,
    text::EditableText,
    time::Real,
    ui::RelativeCursorPosition,
    window::PrimaryWindow,
};
use feathrise_editor_ui::{ActiveNumericInput, ActiveNumericInputScrub, EditorButtonClick};
use feathrise_editor_project_browser_model::file_operations::{FileEntryStamp, FileSources};
use std::path::Path;
use feathrise_editor_animation_model::request::{GlbObjectCommand, GlbObjectMenu};

const TREE_DOUBLE_CLICK_SECONDS: f64 = 0.36; // 沿用原场景对象的双击间隔，独立于玩法虚拟时间。

#[derive(SystemParam)]
pub(crate) struct MenuContext<'w, 's> {
    pub session: Res<'w, EditorAuthoringSession>,
    pub(super) presets: Option<Res<'w, feathrise_scene_content::VegetationPresetRegistry>>,
    sidebars: Option<Res<'w, crate::ui::sidebars::SceneEditorSidebarState>>,
    workspace: Option<Res<'w, feathrise_editor_core::PresetWorkspaceState>>,
    settings: Option<Res<'w, crate::resources::SceneEditorSettingsState>>,
    folders: Option<Res<'w, crate::resources::SceneBrowserState>>,
    deletion: Option<Res<'w, crate::resources::SceneDeletionTask>>,
    conflict: Option<Res<'w, crate::authoring::TerrainExternalChangeState>>,
    drag: Option<Res<'w, crate::resources::SceneBrowserDragState>>,
    layout: Option<Res<'w, crate::resources::SceneEditorLayoutState>>,
    active: Option<Res<'w, ActiveNumericInput>>,
    scrub: Option<Res<'w, ActiveNumericInputScrub>>,
    text: Option<Res<'w, crate::ui::text_input::EditorTextInputGuard>>,
    asset_menu: Option<Res<'w, crate::ui::asset_context_menu::AssetContextMenuState>>,
    tab_menu: Option<Res<'w, crate::ui::asset_preview::AssetTabMenuState>>,
    movement: Option<Res<'w, crate::viewport::placement_move::PlacementMoveState>>,
    subscene_move: Option<Res<'w, crate::viewport::subscenes::SubsceneTransformState>>,
    multi: Option<Res<'w, crate::viewport::multi_select::PlacementSelectionSet>>,
    browser: Option<Res<'w, EditorGltfBrowserState>>,
    host: Option<Res<'w, crate::workbench::WorkbenchModel>>,
    file_manager: Option<Res<'w, FileManagerState>>,
    asset: TreeView<'w>,
    object_menu: Option<Res<'w, GlbObjectMenu>>,
    object_rows: Query<'w, 's, &'static feathrise_editor_animation_model::request::GlbTreeRow>,
    search: Option<Res<'w, crate::ui::sidebars::scene_tree_search::SceneTreeSearchUi>>,
    batch: Option<Res<'w, crate::authoring::placement_batch::PlacementBatchState>>,
    objects: Option<Res<'w, crate::ui::scene_objects::SceneObjectState>>,
    courtyards: Option<Res<'w, crate::authoring::courtyards::CourtyardAuthoringState>>,
    terrains: Option<Res<'w, crate::ui::terrain_objects::TerrainObjectsEditorState>>,
    subscenes: Option<Res<'w, crate::ui::subscenes::SubsceneEditorState>>,
    spatial: Option<Res<'w, crate::viewport::spatial_brush::SpatialBrushState>>,
    domain: Option<Res<'w, crate::game_authoring::scene_interaction::SceneInteractionState>>,
    water_stroke: Option<Res<'w, crate::authoring::WaterBrushStroke>>,
    water_network: Option<Res<'w, crate::authoring::WaterNetworkEditState>>,
    vegetation_stroke: Option<Res<'w, crate::authoring::VegetationBrushStroke>>,
    windows: Query<'w, 's, (Entity, &'static Window), With<PrimaryWindow>>,
    pub(super) roots:
        Query<'w, 's, (&'static ComputedNode, &'static UiGlobalTransform), With<SceneEditorRoot>>,
    tree: Query<'w, 's, (Entity, &'static ComputedNode, &'static RelativeCursorPosition), With<InspectorTree>>,
    tree_content: Query<'w, 's, (Entity, &'static ComputedNode, &'static RelativeCursorPosition), With<SceneTreeContents>>,
    glb_rows: Query<'w, 's, &'static SceneEditorGltfBrowserRow>,
    boundary: Option<Res<'w, crate::authoring::BoundaryEditState>>,
}

impl MenuContext<'_, '_> {
    fn author_row<'a>(&self, entity: Entity, row: &'a SceneObjectRow, node: &Node,
        editor: &SceneEditorState) -> Option<&'a SceneObjectTarget> {
        current_row_target(row, node, self.glb_rows.get(entity).ok(), self.browser.as_deref(),
            editor, &self.session).or_else(|| {
            let object = row.0.as_ref()?;
            (node.display != Display::None && self.boundary.as_ref()?.sketch.as_ref()?
                .matches_pending_row(object, editor, &self.session)).then_some(object)
        }).filter(|object| object.domain_current(self.domain.as_deref()))
    }

    fn scene_branch(&self, entity: Entity, editor: &SceneEditorState) -> Option<BranchSubject> {
        self.glb_rows.get(entity).ok()?.menu_branch(self.browser.as_deref()?, &self.session, editor)
    }

    pub(crate) fn enabled(&self, editor: &SceneEditorState) -> bool {
        self.base_enabled(editor)
            && self.workspace.as_ref().is_none_or(|state| state.active_tab == feathrise_editor_core::PresetWorkspaceTab::Scene)
    }

    pub(crate) fn asset_enabled(&self, editor: &SceneEditorState) -> bool {
        self.base_enabled(editor) && self.asset.menu_active(editor)
    }

    fn cinematic_enabled(&self, editor: &SceneEditorState) -> bool {
        // 中央文档标签保留当前场景树，演出仍可从原行操作。
        self.asset.path().is_none() && self.base_enabled(editor)
            && self.workspace.as_ref().is_none_or(|workspace| matches!(workspace.active_tab,
                feathrise_editor_core::PresetWorkspaceTab::Scene | feathrise_editor_core::PresetWorkspaceTab::Document))
            && self.host.as_ref().is_none_or(|host| host.visible && !host.modal && !host.busy)
            && self.file_manager.as_ref().is_none_or(|files| !files.owns_mouse())
    }

    fn cinematic_row(&self, row: Entity, editor: &SceneEditorState) -> Option<(u64, &Path, FileEntryStamp)> {
        let glyph = self.glb_rows.get(row).ok()?;
        let file = self.browser.as_deref()?.cinematic_row_file(glyph, editor, &self.session, self.host.as_deref())?;
        Some((glyph.entries_revision, &file.path, file.stamp))
    }

    fn base_enabled(&self, editor: &SceneEditorState) -> bool {
        editor.open && !editor.close_requested && !editor.new_scene_dialog_open
            && !editor.scene_transition_in_progress && editor.pending_scene_transition.is_none()
            && !editor.unsaved_changes_confirmation_open() && !editor.save_requested && !self.session.saving
            && self.sidebars.as_ref().is_none_or(|state| state.scene_tree_visible())
            && self.search.as_ref().is_none_or(|state| !state.is_open())
            && self.settings.as_ref().is_none_or(|state| !state.open && !state.owns_mouse_this_frame)
            && self.folders.as_ref().is_none_or(|state| state.dialog.is_none())
            && self.deletion.as_ref().is_none_or(|state| !state.busy())
            && self.conflict.as_ref().is_none_or(|state| !state.modal_open())
            && self.drag.as_ref().is_none_or(|state| !state.blocks_other_mouse() && state.press.is_none())
            && self.layout.as_ref().is_none_or(|state| state.content_shown() && state.drag.is_none() && !state.owns_mouse_this_frame)
            && self.active.as_ref().is_none_or(|state| state.entity.is_none())
            && self.scrub.as_ref().is_none_or(|state| state.entity.is_none())
            && self.asset_menu.as_ref().is_none_or(|state| !state.owns_mouse())
            && self.tab_menu.as_ref().is_none_or(|state| !state.owns_mouse())
            && self.movement.as_ref().is_none_or(|state| !state.owns_mouse())
            && self.subscene_move.as_ref().is_none_or(|state| !state.owns_mouse())
            && self.multi.as_ref().is_none_or(|state| !state.owns_mouse())
            && self.batch.as_ref().is_none_or(|state| !state.busy())
            && self.objects.as_ref().is_none_or(|state| state.accepts_commands())
            && self.courtyards.as_ref().is_none_or(|state| !state.operation_pending() && !state.visual_sync_pending())
            && self.terrains.as_ref().is_none_or(|state| !state.busy())
            && self.subscenes.as_ref().is_none_or(|state| !state.busy())
            && self.spatial.as_ref().is_none_or(|state| !state.owns_mouse())
            && self.domain.as_ref().is_none_or(|state| !state.busy() && !state.text_input_active && !state.owns_mouse())
            && self.water_stroke.as_ref().is_none_or(|state| !state.active)
            && self.water_network.as_ref().is_none_or(|state| !state.dragging())
            && self.vegetation_stroke.as_ref().is_none_or(|state| !state.active)
            && self.windows.single().is_ok_and(|(_, window)| window.focused)
    }

    fn composing(&self) -> bool {
        self.text
            .as_ref()
            .is_some_and(|state| state.block_shortcuts)
    }

    fn blank_tree_target(&self, editor: &SceneEditorState, over: impl Fn(Entity, &RelativeCursorPosition) -> bool) -> Option<MenuTarget> {
        let (row, layout, cursor) = self.tree.single().ok()?;
        if layout.is_empty() || !over(row, cursor)
            || self.tree_content.iter().any(|(entity, layout, cursor)| !layout.is_empty() && over(entity, cursor))
        {
            return None; // 行内按钮和分类标题也占用正文，只有正文之外是空白。
        }
        let draft = self.session.draft.as_ref()?;
        let object = SceneObjectTarget {
            scene_id: draft.scene_id.clone(), revision: self.session.revision,
            key: SceneObjectKey::PlacementTreeRoot, name: String::new(),
            hidden: false, locked: false, copyable: false,
        };
        object.current(editor, &self.session).then_some(MenuTarget::author(row, object))
    }
}

pub(super) type MenuRows = (Entity, &'static SceneObjectRow, Option<&'static AssetSlot>, &'static Node, &'static UiInteraction);

#[derive(SystemParam)]
pub(super) struct SceneTreePress<'w, 's> {
    input: MessageReader<'w, 's, PointerInput>,
    hit: feathrise_editor_ui::UiPointerHit<'w, 's>,
    parents: Query<'w, 's, &'static ChildOf>,
    controls: Query<'w, 's, Has<bevy::ui::InteractionDisabled>, With<UiInteraction>>,
}

pub(super) fn valid_target<F: QueryFilter>(
    target: &MenuTarget,
    editor: &SceneEditorState,
    context: &MenuContext,
    rows: &Query<MenuRows, F>,
) -> bool {
    match target {
        MenuTarget::Cinematic { row, revision, path, stamp } => context.cinematic_enabled(editor)
            && rows.get(*row).is_ok_and(|(_, _, _, node, _)| node.display != Display::None)
            && context.cinematic_row(*row, editor) == Some((*revision, path.as_path(), *stamp)),
        MenuTarget::Asset { row, binding, branch, focus, file, node, objects, selected } => context.asset_enabled(editor)
            && selected.as_ref().is_none_or(|s| context.asset.state().is_some_and(|tree|
                tree.pending_selection.is_none() && tree.queued_toggles.is_empty()
                && std::sync::Arc::ptr_eq(&tree.selected_rows, &s.rows))
                && s.rename.is_none_or(|revision| context.asset.selection.as_deref()
                    .is_some_and(|pick| !pick.projecting && pick.revision == revision)))
            && objects.as_ref().is_none_or(|cmd|
                context.object_menu.as_deref().and_then(|menu| menu.0.as_ref()) == Some(&cmd.0)
                && cmd.1.as_ref().is_none_or(|item| context.object_rows.get(*row).ok() == Some(item)))
            && file.as_ref().is_none_or(|file| context.asset.file_binding_matches(file))
            && node.is_none_or(|expected| context.browser.as_deref()
                .and_then(|browser| context.asset.socket_target(browser, binding.1)) == Some(expected))
            && context.asset.menu_row(*binding) && (!branch || context.asset.menu_branch(*binding))
            && (!focus || context.asset.menu_focus(*binding))
            && rows.get(*row).is_ok_and(|(_, _, slot, node, _)| node.display != Display::None
                && slot.and_then(AssetSlot::identity) == Some(*binding)),
        MenuTarget::BranchOnly { row, branch } => context.enabled(editor)
            && rows.get(*row).is_ok_and(|(_, _, _, node, _)| node.display != Display::None)
            && context.scene_branch(*row, editor) == Some(*branch),
        MenuTarget::Author { source, branch } | MenuTarget::Batch { source, branch, .. } => {
            let SceneMenuRow { row, object } = source;
            context.enabled(editor)
                && (rows.get(*row).is_ok_and(|(entity, row, _, node, _)| {
                    context.author_row(entity, row, node, editor) == Some(object)
                        && branch.is_none_or(|b| context.scene_branch(entity, editor) == Some(b))
                }) || matches!(object.key, SceneObjectKey::PlacementTreeRoot)
                    && object.current(editor, &context.session)
                    && context.tree.get(*row).is_ok_and(|(_, layout, _)| !layout.is_empty()))
        }
    }
}


pub(super) fn control_menu(
    context: MenuContext,
    mut press: SceneTreePress,
    mut editor: ResMut<SceneEditorState>,
    mouse: Res<ButtonInput<MouseButton>>,
    mut keyboard: ResMut<ButtonInput<KeyCode>>,
    guard: Res<SceneEditorNumericScrubMouseGuard>,
    rows: Query<MenuRows>,
    actions: Query<(&MenuButton, &UiInteraction, Ref<EditorButtonClick>, &Node, Option<&SubmenuItem>)>,
    panels: Query<(&Node, &RelativeCursorPosition, Has<SubmenuPopup>), Or<(With<Popup>, With<SubmenuPopup>)>>,
    rename_buttons: Query<
        (&UiInteraction, Ref<EditorButtonClick>, Has<RenameConfirm>, Has<RenameCancel>),
        Or<(With<RenameConfirm>, With<RenameCancel>)>,
    >,
    fields: Query<&UiInteraction, With<RenameField>>,
    mut inputs: Query<(Entity, &mut EditableText), With<RenameInput>>,
    mut focus: ResMut<InputFocus>,
    mut menu: ResMut<SceneContextMenuState>,
    (eye, asset_eyes, preview): (Option<Res<TreeEyePress>>, Option<Res<AssetTreeEyes>>, Option<Res<AssetPreviewState>>),
) {
    let window = context.windows.single().ok();
    let origin = crate::ui::gltf_browser::tree_press_location(&mut press.input, PointerButton::Secondary, window.map(|(id, _)| id));
    let had_menu = menu.target.is_some();
    menu.bypass_change_detection().captured_this_frame = had_menu;
    if !had_menu && !mouse.just_pressed(MouseButton::Right) {
        return;
    }
    let escape = keyboard.just_pressed(KeyCode::Escape) && !(menu.renaming && context.composing());
    let is_scene = context.enabled(&editor);
    let is_asset = context.asset_enabled(&editor);
    let cinematic_enabled = context.cinematic_enabled(&editor);
    let close = !(is_scene || is_asset || cinematic_enabled)
        || keyboard.just_pressed(KeyCode::F12)
        || had_menu
            && (escape
                || mouse.just_pressed(MouseButton::Right)
                || mouse.just_pressed(MouseButton::Middle)
                || !menu
                    .target
                    .as_ref()
                    .is_some_and(|target| valid_target(target, &editor, &context, &rows)));
    if close {
        menu.target = None;
        menu.renaming = false;
        menu.set_submenu(None);
        if inputs.iter().any(|(entity, _)| focus.get() == Some(entity)) {
            focus.clear();
        }
        if keyboard.just_pressed(KeyCode::Escape) && had_menu {
            keyboard.clear_just_pressed(KeyCode::Escape);
        }
        if keyboard.just_pressed(KeyCode::F12) {
            menu.captured_this_frame = false;
        }
        return;
    }
    if had_menu {
        if menu.renaming {
            let enter = keyboard.just_pressed(KeyCode::Enter)
                || keyboard.just_pressed(KeyCode::NumpadEnter);
            let confirm = rename_buttons
                .iter()
                .any(|(_, click, confirm, _)| click.is_changed() && click.is_clicked() && confirm);
            let cancel = rename_buttons
                .iter()
                .any(|(_, click, _, cancel)| click.is_changed() && click.is_clicked() && cancel);
            let over_button = rename_buttons.iter().any(|(interaction, _, _, _)| *interaction != UiInteraction::None);
            let editing = fields
                .iter()
                .any(|interaction| *interaction != UiInteraction::None);
            if cancel || mouse.just_pressed(MouseButton::Left) && !over_button && !editing {
                menu.target = None;
                menu.renaming = false;
                focus.clear();
                return;
            }
            if editing && mouse.just_pressed(MouseButton::Left) {
                if let Ok((entity, _)) = inputs.single() {
                    focus.set(entity, FocusCause::Navigated);
                }
            }
            if (enter || confirm)
                && !context.composing()
                && let Ok((_, input)) = inputs.single()
                && !input.is_composing()
            {
                let mut name = input.value().to_string().trim().to_owned();
                let action = menu.name_action.unwrap_or(SceneMenuAction::Rename);
                if action == SceneMenuAction::NewSocket {
                    use feathrise_scene_content::sockets;
                    if !name.starts_with(sockets::PREFIX) { name.insert_str(0, sockets::PREFIX); }
                    if !sockets::valid(&name) {
                        editor.status = "请输入有效的 Socket_ 挂点名称".into();
                        return;
                    }
                }
                if name.is_empty() && !matches!(action, SceneMenuAction::Rename | SceneMenuAction::BatchMoveFolder) {
                    editor.status = "名称不能为空".into();
                    return;
                }
                if action != SceneMenuAction::BatchMoveFolder
                    && let Some(source) = menu.target.as_ref().and_then(MenuTarget::source)
                    && let Err(error) = source.object.validate_name(&name)
                {
                    editor.status = error.into();
                    return;
                }
                let target = menu.target.take().unwrap();
                menu.queued = Some((target, action, MenuArgument::Name(name)));
                menu.renaming = false;
                focus.clear();
                keyboard.clear_just_pressed(KeyCode::Enter);
                keyboard.clear_just_pressed(KeyCode::NumpadEnter);
            }
            return;
        }
        // 点开的植被子菜单保持展开，鼠标移到下方预设时可以斜穿主菜单。
        if menu.submenu != Some(SceneMenuAction::FillVegetation)
            && let Some(action) = actions.iter().find_map(|(button, interaction, _, node, side)| {
                (side.is_none() && node.display != Display::None && *interaction != UiInteraction::None).then_some(button.0)
            })
        {
            let target = menu.target.as_ref().unwrap();
            let open = action == SceneMenuAction::NewGlbContent && target.allows(action)
                && menu.shows_action(target, action, &context.session, None);
            menu.set_submenu(open.then_some(action));
        } // 越过两个面板的边框时保留展开。悬停其他主菜单命令才收起。
        let target = menu.target.as_ref().unwrap();
        let clicked = actions.iter().find_map(|(button, _, click, node, item)| {
            let action = button.0;
            (node.display != Display::None && click.is_changed() && click.is_clicked()
                && target.allows(action) && menu.shows_action(target, action, &context.session, item)
                && match item {
                    Some(SubmenuItem::VegetationPreset(preset)) => preset.as_ref()
                        .is_some_and(|preset| preset.current(context.presets.as_deref())),
                    _ => true,
                })
                .then_some((action, item))
        });
        if let Some((action, item)) = clicked {
            // 菜单项按住只显示反馈，完整动作在同一项内松开并复核冻结目标后登记。
            if item.is_none() && action.opens_submenu() {
                // 填充植被只在此处点击展开，保留右键冻结的地表作者行。
                menu.set_submenu(Some(action));
            } else if action.requests_name() && !matches!(target, MenuTarget::Cinematic { .. })
                && !matches!(item, Some(SubmenuItem::Socket(_))) {
                if let Ok((entity, mut input)) = inputs.single_mut() {
                    let initial = match (action, target.source().map(|source| &source.object)) {
                        (SceneMenuAction::Rename, Some(object)) => object.name.as_str(),
                        (SceneMenuAction::RenameSourceNode, Some(SceneObjectTarget {
                            key: SceneObjectKey::Placement { mesh: Some(mesh), .. }, ..
                        })) => mesh.node_path.last().map_or("", String::as_str),
                        _ => "",
                    };
                    set_name(&mut input, initial);
                    focus.set(entity, FocusCause::Navigated);
                    menu.renaming = true;
                    menu.set_submenu(None);
                    menu.reset_scroll = true;
                    menu.name_action = Some(action);
                }
            } else {
                let argument = match item {
                    Some(SubmenuItem::Socket(name)) => MenuArgument::Name((*name).into()),
                    Some(SubmenuItem::VegetationPreset(Some(preset))) => MenuArgument::VegetationPreset(preset.clone()),
                    _ => MenuArgument::None,
                };
                let target = menu.target.take().unwrap();
                menu.queued = Some((target, action, argument));
                menu.set_submenu(None);
                focus.clear();
            }
        } else if mouse.just_pressed(MouseButton::Left)
            && !panels.iter().any(|(node, cursor, side)| {
                node.display != Display::None && (!side || menu.submenu.is_some()) && cursor.cursor_over()
            })
            && actions.iter().all(|(_, interaction, _, node, side)| {
                *interaction == UiInteraction::None || node.display == Display::None || side.is_some() && menu.submenu.is_none()
            })
        {
            menu.target = None; // 外部按下只关闭；不能提前吞掉菜单项等待松开的手势。
            menu.set_submenu(None);
        }
        return;
    }
    if guard.blocked()
        || context.composing()
        || eye.as_ref().is_some_and(|press| press.captured())
        || menu.queued.is_some()
        || mouse.any_pressed([MouseButton::Left, MouseButton::Middle])
        || [MouseButton::Left, MouseButton::Middle]
            .into_iter()
            .any(|key| mouse.just_released(key))
    {
        return;
    }
    let Some((_, window)) = window else { return; };
    let bound = |(entity, row, slot, node, _): (Entity, &SceneObjectRow, Option<&AssetSlot>, &Node, &UiInteraction)| {
        if node.display == Display::None { return None; }
        if is_asset {
            let binding = slot.and_then(AssetSlot::identity).filter(|binding| context.asset.menu_row(*binding))?;
            let selected = context.asset.state().and_then(|tree| {
                let rows = context.asset.multi_selection()?;
                let pick = context.asset.selection.as_deref();
                let all = pick.is_some_and(|pick| pick.explicit_all);
                // 视口按所属节点高亮，精简树可能已隐藏命中的网格行。显隐命令仍只认原始行。
                let raw = !all && rows.binary_search(&binding.1).is_ok();
                if !raw {
                    let row = tree.search_index()?.get(binding.1)?;
                    if row.content_item().is_none() || !tree.row_selected(binding.1, row, pick?, &tree.selected.as_ref()?.absolute) {
                        return None;
                    }
                }
                let visibility = raw && asset_eyes.as_deref().zip(preview.as_deref())
                    .is_some_and(|(eyes, preview)| eyes.selection_available(&context.asset, preview, &rows));
                let rename = pick.filter(|pick| (all || pick.visible_count().is_some())
                    && context.asset.path().is_some() && context.asset.freeze_file().is_some()
                    && context.asset.animation.as_deref().and_then(|state| state.current())
                        .is_some_and(|session| pick.projection_matches(&session.document))).map(|pick| pick.revision);
                (visibility || rename.is_some()).then_some(AssetSelection { rows, visibility, rename })
            });
            let branch = context.asset.menu_branch(binding);
            let node = context.browser.as_deref().filter(|_| selected.is_none())
                .and_then(|browser| context.asset.socket_target(browser, binding.1));
            let file = if node.is_some() { context.asset.freeze_file() } else { context.asset.menu_file(binding.1) };
            let focus = context.asset.menu_focus(binding);
            let objects = context.object_menu.as_deref().and_then(|m| m.0.as_ref()).and_then(|ctx| {
                let current = context.asset.freeze_file()?;
                if ctx.tab != current.tab || current.asset_root.join(current.path) != ctx.path { return None; }
                if binding.1 == usize::MAX { return Some(GlbObjectCommand(ctx.clone(), None)); }
                let row = context.object_rows.get(entity).ok()?;
                (row.path == ctx.path && row.item.kind == feathrise_editor_animation_model::data::ContentKind::Node)
                    .then(|| GlbObjectCommand(ctx.clone(), Some(row.clone())))
            });
            return (selected.is_some() || branch || file.is_some() || focus || objects.is_some())
                .then_some(MenuTarget::Asset { row: entity, binding, branch, focus, selected, file, node, objects });
        }
        if cinematic_enabled && let Some((revision, path, stamp)) = context.cinematic_row(entity, &editor) {
            return Some(MenuTarget::Cinematic { row: entity, revision, path: path.to_owned(), stamp });
        }
        if !is_scene { return None; }
        let browser = context.browser.as_deref();
        let branch = context.scene_branch(entity, &editor);
        let Some(object) = context.author_row(entity, row, node, &editor) else {
            // 资源分组、骨骼等只有目录身份，不能借用所属摆放的删除或变换操作。
            return Some(MenuTarget::BranchOnly { row: entity, branch: branch? });
        };
        let source = SceneMenuRow { row: entity, object: object.clone() };
        if let (Some(selection), Some(browser)) = (context.multi.as_deref(), browser)
            && let Some(target) = super::batch::target_from_selection(object, selection, browser, &context.session)
        {
            return Some(MenuTarget::Batch { source, branch, target });
        }
        Some(MenuTarget::Author { source, branch })
    };
    let target = if let Some(origin) = &origin {
        // 真实按下与后续移动可能同帧到达。两种标签都按原按下点检查裁剪、遮挡并定位菜单。
        let tree = context.tree.single().ok().map(|(entity, _, _)| entity);
        let within = tree.is_some_and(|tree| press.hit.contains(origin, tree))
            || rows.iter().any(|(entity, row, slot, _, _)| (row.0.is_some() || context.glb_rows.contains(entity) || slot.and_then(AssetSlot::identity).is_some()
                || cinematic_enabled && context.cinematic_row(entity, &editor).is_some()) && press.hit.contains(origin, entity));
        if !within { return; }
        let owner = |entity| {
            if Some(entity) == tree { return Some(entity); }
            // 文字命中归到最近交互控件，独立的眼睛和锁仍占用自己的区域。
            let control = std::iter::once(entity).chain(press.parents.iter_ancestors(entity)).find(|&e| press.controls.contains(e))?;
            (rows.contains(control) && press.controls.get(control).is_ok_and(|disabled| !disabled)).then_some(control)
        };
        let Some(entity) = press.hit.target_at(origin, |e| owner(e).is_some()).and_then(owner) else { return; };
        if Some(entity) == tree && is_scene && !is_asset {
            context.blank_tree_target(&editor, |e, _| press.hit.contains(origin, e))
        } else { rows.get(entity).ok().and_then(bound) }
    } else {
        rows.iter().filter(|row| *row.4 == UiInteraction::Hovered).find_map(bound)
            .or_else(|| if is_scene && !is_asset { context.blank_tree_target(&editor, |_, cursor| cursor.cursor_over()) } else { None })
    };
    let cursor = origin.as_ref().map(|press| press.position * window.scale_factor()).or_else(|| window.physical_cursor_position());
    let Some(cursor) = cursor else { return; };
    let Some(target) = target else { return; };
    if target.source().is_some_and(|source| matches!(source.object.key, SceneObjectKey::AuthorCategory(_))) {
        return; // 固定分类的操作由它的三个行内按钮提供。
    }
    let Ok((root, transform)) = context.roots.single() else {
        return;
    };
    let Some(anchor) = super::super::asset_context_menu::helpers::logical_anchor(
        cursor,
        Rect::from_center_size(transform.translation, root.size()),
        root.inverse_scale_factor(),
    ) else {
        return;
    };
    menu.anchor = anchor;
    menu.target = Some(target);
    menu.set_submenu(None);
    menu.reset_scroll = true;
    menu.captured_this_frame = true;
    focus.clear(); // 菜单持有输入时让后台文本框失焦。
}

/// 双击只认两次共用按钮系统已验收的同一行释放；空白或子按钮不会产出行点击。
pub(super) fn queue_tree_double_click(
    mut contexts: ParamSet<(MenuContext, crate::ui::asset_preview::gltf_tree::TreeInput)>,
    editor: Res<SceneEditorState>,
    mouse: Res<ButtonInput<MouseButton>>,
    keyboard: Res<ButtonInput<KeyCode>>,
    time: Res<Time<Real>>,
    mut scroll: MessageReader<MouseWheel>,
    guard: Res<SceneEditorNumericScrubMouseGuard>,
    mut rows: Query<(Entity, Option<&SceneObjectRow>, &Node, &mut EditorButtonClick,
        Option<&crate::ui::asset_preview::gltf_tree::Slot>, Option<&feathrise_editor_animation_model::request::GlbTreeRow>),
        (Changed<EditorButtonClick>, Or<(With<SceneObjectRow>, With<SceneEditorGltfBrowserRow>)>)>,
    mut menu: ResMut<SceneContextMenuState>,
    mut animation: MessageWriter<OpenSceneAnimation>,
    mut files: Option<ResMut<Messages<OpenManagedFile>>>,
) {
    let scrolled = !scroll.is_empty();
    scroll.clear();
    if !mouse.just_released(MouseButton::Left) && menu.last_tree_click.is_none() && !menu.tree_focus_queued {
        return;
    }
    let other_buttons = [MouseButton::Right, MouseButton::Middle];
    let context = contexts.p0();
    let central_glb = context.asset.path().is_some();
    let objects_enabled = if central_glb { context.asset_enabled(&editor) } else { context.enabled(&editor) };
    let files_enabled = files.is_some() && context.cinematic_enabled(&editor);
    let interrupted = scrolled || guard.blocked() || menu.owns_mouse() || context.composing()
        || !(objects_enabled || files_enabled)
        || mouse.any_pressed(other_buttons) || other_buttons.into_iter().any(|button| mouse.just_released(button))
        || keyboard.any_just_pressed([KeyCode::Escape, KeyCode::F12])
        || keyboard.any_pressed([
            KeyCode::ShiftLeft, KeyCode::ShiftRight, KeyCode::ControlLeft, KeyCode::ControlRight,
            KeyCode::AltLeft, KeyCode::AltRight, KeyCode::SuperLeft, KeyCode::SuperRight,
        ]);
    if menu.tree_focus_queued && (interrupted || !objects_enabled || mouse.just_pressed(MouseButton::Left)) {
        menu.queued = None; // 已开始的新手势优先，旧双击不能在下一静默帧再抢镜头。
        menu.tree_focus_queued = false;
    }
    let seconds = time.elapsed_secs_f64();
    if interrupted || menu.queued.is_some() {
        menu.bypass_change_detection().last_tree_click = None;
        return;
    }
    if !mouse.just_released(MouseButton::Left) || mouse.pressed(MouseButton::Left) {
        if menu.last_tree_click.as_ref().is_some_and(|(_, then)| seconds - then > TREE_DOUBLE_CLICK_SECONDS) {
            menu.bypass_change_detection().last_tree_click = None;
        }
        return;
    }
    let previous = menu.bypass_change_detection().last_tree_click.take();
    let Some((target, mut click, slot)) = rows.iter_mut().find_map(|(row, binding, node, click, slot, source)| {
        if !click.is_clicked() || node.display == Display::None { return None; }
        if files_enabled && let Some((revision, path, _)) = context.cinematic_row(row, &editor)
        {
            return Some((TreeClickTarget::Cinematic { row, revision, path: path.to_owned() }, click, slot));
        }
        if !objects_enabled { return None; }
        if central_glb {
            let binding = slot?.identity().filter(|binding| context.asset.menu_row(*binding))?;
            let clip = source.filter(|s| s.item.kind == feathrise_editor_animation_model::data::ContentKind::Animation).cloned();
            if clip.is_none() && !context.asset.menu_focus(binding) { return None; }
            return Some((TreeClickTarget::Asset { row, binding, clip }, click, slot));
        }
        let object = current_row_target(binding?, node, context.glb_rows.get(row).ok(), context.browser.as_deref(), &editor, &context.session)?;
        (matches!(object.key, SceneObjectKey::MainSceneAnimation(_) | SceneObjectKey::MainFileAnimation(_))
            || object.allows(SceneMenuAction::Focus) || (matches!(object.key, SceneObjectKey::SourceGlbAnimation { .. })
                    && object.allows(SceneMenuAction::EditSourceGlbAnimation)))
            .then(|| (TreeClickTarget::Scene(SceneMenuRow { row, object: object.clone() }), click, slot))
    }) else { return; };
    if previous.is_some_and(|(first, then)| first == target
        && (0.0..=TREE_DOUBLE_CLICK_SECONDS).contains(&(seconds - then))) {
        click.invalidate(); // 双击接管第二次释放，避免同一释放同时触发单击选择。
        match target {
            TreeClickTarget::Cinematic { path, .. } => {
                if let Some(files) = files.as_deref_mut() { files.write(OpenManagedFile { path }); }
            }
            TreeClickTarget::Asset { clip: Some(source), .. } => {
                if let Some(slot) = slot { contexts.p1().open_clip(slot, &source); }
            }
            TreeClickTarget::Scene(source) if matches!(source.object.key, SceneObjectKey::MainSceneAnimation(_) | SceneObjectKey::MainFileAnimation(_) | SceneObjectKey::SourceGlbAnimation { .. }) => {
                animation.write(OpenSceneAnimation(source.object));
            }
            TreeClickTarget::Scene(source) => menu.queue_focus(MenuTarget::Author { source, branch: None }),
            TreeClickTarget::Asset { row, binding, clip: None } => menu.queue_focus(MenuTarget::Asset {
                row, binding, branch: false, focus: true, selected: None, file: None, node: None, objects: None,
            }),
        }
    } else {
        menu.bypass_change_detection().last_tree_click = Some((target, seconds));
    }
}

impl SceneContextMenuState {
    fn queue_focus(&mut self, target: MenuTarget) {
        self.queued = Some((target, SceneMenuAction::Focus, MenuArgument::None));
        self.tree_focus_queued = true;
    }
}

/// 原位替换保留官方已经同步的字体、字号和布局代次；重建EditableText会令再次打开的中文消失。
pub(super) fn set_name(input: &mut EditableText, name: &str) {
    input.clear();
    input.editor.set_text(name);
    input.queue_edit(bevy::text::TextEdit::TextEnd(false));
}

pub(super) fn dispatch(
    context: MenuContext,
    mut editor: ResMut<SceneEditorState>,
    mouse: Res<ButtonInput<MouseButton>>,
    keyboard: Res<ButtonInput<KeyCode>>,
    guard: Res<SceneEditorNumericScrubMouseGuard>,
    rows: Query<MenuRows>,
    mut menu: ResMut<SceneContextMenuState>,
    mut branch_actions: MessageWriter<BranchCommand>,
    mut object_commands: Option<ResMut<Messages<GlbObjectCommand>>>,
    (mut open_files, mut file_commands): (Option<ResMut<Messages<OpenManagedFile>>>,
        Option<ResMut<Messages<FileManagerCommand>>>),
) {
    if menu.ready.is_some() {
        menu.ready = None;
    }
    if menu.vegetation_fill_ready.is_some() { menu.vegetation_fill_ready = None; }
    if menu.asset_ready.is_some() { menu.asset_ready = None; }
    if menu.socket_ready.is_some() { menu.socket_ready = None; }
    if menu.asset_focus_ready.is_some() { menu.asset_focus_ready = None; }
    if menu.batch_ready.is_some() { menu.batch_ready = None; }
    if menu.asset_batch_ready.is_some() { menu.asset_batch_ready = None; }
    let Some((target, _, _)) = menu.queued.as_ref() else {
        return;
    };
    if (editor.save_requested || context.session.saving)
        && matches!(menu.queued.as_ref(), Some((MenuTarget::Author { .. }, action, _)) if action.is_source_glb_open())
    {
        editor.status = "场景正在保存，请等待完成后再编辑源 GLB".into();
        menu.queued = None;
        menu.tree_focus_queued = false;
        return;
    }
    if !valid_target(target, &editor, &context, &rows)
        || keyboard.any_just_pressed([KeyCode::Escape, KeyCode::F12])
        || mouse.any_just_pressed([MouseButton::Right, MouseButton::Middle])
    {
        menu.queued = None;
        menu.tree_focus_queued = false;
        return;
    }
    if guard.blocked()
        || context.composing()
        || mouse.any_pressed([MouseButton::Left, MouseButton::Right, MouseButton::Middle])
        || [MouseButton::Left, MouseButton::Right, MouseButton::Middle]
            .into_iter()
            .any(|key| mouse.just_released(key))
    {
        return;
    }
    let (target, action, argument) = menu.queued.take().unwrap();
    menu.tree_focus_queued = false;
    if action == SceneMenuAction::FillVegetation {
        if let (MenuTarget::Author { source, .. }, MenuArgument::VegetationPreset(preset)) = (target, argument)
            && source.object.allows(action) && preset.current(context.presets.as_deref())
        {
            menu.vegetation_fill_ready = Some((source.object, preset));
        }
        return;
    }
    let name = match argument {
        MenuArgument::Name(name) => name,
        _ => String::new(),
    };
    if let Some(operation) = action.branch_operation() {
        let Some(subject) = target.branch() else { return; };
        branch_actions.write(BranchCommand { subject, operation });
        return;
    }
    match target {
        MenuTarget::Cinematic { path, stamp, .. } => match action {
            SceneMenuAction::OpenCinematic => {
                if let Some(open_files) = open_files.as_deref_mut() { open_files.write(OpenManagedFile { path }); }
            }
            SceneMenuAction::Rename | SceneMenuAction::Delete => {
                // 同一文件事务使用打开菜单时的文件戳，统一处理草稿、重名、确认和回收。
                if let Some(commands) = file_commands.as_deref_mut() {
                    let directory = path.parent().map(Path::to_owned);
                    let action = if action == SceneMenuAction::Rename { FileAction::Rename } else { FileAction::Delete };
                    commands.write(FileManagerCommand { action, path: directory, sources: FileSources::single(path, stamp) });
                }
            }
            _ => {}
        },
        MenuTarget::Author { source, .. } => menu.ready = Some(SceneObjectRequest { target: source.object, action, name }),
        MenuTarget::Batch { target, .. } if target.current(&editor, &context.session) => {
            menu.batch_ready = Some((target, action, name));
        }
        MenuTarget::Asset { objects: Some(command), .. }
            if matches!(action, SceneMenuAction::CopyGlbObjects | SceneMenuAction::PasteGlbObjects) => {
            if let Some(commands) = object_commands.as_deref_mut() { commands.write(command); }
        }
        MenuTarget::Asset { binding, focus: true, .. } if action == SceneMenuAction::Focus => {
            menu.asset_focus_ready = Some(binding);
        }
        MenuTarget::Asset { file: Some(file), node: Some((index, _)), .. }
            if matches!(action, SceneMenuAction::NewSocket | SceneMenuAction::DeleteSocket) => {
            menu.socket_ready = Some((file, index, action, name));
        }
        MenuTarget::Asset { file: Some(file), .. } if action.is_asset_creation()
            || matches!(action, SceneMenuAction::EditInBlender | SceneMenuAction::CleanUnusedMaterials) => {
            menu.asset_ready = Some((file, action));
        }
        MenuTarget::Asset { binding, selected: Some(selected), .. } => {
            menu.asset_batch_ready = Some((binding, selected, action));
        }
        MenuTarget::Batch { .. } | MenuTarget::Asset { .. } | MenuTarget::BranchOnly { .. } => {}
    }
}

/// 选择门可能撤回刚派发的命令，必须在 select_target 之后读取本帧唯一有效行。
pub(super) fn publish_domain_menu(
    menu: Res<SceneContextMenuState>,
    editor: Res<SceneEditorState>,
    session: Res<EditorAuthoringSession>,
    domain: Option<ResMut<feathrise_editor_domain_api::scene_interaction::SceneInteractionState>>,
) {
    use feathrise_editor_domain_api::scene_interaction::{DomainMenuAction, DomainMenuRequest};
    let Some(mut domain) = domain else { return; };
    if domain.menu_request.is_some() { domain.menu_request = None; }
    let Some(request) = &menu.ready else { return; };
    let SceneObjectKey::Domain { kind, id, .. } = &request.target.key else { return; };
    if !request.target.current(&editor, &session) || !request.target.domain_current(Some(&domain))
        || !request.target.allows(request.action) {
        return;
    }
    let action = match request.action {
        SceneMenuAction::Rename => DomainMenuAction::Rename,
        SceneMenuAction::Copy => DomainMenuAction::Copy,
        SceneMenuAction::Delete => DomainMenuAction::Delete,
        SceneMenuAction::Visibility => DomainMenuAction::Visibility,
        SceneMenuAction::Lock => DomainMenuAction::Lock,
        _ => return,
    };
    let Some(identity) = session.draft.as_ref().and_then(|draft| domain.identity_for(draft)) else {
        return;
    };
    domain.menu_request = Some(DomainMenuRequest {
        identity, revision: request.target.revision, kind: *kind, id: id.clone(), action,
        name: request.name.clone(), hidden: request.target.hidden, locked: request.target.locked,
    });
}

/// 主 GLB 的网格、灯具和风区共用作者摆放命令，由同一次场景保存写入主文件。
pub(super) fn queue_main_glb_shape(
    menu: Res<SceneContextMenuState>,
    mut editor: ResMut<SceneEditorState>,
    session: Res<EditorAuthoringSession>,
    viewport: Option<Res<crate::resources::SceneEditorViewportState>>,
    mut shapes: ResMut<crate::authoring::basic_shapes::BasicShapeState>,
) {
    let Some(request) = menu.ready.as_ref().filter(|request| {
        (request.action.is_glb_shape() || request.action.is_effect_creation()) && request.target.key == SceneObjectKey::MainSceneGlb
            && request.target.current(&editor, &session)
            && request.target.menu_has(request.action, &session)
    }) else { return; };
    if shapes.creation_request.is_some() { return; }
    let light = request.action.light_shape();
    let plane = request.action == SceneMenuAction::NewGlbPlane;
    let position = if request.action.is_effect_creation() {
        viewport.as_deref().map_or(Vec3::ZERO, |viewport| viewport.scene_center) + Vec3::Y * 2.0
    } else if plane {
        // 平面沿用场景中心，需要已经建立的视口。
        let Some(viewport) = viewport else {
            editor.status = "场景视口尚未就绪，请稍后新建平面".into();
            return;
        };
        viewport.scene_center
    } else {
        // 主 GLB 局部原点与场景原点重合，显式坐标创建使用固定高度。
        Vec3::ZERO
    };
    let target = if let Some(shape) = light {
        crate::authoring::local_lights::new(shape)
    } else if request.action == SceneMenuAction::NewWindZone {
        crate::authoring::wind_zones::new()
    } else { crate::ui::terrain_objects::tree_shape_target(plane) };
    match target {
        Ok(target) => {
            shapes.creation_request = Some(crate::authoring::basic_shapes::CuboidCreationRequest {
                layer: Default::default(), target, position: Some(position),
            });
            // 消费发生在下一输入帧，换场景或修订后原创建槽会拒绝旧请求。
            shapes.creation_identity = Some((request.target.scene_id.clone(), request.target.revision));
        }
        Err(error) => editor.status = error,
    }
}

pub(super) fn boundary_action(
    menu: Res<SceneContextMenuState>,
    mut editor: ResMut<SceneEditorState>,
    mut cursor_hit: ResMut<SceneCursorHit>,
    mut session: ResMut<EditorAuthoringSession>,
    edit: Option<ResMut<crate::authoring::BoundaryEditState>>,
    mut view: crate::authoring::boundary::placement::BoundaryView,
    mut ground: Option<ResMut<crate::viewport::vegetation_ground::VegetationGroundCursor>>,
) {
    let (Some(request), Some(mut edit)) = (menu.ready.as_ref(), edit) else { return; };
    let target = &request.target;
    if !matches!((request.action, &target.key),
        (SceneMenuAction::NewBoundary, SceneObjectKey::MainSceneGlb)
        | (SceneMenuAction::Delete, SceneObjectKey::Boundary { .. }))
        || !target.allows(request.action) || !target.menu_has(request.action, &session)
    {
        return;
    }
    if request.action == SceneMenuAction::NewBoundary && target.current(&editor, &session) {
        view.create(&mut editor, &mut session, &mut edit);
        return;
    }
    let (SceneMenuAction::Delete, SceneObjectKey::Boundary { index, .. }) = (request.action, &target.key)
        else { return; };
    if edit.sketch.as_ref().is_some_and(|sketch| sketch.matches_pending_row(target, &editor, &session)) {
        view.discard_sketch(&mut edit, &mut session, &mut editor, &mut cursor_hit, ground.as_deref_mut());
        editor.status = "已取消放置空气墙".into();
    } else if target.current(&editor, &session) {
        let before = session.draft.as_ref().and_then(|draft| draft.boundaries.as_ref())
            .and_then(|doc| doc.paths.get(*index)).cloned();
        if let Some(before) = before
            && let Err(error) = view.delete_path(&mut session, &mut editor, *index, before)
        {
            editor.status = error;
        }
    }
}


pub(super) fn send_blender_action(
    menu: Res<SceneContextMenuState>,
    editor: Res<SceneEditorState>,
    session: Res<EditorAuthoringSession>,
    mut actions: MessageWriter<BlenderMeshAction>,
    mut main_scenes: MessageWriter<BlenderMainSceneAction>,
) {
    let Some(request) = menu.ready.as_ref().filter(|request| request.action.is_blender()) else {
        return;
    };
    let target = &request.target;
    // 菜单按已呈现的行冻结场景和对象，此处不会跟随后来被选中的另一条记录。
    if !target.current(&editor, &session)
        || !target.allows(request.action)
        || !target.menu_has(request.action, &session)
    {
        return;
    }
    match &target.key {
        SceneObjectKey::MainSceneGlb => {
            main_scenes.write(BlenderMainSceneAction { scene_id: target.scene_id.clone() });
        }
        SceneObjectKey::Placement { id, mesh: None, .. } => {
            actions.write(BlenderMeshAction { scene_id: target.scene_id.clone(), placement_id: id.clone() });
        }
        _ => {}
    }
}

pub(super) fn reveal_glb_file(
    menu: Res<SceneContextMenuState>,
    mut editor: ResMut<SceneEditorState>,
    session: Res<EditorAuthoringSession>,
    files: Res<crate::ui::file_manager::FileManagerState>,
    mut navigation: MessageWriter<crate::ui::file_manager::browser::BrowserNavigate>,
) {
    let Some(request) = menu.ready.as_ref()
        .filter(|request| request.action == SceneMenuAction::RevealGlb && request.target.current(&editor, &session))
    else {
        return;
    };
    let Some(path) = request.target.glb_path(&session) else {
        return;
    };
    match crate::asset_catalog::normalize_asset_reference(path) {
        Ok(path) => {
            navigation.write(crate::ui::file_manager::browser::BrowserNavigate::RevealFile {
                context: files.service_context(),
                path,
            });
        }
        Err(error) => editor.status = error,
    }
}

pub(super) fn new_cinematic(
    menu: Res<SceneContextMenuState>,
    mut editor: ResMut<SceneEditorState>,
    session: Res<EditorAuthoringSession>,
    mut files: MessageWriter<crate::ui::file_manager::FileManagerCommand>,
) {
    if !menu.ready.as_ref().is_some_and(|request| request.action == SceneMenuAction::NewCinematic
        && request.target.allows(request.action) && request.target.current(&editor, &session))
    { return; }
    let Some(draft) = session.draft.as_ref() else { return; };
    // 场景树只决定默认目录，命名、写盘回执和自动打开均由原文件入口处理。
    match crate::authoring::safe_asset_path(&feathrise_editor_core::workspace_asset_root(), draft.folder.trim_end_matches('/')) {
        Ok(path) => { files.write(FileManagerCommand { action: FileAction::NewCinematic, path: Some(path), sources: default() }); }
        Err(error) => editor.status = error,
    }
}
