//! 场景内置网格、引用模型和独立文件的同一套点边面工具栏。
use bevy::{prelude::*, ui::{FocusPolicy, RelativeCursorPosition}};
use feathrise_editor_core::viewport::ViewportHost;
use feathrise_editor_mesh_model::{MeshElementKind, ShapeEdit, SubdivisionCorner, brush::SculptTip, quality::Issue as MeshIssue,
    toolbar::*, tools::{MeshEditAction, MeshSurfaceAction, ModifierAction, SculptAction}};
use feathrise_editor_ui::{EditorChecked, InteractionButton, UiInteraction, colors, localization::editor_label};

mod modeling;
mod precision;

pub(super) const TOOLBAR: Toolbar = Toolbar { spawn, button };

fn spawn(parent: &mut ChildSpawnerCommands, font: &Handle<Font>, host: ViewportHost) {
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
                ("精确建模", MeshEditAction::Precision(feathrise_editor_mesh_model::precision::Action::Toggle), 68.),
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
            for (label, kind) in [("吸附顶点", MeshElementKind::Vertex), ("吸附边", MeshElementKind::Edge),
                ("吸附面", MeshElementKind::Face)] {
                button(menu, font, label, MeshEditAction::SnapTarget(kind), 80., true, false);
            }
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
            modeling::object_buttons(menu, font, &row);
        }); // 高级入口仍在原工具栏背景内折行，避免单行拉长或浮层溢出窄视口。
        precision::spawn(bar, font, &row);
        modeling::spawn(bar, font, &row);
        subdivision_controls(bar, font);
        join_angle(bar, font);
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
        | MeshEditAction::SnapTarget(_)
        | MeshEditAction::ToggleLinearFalloff | MeshEditAction::Sculpt(SculptAction::Toggle | SculptAction::Mask));
    if checked { button.insert(EditorChecked::default()); }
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

fn join_angle(parent: &mut ChildSpawnerCommands, font: &Handle<Font>) {
    use feathrise_editor_ui::{SliderVisual, spawn_slider_with_visual};
    let style = TextFont { font: font.clone().into(), font_size: 12.0.into(), ..default() };
    parent.spawn((
        MeshEditInfo::JoinControls,
        Node { display: Display::None, width: percent(100), align_items: AlignItems::Center, flex_wrap: FlexWrap::Wrap,
            column_gap: px(6), row_gap: px(4), padding: UiRect::all(px(5)), ..default() },
    )).with_children(|panel| {
        panel.spawn((editor_label("三角面转四边面"), style.clone(), TextColor(colors::TEXT_ACCENT), Pickable::IGNORE));
        panel.spawn((editor_label("最大面夹角"), style.clone(), TextColor(colors::TEXT_MUTED), Pickable::IGNORE));
        panel.spawn((MeshEditInfo::JoinDegrees, Text::default(), style.clone(), TextColor(colors::TEXT_VALUE),
            Node { width: px(34), ..default() }, Pickable::IGNORE));
        panel.spawn(Node { max_width: percent(100), flex_basis: px(140), flex_grow: 1.,
            margin: UiRect::top(px(6)), ..default() }).with_children(|track| {
            spawn_slider_with_visual(track, AngleTrack, AngleThumb, font.clone(), 0., &[],
                SliderVisual { track_width: 190., track_height: 8., thumb_width: 10., thumb_height: 16., ..default() });
        });
        panel.spawn((MeshEditInfo::JoinCounts, Text::default(), style, TextColor(colors::TEXT_PRIMARY),
            Node { width: percent(100), ..default() }, Pickable::IGNORE));
    });
}
