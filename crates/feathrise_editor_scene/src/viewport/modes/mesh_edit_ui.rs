//! 对象与点/边/面编辑的原生视口工具栏；按钮只发布编辑意图，几何事务由网格编辑域统一处理。

use feathrise_editor_ui::UiInteraction;
use bevy::prelude::*;
use bevy::ui::{FocusPolicy, RelativeCursorPosition};
use feathrise_editor_ui::{EditorButtonClick, EditorChecked};
use feathrise_editor_ui::localization::EditorLocale;

use crate::authoring::mesh_edit::{MeshEditAction, MeshEditState, MeshElementKind};
use crate::authoring::mesh_edit::{SculptAction, ShapeEdit, ModifierAction, MeshIssue};
use crate::authoring::mesh_edit::{NodeAction, NodeKind};
use crate::resources::{SceneEditorNumericScrubMouseGuard, SceneEditorState};
use crate::ui::theme as colors;
use crate::viewport::components::{ViewportCanvas, ViewportHost};
use crate::authoring::mesh_edit::{MeshSurfaceAction, UvAction, UvCheck, UvMode, SWATCHES};

#[cfg(test)]
use crate::authoring::mesh_edit::SculptTip;
use feathrise_editor_mesh_model::toolbar::*;
pub(crate) use feathrise_editor_mesh_model::toolbar::MeshEditToolbarRoot;
pub(super) use feathrise_editor_mesh_model::toolbar::{MeshEditButton, MeshAdvancedMenuRoot, MeshAdvancedToggle};

pub(super) mod surface;
pub(super) mod join_angle;
pub(super) mod precision;
mod modeling;

#[derive(Resource, Default)]
pub(super) struct MeshAdvancedMenuState {
    open: bool,
}

/// 统一工具提示仍由场景的提示系统拥有，按钮只携带网格命令。
pub(super) fn attach_tooltip(event: On<Add<MeshEditButton>>, buttons: Query<&MeshEditButton>, mut commands: Commands) {
    let Ok(&MeshEditButton(action)) = buttons.get(event.entity) else { return; };
    use crate::ui::tooltips::{EditorTooltipTarget, TooltipAction};
    let tooltip = match action {
        MeshEditAction::Subdivide => Some(TooltipAction::MeshSubdivide),
        MeshEditAction::JoinTriangles => Some(TooltipAction::MeshJoinTriangles),
        MeshEditAction::Shape(edit) => Some(TooltipAction::MeshShape(edit)),
        MeshEditAction::Sculpt(SculptAction::Toggle) => Some(TooltipAction::MeshSculpt),
        MeshEditAction::Surface(MeshSurfaceAction::Check(UvCheck::Toggle)) => Some(TooltipAction::MeshUvCheck),
        MeshEditAction::ToggleSymmetry => Some(TooltipAction::MeshSymmetry),
        MeshEditAction::ToggleProportional => Some(TooltipAction::MeshProportional),
        MeshEditAction::ToggleLinearFalloff => Some(TooltipAction::MeshFalloff),
        MeshEditAction::ProportionalRadius(increase) => Some(TooltipAction::MeshRadius(increase)),
        MeshEditAction::Extrude => Some(TooltipAction::MeshExtrude),
        _ => None,
    };
    if let Some(tooltip) = tooltip {
        commands.entity(event.entity).insert(EditorTooltipTarget(tooltip));
    }
}

pub(crate) fn mesh_edit_status(state: &MeshEditState, locale: EditorLocale) -> String {
    let label = |zh, en| crate::ui::gltf_browser::content::localized(locale, zh, en);
    if state.uv_expanded() {
        let hint = if state.moving() || state.uv_dragging() {
            label(" · Esc 取消", " · Esc Cancel")
        } else {
            label(" · G 移动 · Esc 返回 3D", " · G Move · Esc Back to 3D")
        };
        return format!("{}{hint}", state.uv_summary(locale));
    }
    let mut caption = state.selection_caption(locale);
    if state.moving() || state.boxing() {
        caption.push_str(label(" · Esc 取消", " · Esc Cancel"));
    } else if state.sculpt.active.is_some() {
        caption.push_str(label(" · 拖动雕刻 · Ctrl 反向 · Shift 平滑 · Esc 退出",
            " · Drag to sculpt · Ctrl Reverse · Shift Smooth · Esc Exit"));
    } else {
        caption.push_str(label(" · Shift 增减选择", " · Shift Toggle"));
        if action_available(state, MeshEditAction::Extrude) {
            caption.push_str(label(" · E 挤出", " · E Extrude"));
        }
        caption.push_str(label(" · Tab 返回对象", " · Tab Object Mode"));
    }
    caption
}

fn action_available(state: &MeshEditState, action: MeshEditAction) -> bool {
    if matches!(action, MeshEditAction::Toggle | MeshEditAction::Cancel | MeshEditAction::Confirm) { return true; }
    if matches!(action, MeshEditAction::SubdivisionCutsDelta(_) | MeshEditAction::SubdivisionCorner(_) | MeshEditAction::ToggleSubdivisionNgons) {
        return state.subdivision_options().is_some();
    }
    if let MeshEditAction::AdjustParameter(_) | MeshEditAction::PointerParameter = action {
        return state.adjustment().is_some_and(|(_, _, locked)| locked || action != MeshEditAction::PointerParameter);
    }
    if !state.active() || state.moving() || state.boxing() { return false; }
    // 求值结果可检查和选择。改形或改面角前须回到基础，避免调参时覆盖用户的修改。
    if state.evaluated() && !matches!(action, MeshEditAction::Modifier(_) | MeshEditAction::Inspect
        | MeshEditAction::SelectIssue(_) | MeshEditAction::SelectLoop { .. } | MeshEditAction::SelectAll
        | MeshEditAction::BoxSelect | MeshEditAction::Kind(_) | MeshEditAction::Tool(_)) { return false; }
    match action {
        MeshEditAction::Modifier(edit) => state.modifier_available(edit),
        MeshEditAction::Object(action) => state.object_action_available(action),
        MeshEditAction::Precision(action) => state.precision_available(action),
        MeshEditAction::SelectIssue(issue) => state.issue_count(issue) > 0,
        MeshEditAction::SelectLoop { .. } | MeshEditAction::Slide => state.kind == MeshElementKind::Edge && state.selected_count() > 0,
        MeshEditAction::Sculpt(SculptAction::Toggle) => true,
        MeshEditAction::Sculpt(_) => state.sculpt.active.is_some(),
        MeshEditAction::Extrude => state.kind == MeshElementKind::Face && state.selected_count() > 0,
        MeshEditAction::Inset => state.kind == MeshElementKind::Face && state.selected_count() == 1,
        MeshEditAction::Shape(ShapeEdit::ShadeSmooth) => state.native_mesh_parts().is_some(),
        MeshEditAction::Shape(edit) => edit.unavailable(state.kind, state.selected_count()).is_none(),
        MeshEditAction::ToggleLinearFalloff | MeshEditAction::ProportionalRadius(_) => state.proportional.enabled,
        MeshEditAction::Bevel => state.kind == MeshElementKind::Edge && state.selected_count() > 0,
        MeshEditAction::LoopCut => state.kind == MeshElementKind::Edge && state.selected_count() == 1,
        MeshEditAction::Knife => state.selected_count() > 0,
        MeshEditAction::Subdivide => state.selected_count() > 0,
        MeshEditAction::JoinTriangles => state.kind == MeshElementKind::Face && state.selected_count() >= 2,
        MeshEditAction::Surface(action) => state.surface_available(action),
        _ => true,
    }
}

// 库测试与显式验收共用同一组真实视口控件查询。
#[cfg(any(test, feature = "validation"))]
pub(crate) fn validation_mesh_button(world: &mut World, action: Option<MeshEditAction>) -> Option<Entity> {
    let candidates = world
        .query::<(Entity, Option<&MeshEditButton>, Has<MeshAdvancedToggle>, &ComputedNode, &InheritedVisibility)>()
        .iter(world)
        .filter_map(|(entity, button, more, node, visible)| {
            let matches = match action {
                Some(action) => button.is_some_and(|button| button.0 == action),
                None => more,
            };
            (matches && visible.get() && node.size().min_element() > 0.0).then_some(entity)
        }).collect::<Vec<_>>();
    let mut nodes = bevy::ecs::system::SystemState::<Query<(&Node, Option<&ChildOf>)>>::new(world);
    let nodes = nodes.get(world).ok()?;
    candidates.into_iter().find(|entity| super::ui::controls_visible(*entity, &nodes))
}

/// 完成点击与几何输入之间保持显式排序；按下、隐藏旧事件及模态后的迟到请求不会执行。
pub(super) fn input(
    editor: Res<SceneEditorState>, guard: Res<SceneEditorNumericScrubMouseGuard>,
    mut state: Option<ResMut<MeshEditState>>,
    buttons: Query<(Entity, &MeshEditButton, &EditorButtonClick, Has<MeshEditOnly>), Changed<EditorButtonClick>>,
    sidebar: Option<Res<crate::ui::sidebars::SceneEditorSidebarState>>,
    nodes: Query<(&Node, Option<&ChildOf>)>,
    owners: Query<(Option<&ChildOf>, Option<&ViewportHost>, Option<&ViewportCanvas>)>,
    toggles: Query<(Entity, &EditorButtonClick), (With<MeshAdvancedToggle>, Changed<EditorButtonClick>)>,
    mut menu: Option<ResMut<MeshAdvancedMenuState>>,
    mut keyboard: Option<ResMut<ButtonInput<KeyCode>>>,
    host: super::ui::WorkbenchHost,
) {
    let Some(state) = state.as_deref_mut() else { return; };
    // 参数求值及其后的文档重读会暂时隐藏工具，保留“更多”的展开意图以便继续调参。
    if !state.active() || state.movement.is_some() || state.boxing() || !editor.open || editor.close_requested {
        if let Some(menu) = menu.as_deref_mut() { menu.open = false; }
    }
    if !state.moving() && menu.as_ref().is_some_and(|menu| menu.open)
        && keyboard.as_ref().is_some_and(|keyboard| keyboard.just_pressed(KeyCode::Escape)) {
        if let Some(menu) = menu.as_deref_mut() { menu.open = false; }
        if let Some(keyboard) = keyboard.as_deref_mut() { keyboard.clear_just_pressed(KeyCode::Escape); }
        return; // Esc先收起高级区，不能同时清空元素选择。
    }
    if !editor.open || editor.close_requested || state.request.is_some()
        || host.active().is_none()
        || (guard.blocked() && !state.moving() && !state.boxing())
    { return; }
    if state.active() && !state.moving() && !state.boxing()
        && toggles.iter().any(|(entity, click)| click.is_clicked() && super::ui::controls_visible(entity, &nodes)
            && super::ui::control_host(entity, &owners) == host.active())
    {
        if let Some(menu) = menu.as_deref_mut() { menu.open = !menu.open; }
        return;
    }
    for (entity, button, click, toolbar) in &buttons {
        if !action_available(state, button.0) { continue; } // 忙碌或元素类型不支持的迟到点击不能替换当前事务。
        if !click.is_clicked() || !super::ui::controls_visible(entity, &nodes) { continue; }
        // 右侧工具页跟随当前网格，不属于任一固定画布。换页或切文档后的旧点击不转发。
        let owned = if !toolbar && matches!(button.0, MeshEditAction::Surface(_)) {
            state.viewport_host() == host.active() && sidebar.as_ref().is_some_and(|s|
                s.right == crate::ui::sidebars::EditorRightSidebarTab::Surface)
        } else { super::ui::control_host(entity, &owners) == host.active() };
        if owned {
            state.request = Some(button.0);
            // 连续调节比例半径时保留已展开的参数，不需要每次重开菜单。
            if let Some(menu) = menu.as_deref_mut() && !matches!(button.0, MeshEditAction::ToggleProportional
                | MeshEditAction::ProportionalRadius(_) | MeshEditAction::ToggleLinearFalloff
                | MeshEditAction::Modifier(_) | MeshEditAction::Object(feathrise_editor_mesh_model::tools::ObjectAction::ClearOperand))
            { menu.open = false; }
            break; // 元素和竖栏共用一个请求槽，保留本帧已冻结的首个意图。
        }
    }
}

fn source_caption(path: &str, locale: EditorLocale) -> String {
    let file = crate::ui::gltf_browser::asset_file_name(path);
    locale.format("mesh.edit.source", &[("file", file.to_owned())])
}

pub(super) fn style(
    state: Option<Res<MeshEditState>>,
    menu: Option<Res<MeshAdvancedMenuState>>,
    locale: Option<Res<feathrise_editor_ui::localization::EditorLocale>>,
    host: super::ui::WorkbenchHost,
    viewports: super::ui::CanvasSizes,
    mut roots: Query<(&mut Node, Option<&ViewportHost>), (With<MeshEditToolbarRoot>, Without<MeshEditButton>, Without<MeshEditInfo>)>,
    mut buttons: Query<(&MeshEditButton, &UiInteraction, &mut Node, &mut BackgroundColor, &mut BorderColor,
        Has<MeshEditOnly>, Has<MeshMoveOnly>, Option<&mut EditorChecked>), (Without<MeshEditToolbarRoot>, Without<MeshEditInfo>)>,
    mut captions: Query<(&mut Text, Has<MeshSubdivisionValue>),
        (Or<(With<MeshEditToggleCaption>, With<MeshSubdivisionValue>)>, Without<MeshEditInfo>)>,
    mut info: Query<(&MeshEditInfo, Option<&mut Text>, &mut Node), (Without<MeshEditButton>, Without<MeshEditToolbarRoot>)>,
    mut advanced: Query<(&mut Node, Has<MeshAdvancedToggle>, Has<MeshSubdivisionControls>, Option<&UiInteraction>, Option<&mut BackgroundColor>),
        (Or<(With<MeshAdvancedMenuRoot>, With<MeshAdvancedToggle>, With<MeshSubdivisionControls>)>,
            Without<MeshEditToolbarRoot>, Without<MeshEditButton>, Without<MeshEditInfo>)>,
) {
    let locale = locale.as_deref().copied().unwrap_or_default();
    let active = state.as_ref().is_some_and(|state| state.active());
    let moving = state.as_ref().is_some_and(|state| state.moving());
    let busy = moving || state.as_ref().is_some_and(|state| state.boxing());
    let subdivision = state.as_ref().and_then(|state| state.subdivision_options());
    let join = state.as_ref().and_then(|state| state.quad_preview());
    let menu_open = active && !busy && menu.as_ref().is_some_and(|menu| menu.open);
    let active_host = host.active();
    for (mut node, toggle, subdivision_controls, interaction, background) in &mut advanced {
        let show = if subdivision_controls { subdivision.is_some() } else { active && !busy && (toggle || menu_open) };
        let display = if show { Display::Flex } else { Display::None };
        if node.display != display { node.display = display; }
        if let Some(mut background) = background {
            let color = match (interaction.copied().unwrap_or_default(), menu_open) {
                (UiInteraction::Pressed, _) => colors::SELECT_BG_PRESSED,
                (UiInteraction::Hovered, _) => colors::SELECT_BG_HOVER,
                (UiInteraction::None, true) => colors::SELECT_BG,
                _ => colors::SLOT_BG,
            };
            if background.0 != color { background.0 = color; }
        }
    }
    for (mut root, owner) in &mut roots {
        let owner = owner.copied().unwrap_or(ViewportHost::Scene);
        let display = if active_host == Some(owner) && !state.as_deref().is_some_and(|mesh| mesh.uv_expanded()) {
            Display::Flex
        } else { Display::None };
        if root.display != display { root.display = display; }
        let preferred = match (active, locale == EditorLocale::English) {
            (true, true) => 526.0, (true, false) => 436.0, (false, true) => 136.0, _ => 118.0,
        };
        super::ui::place_controls(&mut root, &viewports, owner, preferred, 8);
        let gap = px(if active { 3 } else { 0 });
        if root.row_gap != gap { root.row_gap = gap; }
    }
    for (mut caption, subdivision_value) in &mut captions {
        if subdivision_value {
            if let Some(options) = subdivision {
                let text = options.cuts.to_string();
                if caption.as_str() != text { **caption = text; }
            }
        } else {
            let text = locale.editor_label(if active { "返回对象 Tab" } else { "网格编辑 Tab" });
            if caption.as_str() != text { **caption = text.into(); }
        }
    }
    for (item, text, mut node) in &mut info {
        let editing = state.as_deref().filter(|_| active);
        let caption = match item {
            MeshEditInfo::Selection => editing.map(|state| state.selection_caption(locale)),
            MeshEditInfo::PrecisionControls => None,
            MeshEditInfo::PrecisionPosition => editing.filter(|s| s.precision.open).and_then(|s| precision::caption(s, locale)),
            MeshEditInfo::ModifierControls | MeshEditInfo::InspectionControls | MeshEditInfo::AdjustmentControls => None,
            MeshEditInfo::ModifierCaption => editing.map(|s| modeling::modifier_caption(s, locale, menu_open)),
            MeshEditInfo::ModifierSteps => None,
            MeshEditInfo::SolidifyCaption | MeshEditInfo::BevelCaption | MeshEditInfo::ArrayCaption =>
                editing.filter(|_| menu_open).and_then(|s| modeling::setting(s, item, locale)),
            MeshEditInfo::OperandCaption => editing.filter(|_| menu_open).and_then(|s| s.operand_caption(locale)),
            MeshEditInfo::InspectionCaption => editing.filter(|s| s.inspecting()).map(|s| {
                let any = MeshIssue::ALL.into_iter().any(|i| s.issue_count(i) > 0);
                locale.editor_label(if any { "检查结果" } else { "未发现异常" }).to_owned()
            }),
            MeshEditInfo::AdjustmentCaption => editing.and_then(|s| modeling::adjustment_caption(s, locale)),
            MeshEditInfo::DynamicLabel(action) => editing.and_then(|s| modeling::caption(s, *action, locale)),
            MeshEditInfo::JoinControls | MeshEditInfo::TopologyControls => None,
            MeshEditInfo::JoinDegrees => join.map(|preview| format!("{}°", preview.degrees)),
            MeshEditInfo::JoinCounts => join.map(|preview| match preview.counts {
                Some(counts) => locale.format("mesh.join.counts", &[
                    ("selected", counts.triangles.to_string()), ("quads", counts.quads.to_string()),
                    ("left", (counts.triangles - counts.quads * 2).to_string()),
                ]),
                None => locale.editor_label("正在匹配三角面…").into(),
            }),
            // 表面工具页已有文件名，避免同一来源提示在悬浮工具栏里额外占一行。
            MeshEditInfo::Source => editing.filter(|state| !state.surface_active())
                .and_then(|state| state.native_scene_path()).map(|path| source_caption(path, locale)),
            MeshEditInfo::SurfaceMaterial => editing.filter(|state| !busy && state.surface_open())
                .and_then(MeshEditState::surface_material_label),
            MeshEditInfo::PaintStatus => editing.filter(|state| state.paint_open()).map(MeshEditState::paint_status),
            MeshEditInfo::PaintPanel => None,
            MeshEditInfo::SurfaceSource => editing.and_then(|s| s.surface_path().map(|path|
                format!("{} · {}", crate::ui::gltf_browser::asset_file_name(path), s.selection_caption(locale)))),
            MeshEditInfo::SurfacePreview | MeshEditInfo::NodePanel | MeshEditInfo::UvThumbnail | MeshEditInfo::UvTools => None,
            MeshEditInfo::UvSummary => editing.filter(|s| s.uv_expanded()).map(|s| s.uv_summary(locale)),
            MeshEditInfo::UvHint => editing.filter(|s| s.uv_expanded()).map(|s| s.uv_hint(locale)),
            MeshEditInfo::NodeStatus => editing.filter(|state| state.nodes_open()).map(|s| s.node_caption(locale)),
            MeshEditInfo::UvStatus => editing.filter(|state| state.checking_uv()).map(|s| s.uv_caption(locale)),
            MeshEditInfo::ToggleIcon(_) => None,
        };
        let visible = caption.is_some() || matches!(item, MeshEditInfo::ToggleIcon(mode) if *mode == active)
            || matches!(item, MeshEditInfo::PrecisionControls) && !busy && editing.is_some_and(|s| s.precision.open && !s.evaluated())
            || matches!(item, MeshEditInfo::JoinControls) && join.is_some()
            || matches!(item, MeshEditInfo::ModifierControls) && !busy && editing.is_some_and(|s|
                s.stale_modifiers() || s.modifiers().is_some() || menu_open && s.modifier_available(ModifierAction::Mirror))
            || matches!(item, MeshEditInfo::ModifierSteps) && menu_open
                && editing.is_some_and(|s| s.modifier_available(ModifierAction::Mirror))
            || matches!(item, MeshEditInfo::InspectionControls) && !busy && editing.is_some_and(|mesh| mesh.inspecting())
            || matches!(item, MeshEditInfo::AdjustmentControls) && editing.is_some_and(|s| s.adjustment().is_some())
            || matches!(item, MeshEditInfo::TopologyControls) && editing.is_some_and(|s| s.selected_count() > 0)
            || matches!(item, MeshEditInfo::SurfacePreview) && editing.is_some_and(|s| s.surface_open() && !s.paint_open())
            || matches!(item, MeshEditInfo::UvThumbnail) && editing.is_some_and(|s| !s.uv_expanded())
            || matches!(item, MeshEditInfo::UvTools) && editing.is_some_and(|mesh| mesh.uv_expanded())
            || matches!(item, MeshEditInfo::NodePanel) && !busy && editing.is_some_and(|mesh| mesh.nodes_open())
            || matches!(item, MeshEditInfo::PaintPanel) && !busy && editing.is_some_and(|mesh| mesh.paint_open());
        let display = if visible { Display::Flex } else { Display::None };
        if node.display != display { node.display = display; }
        if let (Some(caption), Some(mut text)) = (caption, text) && text.as_str() != caption { **text = caption; }
    }
    for (button, interaction, mut node, mut background, mut border, editing_only, moving_only, checked) in &mut buttons {
        let hidden = editing_only && (!active || if moving_only { !busy } else { busy })
            || state.as_ref().is_some_and(|state| match button.0 {
                // 框选、拖动时保留侧栏布局；输入仍由 action_available 拒绝。
                MeshEditAction::Surface(action) if !editing_only => !state.surface_available(action),
                _ => !action_available(state, button.0),
            });
        let display = if hidden { Display::None } else { Display::Flex };
        if node.display != display { node.display = display; }
        let selected = state.as_ref().is_some_and(|state| active && match button.0 {
            MeshEditAction::Kind(kind) => state.display_kind() == kind,
            MeshEditAction::Precision(action) => precision::selected(state, action),
            MeshEditAction::ToggleSymmetry => state.symmetry_x,
            MeshEditAction::SnapTarget(kind) => state.snap_target == Some(kind),
            MeshEditAction::Modifier(ModifierAction::Mirror) => state.modifiers().is_some_and(|m| m.mirror_x),
            MeshEditAction::Modifier(ModifierAction::ToggleBase) => state.modifiers().is_some_and(|m| m.show_base),
            MeshEditAction::Sculpt(SculptAction::Toggle) => state.sculpt.active.is_some(),
            MeshEditAction::Sculpt(SculptAction::Tip(tip)) => state.sculpt.active == Some(tip),
            MeshEditAction::Sculpt(SculptAction::Mask) => state.sculpt.mask,
            MeshEditAction::ToggleProportional => state.proportional.enabled,
            MeshEditAction::ToggleLinearFalloff => state.proportional.linear,
            MeshEditAction::SubdivisionCorner(corner) => subdivision.is_some_and(|options| options.corner == corner),
            MeshEditAction::ToggleSubdivisionNgons => subdivision.is_some_and(|options| options.create_ngons),
            MeshEditAction::Surface(action) => state.surface_selected(action),
            _ => false,
        });
        if let Some(mut checked) = checked { checked.set_if_neq(EditorChecked(selected)); }
        if let MeshEditAction::Surface(MeshSurfaceAction::Color(index)) = button.0 {
            let size = UiRect::all(px(if selected { 2 } else { 1 }));
            if node.border != size { node.border = size; }
            let [r, g, b] = SWATCHES[index];
            let color = Color::srgb_u8(r, g, b);
            let edge = if selected { colors::TAB_ACTIVE_BORDER } else if *interaction == UiInteraction::Hovered {
                colors::TEXT_PRIMARY
            } else { colors::COPPER_BORDER_WEAK };
            if border.bottom != edge { *border = BorderColor::all(edge); }
            if background.0 != color { background.0 = color; }
            continue;
        }
        let bottom = if selected && matches!(button.0, MeshEditAction::Kind(_)) { colors::TAB_ACTIVE_BORDER } else { colors::COPPER_BORDER_WEAK };
        if border.bottom != bottom { border.bottom = bottom; }
        let color = match (*interaction, selected) {
            (UiInteraction::Pressed, _) => colors::SELECT_BG_PRESSED,
            (UiInteraction::Hovered, _) => colors::SELECT_BG_HOVER,
            (UiInteraction::None, true) => colors::SELECT_BG,
            (UiInteraction::None, false) => colors::SLOT_BG,
        };
        if background.0 != color { background.0 = color; }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn scene_source_caption_keeps_only_the_localized_filename() {
        assert_eq!(source_caption("assets/树林/树 {01}.glb", EditorLocale::Chinese),
            "源文件 树 {01}.glb");
        assert_eq!(source_caption(r"assets\trees\oak.glb", EditorLocale::English),
            "Source oak.glb");
    }

    #[test]
    fn advanced_capabilities_and_escape_keep_the_selected_elements() {
        let mut app=App::new();
        app.insert_resource(SceneEditorState {open:true,..default()})
            .init_resource::<SceneEditorNumericScrubMouseGuard>().init_resource::<MeshEditState>()
            .init_resource::<MeshAdvancedMenuState>().init_resource::<ButtonInput<KeyCode>>()
            .add_systems(Update,input);
        {
            let mut state=app.world_mut().resource_mut::<MeshEditState>();
            state.activate_for_test();
            state.select_for_test(MeshElementKind::Vertex,1);
            assert!(!action_available(&state,MeshEditAction::Extrude));
            assert!(action_available(&state,MeshEditAction::BoxSelect));
            let shape = MeshEditAction::Shape;
            assert!(action_available(&state, MeshEditAction::ToggleSymmetry));
            let tool = MeshEditAction::Sculpt;
            assert!(action_available(&state, tool(SculptAction::Toggle)));
            assert!(!action_available(&state, tool(SculptAction::Mask)));
            state.sculpt.active = Some(SculptTip::Smooth);
            assert!(action_available(&state, tool(SculptAction::Mask)));
            state.sculpt.active = None;
            assert!(!action_available(&state, shape(ShapeEdit::Retopologize)));
            assert!(action_available(&state, shape(ShapeEdit::Delete)));
            assert!(!action_available(&state, shape(ShapeEdit::Merge)));
            assert!(!action_available(&state, shape(ShapeEdit::Mirror)));
            state.select_for_test(MeshElementKind::Vertex, 3);
            assert!(action_available(&state, shape(ShapeEdit::Merge)));
            assert!(action_available(&state, shape(ShapeEdit::MergeByDistance)));
            assert!(!action_available(&state, shape(ShapeEdit::Fill)));
            state.select_for_test(MeshElementKind::Edge, 7);
            assert!(action_available(&state, shape(ShapeEdit::Fill)));
            assert!(!action_available(&state, shape(ShapeEdit::Bridge)));
            state.select_for_test(MeshElementKind::Edge, 63);
            assert!(action_available(&state, shape(ShapeEdit::Bridge)));
            state.select_for_test(MeshElementKind::Face,3);
            assert!(action_available(&state, MeshEditAction::JoinTriangles));
            assert!(action_available(&state, shape(ShapeEdit::Retopologize)));
            assert!(!action_available(&state, shape(ShapeEdit::RotateEdge)));
            assert!(action_available(&state, shape(ShapeEdit::Mirror)));
            assert!(!action_available(&state, shape(ShapeEdit::Merge)));
            assert!(action_available(&state,MeshEditAction::Extrude));
            assert!(!action_available(&state,MeshEditAction::Inset));
            state.select_for_test(MeshElementKind::Face,1);
            assert!(!action_available(&state, MeshEditAction::JoinTriangles));
            assert!(action_available(&state,MeshEditAction::Extrude));
            assert!(action_available(&state,MeshEditAction::Inset));
            state.select_for_test(MeshElementKind::Edge,3);
            assert!(!action_available(&state, MeshEditAction::JoinTriangles));
            assert!(action_available(&state,MeshEditAction::Bevel));
            assert!(!action_available(&state,MeshEditAction::LoopCut));
            state.select_for_test(MeshElementKind::Edge,1);
            assert!(action_available(&state, shape(ShapeEdit::RotateEdge)));
            assert!(action_available(&state,MeshEditAction::LoopCut));
        }
        let button=app.world_mut().spawn((Node::default(),MeshEditButton(MeshEditAction::BoxSelect),EditorButtonClick::triggered())).id();
        app.update();
        assert!(matches!(app.world().resource::<MeshEditState>().request,Some(MeshEditAction::BoxSelect)));
        app.world_mut().resource_mut::<MeshEditState>().request=None;
        app.world_mut().entity_mut(button).insert(EditorButtonClick::default());
        app.world_mut().resource_mut::<MeshAdvancedMenuState>().open=true;
        app.world_mut().resource_mut::<ButtonInput<KeyCode>>().press(KeyCode::Escape);app.update();
        assert!(!app.world().resource::<MeshAdvancedMenuState>().open);
        assert_eq!(app.world().resource::<MeshEditState>().selected_count(),1);
        assert!(!app.world().resource::<ButtonInput<KeyCode>>().just_pressed(KeyCode::Escape));
        assert!(app.world().resource::<MeshEditState>().request.is_none());
    }

    #[test]
    fn toolbar_consumes_completed_clicks_and_discards_hidden_or_guarded_events() {
        let mut app = App::new();
        app.insert_resource(SceneEditorState { open: true, ..default() })
            .init_resource::<SceneEditorNumericScrubMouseGuard>()
            .init_resource::<MeshEditState>()
            .add_systems(Update, input);
        let button = app.world_mut().spawn((
            Node::default(), MeshEditButton(MeshEditAction::Toggle),
            UiInteraction::Pressed, EditorButtonClick::default(),
        )).id();
        app.update();
        assert!(app.world().resource::<MeshEditState>().request.is_none(), "按下不能提前切换模式");
        app.world_mut().entity_mut(button).insert(EditorButtonClick::triggered());
        app.update();
        assert!(matches!(app.world().resource::<MeshEditState>().request, Some(MeshEditAction::Toggle)));
        app.world_mut().resource_mut::<MeshEditState>().request = None;
        app.world_mut().get_mut::<Node>(button).unwrap().display = Display::None;
        app.world_mut().entity_mut(button).insert(EditorButtonClick::triggered());
        app.update();
        assert!(app.world().resource::<MeshEditState>().request.is_none());
        app.world_mut().get_mut::<Node>(button).unwrap().display = Display::Flex;
        app.world_mut().resource_mut::<SceneEditorNumericScrubMouseGuard>().advance(true, true, false);
        app.world_mut().entity_mut(button).insert(EditorButtonClick::triggered());
        app.update();
        assert!(app.world().resource::<MeshEditState>().request.is_none());
        app.world_mut().resource_mut::<SceneEditorNumericScrubMouseGuard>().advance(false, false, false);
        app.update();
        assert!(app.world().resource::<MeshEditState>().request.is_none(), "释放后不能重放旧完成点击");
    }
}
