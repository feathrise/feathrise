//! 对象与点/边/面编辑的原生视口工具栏；按钮只发布编辑意图，几何事务由网格编辑域统一处理。

use feathrise_editor_ui::UiInteraction;
use feathrise_editor_ui::InteractionButton;
use bevy::prelude::*;
use bevy::ui::{FocusPolicy, RelativeCursorPosition};
use feathrise_editor_ui::{EditorButtonClick, EditorChecked};
use feathrise_editor_ui::localization::{EditorLocale, editor_label};

use crate::authoring::mesh_edit::{MeshEditAction, MeshEditState, MeshElementKind, SubdivisionCorner};
use crate::authoring::mesh_edit::{SculptAction, SculptTip, ShapeEdit, ModifierAction, MeshIssue};
use crate::authoring::mesh_edit::{NodeAction, NodeKind};
use crate::resources::{SceneEditorNumericScrubMouseGuard, SceneEditorState};
use crate::ui::theme as colors;
use crate::viewport::components::{ViewportCanvas, ViewportHost};
use crate::authoring::mesh_edit::{MeshSurfaceAction, UvAction, UvCheck, UvMode, SWATCHES};

pub(super) mod surface;
pub(super) mod join_angle;
mod modeling;

#[derive(Component)]
pub(crate) struct MeshEditToolbarRoot;

#[derive(Component, Clone, Copy)]
pub(super) struct MeshEditButton(pub(super) MeshEditAction);

#[derive(Component)]
pub(super) struct MeshEditToggleCaption;

#[derive(Component)]
pub(super) enum MeshEditInfo {
    Selection,
    JoinControls,
    TopologyControls,
    ModifierControls,
    ModifierCaption,
    InspectionControls,
    InspectionCaption,
    AdjustmentControls,
    AdjustmentCaption,
    DynamicLabel(MeshEditAction),
    JoinDegrees,
    JoinCounts,
    Source,
    SurfaceMaterial,
    SurfaceSource,
    UvStatus,
    UvThumbnail,
    UvTools,
    UvSummary,
    UvHint,
    SurfacePreview,
    NodePanel,
    NodeStatus,
    PaintPanel,
    PaintStatus,
    ToggleIcon(bool),
}

#[derive(Component)]
pub(super) struct MeshEditOnly;

#[derive(Component)]
pub(super) struct MeshMoveOnly;

#[derive(Resource, Default)]
pub(super) struct MeshAdvancedMenuState {
    open: bool,
}

#[derive(Component)]
pub(super) struct MeshAdvancedToggle;

#[derive(Component)]
pub(super) struct MeshAdvancedMenuRoot;

#[derive(Component)]
pub(super) struct MeshSubdivisionControls;

#[derive(Component)]
pub(super) struct MeshSubdivisionValue;

pub(super) fn spawn(parent: &mut ChildSpawnerCommands, font: &Handle<Font>, host: ViewportHost) {
    surface::spawn_editor(parent, font, host);
    parent.spawn((
        MeshEditToolbarRoot, host, UiInteraction::default(), RelativeCursorPosition::default(), FocusPolicy::Block,
        Node {
            position_type: PositionType::Absolute, left: px(50), right: px(8), top: px(8),
            max_width: px(118), flex_direction: FlexDirection::Column,
            padding: UiRect::all(px(2)), border: UiRect::all(px(1)), border_radius: BorderRadius::all(px(2)),
            ..default()
        },
        BackgroundColor(colors::PANEL_BG_STRONG), BorderColor::all(colors::COPPER_BORDER_WEAK), ZIndex(26),
    )).with_children(|bar| {
        // 两行各自折行。挤出、确认等条件命令进出时，点边面和计数始终留在原行。
        let row = Node { width: percent(100), flex_wrap: FlexWrap::Wrap, align_items: AlignItems::Center,
            column_gap: px(3), row_gap: px(3), ..default() };
        bar.spawn(row.clone()).with_children(|modes| {
            button(modes, font, "网格编辑 Tab", MeshEditAction::Toggle, 112.0, false, false);
            for (label, kind) in [("点 1", MeshElementKind::Vertex), ("边 2", MeshElementKind::Edge), ("面 3", MeshElementKind::Face)] {
                button(modes, font, label, MeshEditAction::Kind(kind), 57.0, true, false);
            }
            modes.spawn((
                MeshEditInfo::Selection, Text::default(),
                TextFont { font: font.clone().into(), font_size: 12.0.into(), ..default() },
                TextColor(colors::TEXT_PRIMARY), TextLayout::no_wrap(), Pickable::IGNORE,
                Node { display: Display::None, flex_shrink: 0.0, margin: UiRect { left: Val::Auto, right: px(6), ..default() }, ..default() },
            ));
        });
        bar.spawn(row.clone()).with_children(|commands| {
            for (label, action, width) in [
                ("全选 A", MeshEditAction::SelectAll, 74.0),
                ("框选 B", MeshEditAction::BoxSelect, 74.0),
                ("挤出 E", MeshEditAction::Extrude, 74.0),
                ("UV 与材质", MeshEditAction::Surface(MeshSurfaceAction::Toggle), 78.0),
                ("确认", MeshEditAction::Confirm, 54.0),
                ("取消 Esc", MeshEditAction::Cancel, 80.0),
            ] {
                button(commands, font, label, action, width, true,
                    matches!(action, MeshEditAction::Confirm | MeshEditAction::Cancel));
            }
            commands.spawn((
                InteractionButton, MeshAdvancedToggle, FocusPolicy::Block,
                Node { width: px(62), height: px(26), display: Display::None, flex_shrink: 0.0,
                    border: UiRect::all(px(1)), border_radius: BorderRadius::all(px(2)), column_gap: px(3),
                    align_items: AlignItems::Center, justify_content: JustifyContent::Center, ..default() },
                BackgroundColor(colors::SLOT_BG), BorderColor::all(colors::COPPER_BORDER_WEAK),
            )).with_children(|more| {
                more.spawn((editor_label("更多"), TextFont { font: font.clone().into(), font_size: 12.0.into(), ..default() },
                    TextColor(colors::TEXT_PRIMARY), TextLayout::no_wrap(), FocusPolicy::Pass, Pickable::IGNORE));
                icon(more, &[&[(6.,9.),(12.,15.),(18.,9.)]]);
            });
            if host == ViewportHost::Scene {
                // 左上角只显示文件名，完整路径和影响范围由检查器承载。
                commands.spawn((
                    MeshEditInfo::Source, Text::default(),
                    TextFont { font: font.clone().into(), font_size: 12.0.into(), ..default() },
                    TextColor(colors::TEXT_ACCENT), TextLayout::no_wrap().with_justify(Justify::Right),
                    Node { display: Display::None, flex_basis: px(102), flex_grow: 1.0, min_width: px(0),
                        margin: UiRect::right(px(4)), overflow: Overflow::clip_x(), ..default() }, Pickable::IGNORE,
                ));
            }
        });
        bar.spawn(row.clone()).with_children(|tools| {
            for tip in [SculptTip::Raise, SculptTip::Lower, SculptTip::Smooth, SculptTip::Flatten, SculptTip::Grab] {
                button(tools, font, tip.label(), MeshEditAction::Sculpt(SculptAction::Tip(tip)), 65.0, true, false);
            }
            for (label, action) in [
                ("仅选区", SculptAction::Mask),
                ("笔径 −", SculptAction::Radius(false)), ("笔径 +", SculptAction::Radius(true)),
                ("力度 −", SculptAction::Strength(false)), ("力度 +", SculptAction::Strength(true)),
                ("退出雕刻", SculptAction::Exit),
            ] { button(tools, font, label, MeshEditAction::Sculpt(action), 75.0, true, false); }
        });
        bar.spawn((
            MeshAdvancedMenuRoot,
            Node { display: Display::None, ..row.clone() },
        )).with_children(|menu| {
            menu.spawn((MeshEditInfo::TopologyControls, row.clone())).with_children(|tools| {
                tools.spawn((editor_label("拓扑"), TextFont { font: font.clone().into(), font_size: 12.0.into(), ..default() },
                    TextColor(colors::TEXT_MUTED), Pickable::IGNORE));
                for (label, action) in [
                    ("内插面", MeshEditAction::Inset), ("倒角", MeshEditAction::Bevel),
                    ("环切", MeshEditAction::LoopCut), ("切割", MeshEditAction::Knife),
                    ("细分", MeshEditAction::Subdivide),
                ] { button(tools, font, label, action, 68.0, true, false); }
                for (label, action) in [
                    ("边环", MeshEditAction::SelectLoop { ring: false }),
                    ("并排边", MeshEditAction::SelectLoop { ring: true }),
                    ("边环滑移", MeshEditAction::Slide),
                ] { button(tools, font, label, action, 65., true, false); }
                button(tools, font, "三角面转四边面", MeshEditAction::JoinTriangles, 106.0, true, false);
            });
            button(menu, font, "X 对称", MeshEditAction::ToggleSymmetry, 68.0, true, false);
            button(menu, font, "比例编辑", MeshEditAction::ToggleProportional, 80.0, true, false);
            button(menu, font, "雕刻", MeshEditAction::Sculpt(SculptAction::Toggle), 68.0, true, false);
            for (label, action) in [("半径 −", MeshEditAction::ProportionalRadius(false)),
                ("半径 +", MeshEditAction::ProportionalRadius(true)), ("线性衰减", MeshEditAction::ToggleLinearFalloff)] {
                button(menu, font, label, action, 68.0, true, false);
            }
            button(menu, font, "网格检查", MeshEditAction::Inspect, 68., true, false);
            for edit in [ShapeEdit::SubdivisionSurface, ShapeEdit::ShadeSmooth, ShapeEdit::RecalculateNormals,
                ShapeEdit::FlipNormals, ShapeEdit::Retopologize, ShapeEdit::RotateEdge,
                ShapeEdit::Mirror, ShapeEdit::Merge, ShapeEdit::MergeByDistance,
                ShapeEdit::Fill, ShapeEdit::Bridge, ShapeEdit::Delete] {
                button(menu, font, edit.label(), MeshEditAction::Shape(edit), 68.0, true, false);
            }
        }); // 高级入口仍在原工具栏背景内折行，避免单行拉长或浮层溢出窄视口。
        modeling::spawn(bar, font, &row);
        subdivision_controls(bar, font);
        join_angle::spawn(bar, font);
    });
}

fn icon(parent: &mut ChildSpawnerCommands, paths: &[&[(f32, f32)]]) -> Entity {
    let button = parent.target_entity();
    parent.commands().spawn_scene(feathrise_editor_ui::line_icon(paths, 15.0, colors::TEXT_PRIMARY))
        .insert(ChildOf(button)).id()
}

fn action_icon(parent: &mut ChildSpawnerCommands, action: MeshEditAction) {
    use MeshEditAction::*;
    let cube = &[(12.,2.), (3.,7.), (3.,17.), (12.,22.), (21.,17.), (21.,7.), (12.,2.)][..];
    let top = &[(3.,7.), (12.,12.), (21.,7.)][..];
    let edge = &[(12.,12.), (12.,22.)][..];
    // 三个选择模式共用立方体轮廓，分别强调中心点、竖边和上表面。
    match action {
        Toggle | Kind(MeshElementKind::Face) => {
            let face = icon(parent, &[cube, top, edge, &[(8.,7.), (16.,7.)], &[(10.,5.), (14.,5.)], &[(10.,9.), (14.,9.)]]);
            if matches!(action, Toggle) {
                let back = icon(parent, &[&[(8.,4.), (3.,9.), (8.,14.)], &[(3.,9.), (15.,9.), (19.,11.), (21.,15.), (21.,19.)]]);
                parent.commands().entity(face).insert(MeshEditInfo::ToggleIcon(false));
                parent.commands().entity(back).insert(MeshEditInfo::ToggleIcon(true));
            }
        }
        Kind(MeshElementKind::Vertex) => { icon(parent, &[cube, top, edge, &[(10.,10.),(14.,10.),(14.,14.),(10.,14.),(10.,10.)]]); }
        Kind(MeshElementKind::Edge) => { icon(parent, &[cube, top, &[(11.,12.), (11.,21.)], &[(13.,12.), (13.,21.)]]); }
        SelectAll => { icon(parent, &[&[(3.,3.), (21.,3.), (21.,21.), (3.,21.), (3.,3.)], &[(8.,8.), (16.,8.), (16.,16.), (8.,16.), (8.,8.)]]); }
        Surface(MeshSurfaceAction::Toggle) => { icon(parent, &[
            &[(3.,3.), (21.,3.), (21.,21.), (3.,21.), (3.,3.)],
            &[(12.,3.), (12.,21.)], &[(3.,12.), (21.,12.)], &[(3.,12.), (12.,3.)], &[(12.,21.), (21.,12.)],
        ]); }
        BoxSelect => { icon(parent, &[&[(8.,3.), (3.,3.), (3.,8.)], &[(16.,3.), (21.,3.), (21.,8.)],
            &[(3.,16.), (3.,21.), (8.,21.)], &[(16.,21.), (21.,21.), (21.,16.)]]); }
        Extrude => { icon(parent, &[&[(3.,13.), (12.,9.), (21.,13.), (12.,17.), (3.,13.), (3.,18.), (12.,22.), (21.,18.), (21.,13.)],
            &[(12.,17.), (12.,22.)], &[(12.,9.), (12.,1.)], &[(8.,5.), (12.,1.), (16.,5.)]]); }
        _ => {}
    }
}

fn subdivision_controls(row: &mut ChildSpawnerCommands, font: &Handle<Font>) {
    let parameter_row = Node {
        align_items: AlignItems::Center,
        flex_wrap: FlexWrap::Wrap,
        column_gap: px(3),
        row_gap: px(3),
        ..default()
    };
    let parameter_font = TextFont { font: font.clone().into(), font_size: 12.0.into(), ..default() };
    // 参数区只属于细分预览；所有按钮都走原点击入口，和确认、取消共用同一次事务。
    row.spawn((
        MeshSubdivisionControls,
        Node { display: Display::None, width: percent(100), flex_direction: FlexDirection::Column,
            row_gap: px(3), ..default() },
    )).with_children(|settings| {
        settings.spawn(parameter_row.clone()).with_children(|cuts| {
            cuts.spawn((
                feathrise_editor_ui::localization::editor_label("切割次数"), parameter_font.clone(),
                TextColor(colors::TEXT_MUTED), TextLayout::no_wrap(), Pickable::IGNORE,
            ));
            button(cuts, font, "−", MeshEditAction::SubdivisionCutsDelta(-1), 26.0, false, false);
            cuts.spawn((
                MeshSubdivisionValue, Text::new("1"), parameter_font.clone(),
                TextColor(colors::TEXT_PRIMARY), TextLayout::justify(Justify::Center),
                Node { width: px(28), flex_shrink: 0.0, ..default() }, Pickable::IGNORE,
            ));
            button(cuts, font, "+", MeshEditAction::SubdivisionCutsDelta(1), 26.0, false, false);
            button(cuts, font, "创建 N 边面", MeshEditAction::ToggleSubdivisionNgons, 116.0, false, false);
        });
        settings.spawn(parameter_row).with_children(|corners| {
            corners.spawn((
                feathrise_editor_ui::localization::editor_label("四边面角点"), parameter_font,
                TextColor(colors::TEXT_MUTED), TextLayout::no_wrap(), Pickable::IGNORE,
            ));
            for (label, corner, width) in [
                ("直切", SubdivisionCorner::StraightCut, 74.0),
                ("内点", SubdivisionCorner::InnerVertex, 68.0),
                ("沿路径", SubdivisionCorner::Path, 55.0),
                ("扇形", SubdivisionCorner::Fan, 52.0),
            ] {
                button(corners, font, label, MeshEditAction::SubdivisionCorner(corner), width, false, false);
            }
        });
    });
}

fn button(parent: &mut ChildSpawnerCommands, font: &Handle<Font>, label: &str,
    action: MeshEditAction, width: f32, editing_only: bool, moving_only: bool) {
    let surface = !editing_only && matches!(action, MeshEditAction::Surface(_));
    let mut button = parent.spawn((
        InteractionButton, MeshEditButton(action), FocusPolicy::Block,
        Node {
            min_width: px(width), height: px(26), flex_shrink: 0.0, column_gap: px(4),
            flex_grow: if surface && !matches!(action, MeshEditAction::Surface(
                MeshSurfaceAction::StepMaterial(_) | MeshSurfaceAction::Toggle | MeshSurfaceAction::Assign)) { 1. } else { 0. },
            padding: UiRect::horizontal(px(4)),
            margin: UiRect::left(px(if matches!(action, MeshEditAction::Kind(MeshElementKind::Vertex) | MeshEditAction::Extrude) { 6 } else { 0 })),
            display: if editing_only { Display::None } else { Display::Flex },
            border: UiRect { bottom: px(if matches!(action, MeshEditAction::Kind(_)) { 2 } else { 1 }), ..UiRect::all(px(1)) },
            border_radius: BorderRadius::all(px(2)),
            align_items: AlignItems::Center, justify_content: JustifyContent::Center, ..default()
        },
        BackgroundColor(colors::SLOT_BG), BorderColor::all(colors::COPPER_BORDER_WEAK),
    ));
    if matches!(action, MeshEditAction::Surface(MeshSurfaceAction::Color(_))) {
        button.insert(feathrise_editor_ui::EditorLiteralColor);
        return;
    }
    if editing_only { button.insert(MeshEditOnly); }
    if moving_only { button.insert(MeshMoveOnly); }
    let checked = matches!(action, MeshEditAction::ToggleSymmetry | MeshEditAction::ToggleProportional
        | MeshEditAction::ToggleLinearFalloff | MeshEditAction::Sculpt(SculptAction::Toggle | SculptAction::Mask));
    if checked { button.insert(EditorChecked::default()); }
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
        button.insert(EditorTooltipTarget(tooltip));
    }
    button.with_children(|parent| {
        action_icon(parent, action);
        let mut caption = parent.spawn((
            TextFont { font: font.clone().into(), font_size: 12.0.into(), ..default() },
            TextColor(colors::TEXT_PRIMARY), TextLayout::no_wrap(), FocusPolicy::Pass, Pickable::IGNORE,
        ));
        if modeling::dynamic_label(action) { caption.insert((Text::default(), MeshEditInfo::DynamicLabel(action))); }
        else { caption.insert(editor_label(label)); }
        if matches!(action, MeshEditAction::Toggle) { caption.insert(MeshEditToggleCaption); }
        if checked {
            let button = parent.target_entity();
            parent.commands().spawn_scene(feathrise_editor_ui::check_indicator()).insert(ChildOf(button));
        }
    });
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
        MeshEditAction::SelectIssue(issue) => state.issue_count(issue) > 0,
        MeshEditAction::SelectLoop { .. } | MeshEditAction::Slide => state.kind == MeshElementKind::Edge && state.selected_count() > 0,
        MeshEditAction::Sculpt(SculptAction::Toggle) => true,
        MeshEditAction::Sculpt(_) => state.sculpt.active.is_some(),
        MeshEditAction::Extrude => state.kind == MeshElementKind::Face && state.selected_count() > 0,
        MeshEditAction::Inset => state.kind == MeshElementKind::Face && state.selected_count() == 1,
        MeshEditAction::Shape(ShapeEdit::ShadeSmooth | ShapeEdit::RecalculateNormals) => state.native_mesh_parts().is_some(),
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
    if !state.active() || state.moving() || state.boxing() || !editor.open || editor.close_requested {
        if let Some(menu) = menu.as_deref_mut() { menu.open = false; }
    }
    if menu.as_ref().is_some_and(|menu| menu.open)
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
                | MeshEditAction::ProportionalRadius(_) | MeshEditAction::ToggleLinearFalloff) { menu.open = false; }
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
        let display = if active_host == Some(owner) && !state.as_deref().is_some_and(MeshEditState::uv_expanded) {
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
            MeshEditInfo::ModifierControls | MeshEditInfo::InspectionControls | MeshEditInfo::AdjustmentControls => None,
            MeshEditInfo::ModifierCaption => editing.map(|s| modeling::modifier_caption(s, locale)),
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
            || matches!(item, MeshEditInfo::JoinControls) && join.is_some()
            || matches!(item, MeshEditInfo::ModifierControls) && !busy && editing.is_some_and(|s|
                s.stale_modifiers() || s.modifiers().is_some() || menu_open && s.modifier_available(ModifierAction::Mirror))
            || matches!(item, MeshEditInfo::InspectionControls) && !busy && editing.is_some_and(MeshEditState::inspecting)
            || matches!(item, MeshEditInfo::AdjustmentControls) && editing.is_some_and(|s| s.adjustment().is_some())
            || matches!(item, MeshEditInfo::TopologyControls) && editing.is_some_and(|s| s.selected_count() > 0)
            || matches!(item, MeshEditInfo::SurfacePreview) && editing.is_some_and(|s| s.surface_open() && !s.paint_open())
            || matches!(item, MeshEditInfo::UvThumbnail) && editing.is_some_and(|s| !s.uv_expanded())
            || matches!(item, MeshEditInfo::UvTools) && editing.is_some_and(MeshEditState::uv_expanded)
            || matches!(item, MeshEditInfo::NodePanel) && !busy && editing.is_some_and(MeshEditState::nodes_open)
            || matches!(item, MeshEditInfo::PaintPanel) && !busy && editing.is_some_and(MeshEditState::paint_open);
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
            MeshEditAction::Kind(kind) => state.kind == kind,
            MeshEditAction::ToggleSymmetry => state.symmetry_x,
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
