//! 真实悬停延迟、只读阻塞条件和布局后避让；不注册动作、焦点或鼠标捕获。

use crate::ui::scene_context_menu::SceneObjectAccess;
use feathrise_editor_ui::{UiInteraction, animation_timeline::panel::IconHint};
use bevy::ecs::system::SystemParam;
use bevy::prelude::*;
use bevy::window::PrimaryWindow;
use feathrise_editor_core::EditorSettings;
use feathrise_editor_documents_model::history::components::HistoryAction;
use feathrise_editor_ui::localization::EditorLocale;
use crate::ui::action_availability::history::HistoryKey;

use super::components::*;
use super::helpers::{tooltip_copy, tooltip_position, tooltip_title, unavailable_reason};
use super::resources::EditorTooltipState;
use super::types::TooltipAction;
use crate::authoring::{EditorAuthoringSession, TerrainExternalChangeState};
use crate::components::{
    SceneEditorActionButton, SceneEditorLayoutButton, SceneEditorRoot, SceneEditorSettingsButton,
};
use crate::resources::{
    SceneBrowserState, SceneDeletionTask, SceneEditorNumericScrubMouseGuard, SceneEditorSettingsState,
    SceneEditorState, SceneEditorViewportState,
};
use crate::types::{EditorAction, EditorSettingsAction};
use crate::ui::action_availability::EditorActionInputs;
use crate::ui::vegetation_preset_editor::PresetWorkspaceTab;
use crate::ui::{asset_preview::gltf_tree::{Slot, TreeView}, scene_context_menu::{SceneObjectKey, SceneObjectRow}};

const HOVER_DELAY_SECONDS: f64 = 0.35;

pub(super) fn setup_control_targets(
    mut commands: Commands,
    headers: Query<Entity, Added<TooltipHeader>>,
    text_buttons: Query<(Entity, &HistoryAction), Added<HistoryAction>>,
    children: Query<&Children>,
    timeline: Query<(Entity, &IconHint), Added<IconHint>>,
    buttons: Query<(
        Option<&SceneEditorActionButton>,
        Option<&SceneEditorLayoutButton>,
        Option<&SceneEditorSettingsButton>,
    )>,
) {
    for (entity, action) in &text_buttons {
        let action = match action {
            HistoryAction::Undo => EditorAction::Undo,
            HistoryAction::Redo => EditorAction::Redo,
        };
        commands.entity(entity).insert(EditorTooltipTarget(TooltipAction::Editor(action)));
    }
    for (entity, hint) in &timeline {
        commands.entity(entity).insert(EditorTooltipTarget(TooltipAction::TimelineControl(hint.0)));
    }
    // 顶栏有直接挂载的启动按钮，也有放在工作台布局槽里的保存、历史、设置等按钮。
    // 只在新建顶栏时沿真实层级绑定，避免布局加一层就丢掉快捷键和禁用原因。
    for header in &headers {
        for child in children.iter_descendants(header) {
            let Ok((editor, layout, settings)) = buttons.get(child) else {
                continue;
            };
            let action = editor
                .map(|button| TooltipAction::Editor(button.0))
                .or_else(|| layout.map(|button| TooltipAction::Layout(button.0)))
                .or_else(|| {
                    settings
                        .filter(|button| button.0 == EditorSettingsAction::Open)
                        .map(|_| TooltipAction::Settings)
                });
            if let Some(action) = action {
                commands.entity(child).insert(EditorTooltipTarget(action));
            }
        }
    }
}

#[derive(SystemParam)]
pub(super) struct TooltipContext<'w> {
    editor: Res<'w, SceneEditorState>,
    settings: Res<'w, EditorSettings>,
    availability: EditorActionInputs<'w>,
    guard: Res<'w, SceneEditorNumericScrubMouseGuard>,
    settings_modal: Option<Res<'w, SceneEditorSettingsState>>,
    deletion: Option<Res<'w, SceneDeletionTask>>,
    folders: Option<Res<'w, SceneBrowserState>>,
    conflict: Option<Res<'w, TerrainExternalChangeState>>,
    viewport: Option<Res<'w, SceneEditorViewportState>>,
    mesh_edit: Option<Res<'w, crate::authoring::mesh_edit::MeshEditState>>,
    launch: Option<Res<'w, feathrise_editor_core::ProjectLaunchSettings>>,
    interruption: Option<Res<'w, feathrise_editor_core::ProjectLaunchInterruption>>,
    authoring: Option<Res<'w, EditorAuthoringSession>>,
    asset_tree: TreeView<'w>,
}

impl TooltipContext<'_> {
    fn suppressed(&self) -> bool {
        !self.editor.open
            || self.editor.close_requested
            || self.editor.new_scene_dialog_open
            || self.editor.scene_transition_in_progress
            || self.editor.pending_scene_transition.is_some()
            || self.editor.unsaved_changes_confirmation_open()
            || self
                .settings_modal
                .as_ref()
                .is_some_and(|state| state.open || state.owns_mouse_this_frame)
            || self
                .deletion
                .as_ref()
                .is_some_and(|state| state.confirmation.is_some())
            || self
                .folders
                .as_ref()
                .is_some_and(|state| state.dialog.is_some())
            || self
                .conflict
                .as_ref()
                .is_some_and(|state| state.modal_open())
    }

    fn scene_tree_details(
        &self, row: Option<&SceneObjectRow>, slot: Option<&Slot>,
    ) -> Option<(Option<String>, String)> {
        // 使用已呈现行的稳定绑定，文件名相同或行池已换绑时仍能取到正确来源。
        if let Some(path) = self.asset_tree.path() {
            let (_, raw, ..) = slot?.bound.filter(|(revision, ..)| *revision == self.asset_tree.revision())?;
            let name = self.asset_tree.state().and_then(|tree| tree.full_name(raw)).map(str::to_owned);
            let source = match self.asset_tree.state().and_then(|tree| tree.full_path(raw)) {
                Some(parent) if !parent.is_empty() => format!("{path}\n{parent}"),
                _ => path.to_owned(),
            };
            return Some((name, source));
        }
        let session = self.authoring.as_deref()?;
        let target = row?.0.as_ref().filter(|target| {
            matches!(&target.key, SceneObjectKey::MainSceneGlb | SceneObjectKey::MainSceneAnimation(_)
                | SceneObjectKey::Placement { .. } | SceneObjectKey::SourceGlbAnimation { .. })
                && target.current(&self.editor, session)
        })?;
        let draft = session.draft.as_ref()?;
        let (index, mesh) = match &target.key {
            SceneObjectKey::MainSceneGlb | SceneObjectKey::MainSceneAnimation(_) =>
                return Some((None, draft.placements_path())),
            SceneObjectKey::Placement { index, mesh, .. } => (*index, mesh.as_ref()),
            SceneObjectKey::SourceGlbAnimation { index, .. } => (*index, None),
            _ => return None,
        };
        let record = draft.placements.placements.get(index)?;
        if record.asset_target.is_builtin() || record.asset_path.is_empty() { return None; }
        let path = record.asset_path.as_str();
        let source = match mesh {
            Some(mesh) if !mesh.node_path.is_empty() => format!("{path}\n{}", mesh.node_path.join(" / ")),
            _ => path.to_owned(),
        };
        Some((None, source))
    }
}

pub(super) fn sync_tooltip(
    time: Res<Time<Real>>,
    locale: Option<Res<feathrise_editor_ui::localization::EditorLocale>>,
    context: TooltipContext,
    mouse: Res<ButtonInput<MouseButton>>,
    windows: Query<&Window, With<PrimaryWindow>>,
    targets: Query<(
        Entity,
        &EditorTooltipTarget,
        &UiInteraction,
        &bevy::picking::hover::Hovered,
        Has<bevy::ui::InteractionDisabled>,
        &ComputedNode,
        &InheritedVisibility,
    )>,
    children: Query<&Children>,
    (parents, tree_roots, tree_rows): (Query<&ChildOf>, Query<(), With<crate::ui::gltf_browser::SceneTreeRootRow>>,
        Query<(Option<Ref<SceneObjectRow>>, Option<Ref<Slot>>), Or<(With<SceneObjectRow>, With<Slot>)>>),
    names: Query<(&Text, &bevy::text::TextLayoutInfo, &ComputedNode, &UiGlobalTransform, Option<&bevy::ui::CalculatedClip>),
        (With<SceneTreeName>, Without<TooltipElement>)>,
    mut state: ResMut<EditorTooltipState>,
    mut popups: Query<(&mut Node, &mut Visibility, Option<&mut GlobalZIndex>), (With<TooltipPopup>, With<TooltipElement>)>,
    native: Query<(), With<HistoryAction>>,
    mut history_hint: Local<Option<(HistoryKey, EditorLocale, Option<String>)>>,
    mut texts: Query<(&TooltipText, &mut Text, &mut Node), (With<TooltipElement>, Without<TooltipPopup>)>,
) {
    let Ok((mut popup, mut visibility, layer)) = popups.single_mut() else {
        return;
    };
    let now = time.elapsed_secs_f64();
    if state.scene_id != context.editor.selected_scene_id {
        state.scene_id = context.editor.selected_scene_id.clone();
        state.target = None;
    }
    let suppressed = context.suppressed()
        || windows
            .single()
            .is_ok_and(|window| !window.focused || window.physical_cursor_position().is_none())
        || [MouseButton::Left, MouseButton::Right, MouseButton::Middle]
            .into_iter()
            .any(|button| mouse.pressed(button) || mouse.just_released(button));
    // Interaction来自正式命中系统，尊重前方遮罩与工具条裁切；禁用按钮也可提供只读悬停说明。
    let mut row = None;
    let control = (!suppressed).then(|| targets.iter().find(|target| {
        let (entity, action, interaction, picked, disabled, node, visible) = *target;
        if context.guard.blocked() && !context.availability.in_menu(entity) { return false; }
        // 禁用态清空按钮交互，但 Bevy 仍能拾取其可见区域，只向提示层提供悬停事实。
        let hit = *interaction == UiInteraction::Hovered || (disabled && picked.get());
        if !hit || !visible.get() || node.size().min_element() <= 0. { return false; }
        // 箭头和行尾按钮有自己的说明；仅在正文命中时回退到行名提示。
        if action.0 == TooltipAction::SceneTreeName { row = Some(*target); false } else { true }
    })).flatten();
    let hovered = control.or(row);
    let target = hovered.map(|(entity, ..)| entity);
    if state.target != target {
        *history_hint = None;
        state.target = target;
        state.since = now;
        state.reason = None;
        if popup.display != Display::None {
            popup.display = Display::None;
        }
    }
    let Some((entity, target, ..)) = hovered.filter(|_| now - state.since >= HOVER_DELAY_SECONDS) else {
        if popup.display != Display::None {
            popup.display = Display::None;
        }
        visibility.set_if_neq(Visibility::Hidden);
        return;
    };
    let first_show = popup.display != Display::Flex;
    let name = if target.0 == TooltipAction::SceneTreeName {
        let (row, slot) = tree_rows.get(entity).unwrap_or_default();
        if first_show || row.as_ref().is_some_and(|row| row.is_changed())
            || slot.as_ref().is_some_and(|slot| slot.is_changed())
        {
            state.tree_details = context.scene_tree_details(row.as_deref(), slot.as_deref());
        }
        let details = state.tree_details.as_ref();
        let found = children.iter_descendants(entity).find_map(|child| {
            let (text, layout, node, transform, clip) = names.get(child).ok()?;
            // 使用实际布局与裁剪的物理像素，窄栏或界面倍率变化后不猜字符串宽度。
            let bounds = crate::ui::list_layout::physical_rect(node, transform);
            let width = clip.map_or(bounds.width(), |clip| feathrise_editor_ui::clipped_ui_bounds(clip, bounds).map_or(0., |rect| rect.width()));
            (!text.is_empty() && (details.is_some() || layout.size.x > width + 1.0)).then_some(text.as_str())
        });
        if found.is_none() {
            if popup.display != Display::None { popup.display = Display::None; }
            visibility.set_if_neq(Visibility::Hidden);
            return;
        }
        found.map(|name| match details {
            Some((full_name, source)) => (full_name.as_deref().unwrap_or(name), Some(source.as_str())),
            None => (name, None),
        })
    } else { None };
    let menu = context.availability.in_menu(entity);
    let availability = context.availability.button_snapshot(&context.editor, context.viewport.as_deref(), menu);
    let mut copy = tooltip_copy(target.0, context.mesh_edit.as_ref().is_some_and(|state| state.active()));
    if target.0 == TooltipAction::ViewportMode(crate::viewport::modes::ViewportMode::Transform)
        && let Some(mesh) = context.mesh_edit.as_ref().filter(|state| state.active())
    {
        if mesh.kind == crate::authoring::mesh_edit::MeshElementKind::Vertex {
            copy.description = "拖动箭头或平面手柄移动所选点，选中多个点后可用圆环旋转。";
        }
    }
    if target.0 == TooltipAction::SceneTreeVisibility
        && parents.get(entity).is_ok_and(|parent| tree_roots.contains(parent.parent()))
    {
        copy.description = "左键切换当前树的整体显示。右键恢复全部显示。";
    }
    if let TooltipAction::Editor(action) = target.0
        && (native.contains(entity) || availability.uses_document_context(action)) {
        match action {
            EditorAction::Undo => copy.description = "撤销当前文档的上一次确认修改。",
            EditorAction::Redo => copy.description = "恢复当前文档刚撤销的修改。",
            _ => {}
        }
    }
    if target.0 == TooltipAction::Editor(EditorAction::Save) {
        // 按钮位置和快捷键不变。禁用时也要按当前保存目标同时更新标题与说明。
        let help = match availability.preset_save_tab() {
            Some(PresetWorkspaceTab::Water(_)) => Some("保存当前水体预设。目录采用后，场景中引用它的水面随之更新。"),
            Some(PresetWorkspaceTab::Surface(_)) => Some("保存当前地表预设。后台重建 PBR 纹理数组，完整就绪后应用到引用它的地表。"),
            Some(PresetWorkspaceTab::Vegetation(_)) => Some("保存当前植被预设。目录写入后热采用，地图中引用该预设的植被随之更新。"),
            // 权重与模型其他修改共用 GLB 文档、历史和实际保存路径。
            _ if availability.uses_weight_context(EditorAction::Save)
                || availability.uses_document_context(EditorAction::Save) => Some("将当前文档的修改保存到文件。"),
            _ => None,
        };
        if let Some(help) = help {
            copy.title = "保存当前";
            copy.description = help;
        }
    }
    if let TooltipAction::Editor(action) = target.0
        && availability.uses_weight_context(action)
    {
        // 顶栏位置保持一致，悬停说明随命令实际写入的作者域切换。
        match action {
            EditorAction::Undo => copy.description = "撤销当前 GLB 的上一次权重修改。",
            EditorAction::Redo => copy.description = "恢复当前 GLB 刚撤销的权重修改。",
            _ => {}
        }
    }
    if target.0 == TooltipAction::Editor(EditorAction::Close)
        && let Some(launch) = context.launch.as_ref()
    {
        copy.title = launch.action_label();
        copy.description = if launch.preview {
            "预览进入时的场景草稿，不会自动保存。之后的修改请点击“返回”，再重新预览。"
        } else {
            "在独立窗口运行已保存的工程。未保存的草稿只留在编辑器中。"
        };
        if let Some(interruption) = context.interruption.as_ref()
            && let Some(label) = interruption.action_label()
        {
            copy.title = label;
            copy.fixed_key = None;
            copy.description = match **interruption {
                feathrise_editor_core::ProjectLaunchInterruption::CanStopWaitingLaunch(_)
                | feathrise_editor_core::ProjectLaunchInterruption::CanStopLaunch =>
                    "取消本次工程启动，保留未保存的草稿和历史。",
                feathrise_editor_core::ProjectLaunchInterruption::StoppingLaunch =>
                    "正在等待本次工程启动及后台任务退出，未保存草稿和历史保留。",
                feathrise_editor_core::ProjectLaunchInterruption::CanStopCompilation =>
                    "停止本次工程3D编译，保留当前视口模式、未保存草稿和历史。",
                _ => "正在等待本次编译及后台任务退出，未保存草稿和历史保留。",
            };
        }
    }
    let mut reason = unavailable_reason(target.0, &availability);
    let language_changed = locale.as_ref().is_some_and(|locale| locale.is_changed());
    let locale = locale.as_deref().copied().unwrap_or_default();
    if let Some(mut layer) = layer {
        // “更多”沿用原按钮，在独立窗口的 4101 菜单之上也能看到其说明。
        layer.set_if_neq(GlobalZIndex(if menu { 4102 } else { 425 }));
    }
    let mut next = None;
    if let TooltipAction::Editor(action @ (EditorAction::Undo | EditorAction::Redo)) = target.0 {
        // 侧栏正文有自己的操作目标，不能套用顶栏当前场景的资格与历史。
        let local = native.contains(entity);
        let history = if local { context.availability.local_history() }
            else { context.availability.history(&availability) };
        if let Some(history) = history {
            if history_hint.as_ref().is_none_or(|(key, lang, _)| *lang != locale || !history.matches(key)) {
                *history_hint = Some((history.key(), locale, history.next(action, locale)
                    .map(|label| format!("{}\n{label}", history.title()))));
            }
            next = history_hint.as_ref().and_then(|(_, _, value)| value.as_deref());
        }
        if local {
            reason = next.is_none().then_some("当前文档没有对应的历史操作");
        }
        if reason.is_some() { next = None; }
    }
    let (description, source) = name.unwrap_or_else(|| (next.unwrap_or_else(|| locale.editor_label(copy.description)), None));
    let title = (first_show || language_changed || state.title != Some(copy.title)
        || context.settings.is_changed() || context.mesh_edit.as_ref().is_some_and(|state| state.is_changed())
        || context.launch.as_ref().is_some_and(|launch| launch.is_changed())
        || context.interruption.as_ref().is_some_and(|phase|phase.is_changed()))
        .then(|| tooltip_title(&copy, &context.settings, locale));
    for (kind, mut text, mut node) in &mut texts {
        match kind {
            TooltipText::Title => {
                if let Some(title) = &title
                    && text.as_str() != title
                {
                    **text = title.clone();
                }
            }
            TooltipText::Description => {
                if let Some(source) = source {
                    if text.as_str().strip_prefix(description).and_then(|rest| rest.strip_prefix('\n')) != Some(source) {
                        **text = format!("{description}\n{source}");
                    }
                } else if text.as_str() != description {
                    **text = description.to_owned();
                }
            }
            TooltipText::Reason => {
                let display = if reason.is_some() {
                    Display::Flex
                } else {
                    Display::None
                };
                if node.display != display {
                    node.display = display;
                }
                if first_show || language_changed || state.reason != reason {
                    let label =
                        reason.map_or_else(String::new, |reason| locale.format("tooltip.unavailable",
                            &[("reason", locale.editor_label(reason).into())]));
                    if text.as_str() != label {
                        **text = label;
                    }
                }
            }
        }
    }
    if state.reason != reason {
        state.reason = reason;
    }
    if state.title != Some(copy.title) {
        state.title = Some(copy.title);
    }
    if popup.display != Display::Flex {
        popup.display = Display::Flex;
    }
    visibility.set_if_neq(Visibility::Inherited);
}

/// 提示只平移自身和三个固定文字节点；绝不改按钮Node或工具条/视口的尺寸。
pub(super) fn position_tooltip(
    mut state: ResMut<EditorTooltipState>,
    menu: Option<Res<crate::workbench::MenuHistoryButtons>>,
    windows: Query<&Window, With<PrimaryWindow>>,
    roots: Query<
        (
            Entity,
            &ComputedNode,
            &UiGlobalTransform,
            &InheritedVisibility,
        ),
        (With<SceneEditorRoot>, Without<TooltipElement>),
    >,
    geometry: Query<
        (
            &ComputedNode,
            &UiGlobalTransform,
            &Node,
            &InheritedVisibility,
        ),
        Without<TooltipElement>,
    >,
    parents: Query<&ChildOf, Without<bevy::ui::OverrideClip>>,
    mut popups: Query<
        (
            &mut Node,
            &ComputedNode,
            &mut UiTransform,
            &mut UiGlobalTransform,
            &mut Visibility,
        ),
        (With<TooltipPopup>, With<TooltipElement>),
    >,
    mut children: Query<
        &mut UiGlobalTransform,
        (
            With<TooltipText>,
            With<TooltipElement>,
            Without<TooltipPopup>,
        ),
    >,
    mut elements: Query<&mut InheritedVisibility, With<TooltipElement>>,
) {
    let Ok((mut node, computed, mut transform, mut global, mut visibility)) = popups.single_mut()
    else {
        return;
    };
    if node.display == Display::None {
        return;
    }
    let root = roots.single().ok();
    let target = state
        .target
        .and_then(|entity| geometry.get(entity).ok().map(|geometry| (entity, geometry)));
    let cursor = windows
        .single()
        .ok()
        .and_then(Window::physical_cursor_position);
    let valid = root.is_some_and(|(_, computed, _, visible)| {
        visible.get() && computed.size().min_element() > 0.0
    }) && target.is_some_and(|(entity, (node, transform, _, visible))| {
        visible.get()
            && cursor.is_some_and(|cursor| {
                node.contains_point(*transform, cursor)
                    && cursor_unclipped(cursor, entity, &geometry, &parents)
            })
    }) && computed.size().min_element() > 0.0;
    if !valid {
        state.target = None;
        node.display = Display::None;
        *visibility = Visibility::Hidden;
        // 滚动/切页在布局后才使旧按钮不可见；同帧撤下固定四节点，不能留一帧幽灵提示。
        for mut inherited in &mut elements {
            inherited.set_if_neq(InheritedVisibility::HIDDEN);
        }
        return;
    }
    let (_, root_node, root_transform, _) = root.unwrap();
    let (button, (target_node, target_transform, _, _)) = target.unwrap();
    let root_bounds = Rect::from_center_size(root_transform.translation, root_node.size());
    let inverse = root_node.inverse_scale_factor();
    let mut target_bounds = Rect::from_center_size(target_transform.translation, target_node.size());
    // “更多”复用顶栏按钮及其槽。按整个菜单的高度避让，既不盖住下一项，也不依赖换层生效的帧。
    if menu.is_some_and(|menu| menu.0.contains(&Some(button)))
        && let Ok(slot) = parents.get(button)
        && let Ok(parent) = parents.get(slot.parent())
        && let Ok((size, pose, _, _)) = geometry.get(parent.parent())
    {
        let bounds = Rect::from_center_size(pose.translation, size.size());
        target_bounds.min.y = bounds.min.y;
        target_bounds.max.y = bounds.max.y;
    }
    let anchor = Rect::from_corners(
        (target_bounds.min - root_bounds.min) * inverse,
        (target_bounds.max - root_bounds.min) * inverse,
    );
    let position = tooltip_position(
        anchor,
        computed.size() * inverse,
        root_node.size() * inverse,
    );
    let wanted = root_bounds.min + position / inverse + computed.size() * 0.5;
    let delta = wanted - global.translation;
    if delta.length_squared() > 0.0001 {
        let previous = match (transform.translation.x, transform.translation.y) {
            (Val::Px(horizontal), Val::Px(vertical)) => Vec2::new(horizontal, vertical),
            _ => Vec2::ZERO,
        };
        let translation = previous + delta * inverse;
        transform.translation = Val2::px(translation.x, translation.y);
        let mut affine = global.affine();
        affine.translation += delta;
        *global = affine.into();
        for mut child in &mut children {
            let mut affine = child.affine();
            affine.translation += delta;
            *child = affine.into();
        }
    }
    for mut inherited in &mut elements {
        inherited.set_if_neq(InheritedVisibility::VISIBLE);
    }
}

/// 与官方命中相同的祖先裁切判断；这些静态按钮到F12根不足12层，超出则安全收起。
fn cursor_unclipped(
    point: Vec2,
    entity: Entity,
    geometry: &Query<
        (
            &ComputedNode,
            &UiGlobalTransform,
            &Node,
            &InheritedVisibility,
        ),
        Without<TooltipElement>,
    >,
    parents: &Query<&ChildOf, Without<bevy::ui::OverrideClip>>,
) -> bool {
    let mut current = entity;
    for _ in 0..12 {
        let Ok(parent) = parents.get(current) else {
            return true;
        };
        current = parent.parent();
        if let Ok((computed, transform, node, _)) = geometry.get(current)
            && !node.overflow.is_visible()
            && transform.try_inverse().is_none_or(|inverse| {
                !computed
                    .resolve_clip_rect(node.overflow, node.overflow_clip_margin)
                    .contains(inverse.transform_point2(point))
            })
        {
            return false;
        }
    }
    false
}
