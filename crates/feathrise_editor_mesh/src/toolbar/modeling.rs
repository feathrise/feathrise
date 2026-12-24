//! 网格工具栏中的修改器、检查结果和微调行。只展示当前工作网格可执行的命令。
use super::*;
use MeshEditAction as Action;
use MeshEditInfo as Info;
use ModifierAction as Modifier;
use feathrise_editor_mesh_model::tools::{BooleanOperation, ObjectAction};

pub(super) fn object_buttons(menu: &mut ChildSpawnerCommands, font: &Handle<Font>, row: &Node) {
    use BooleanOperation::*;
    use ObjectAction::*;
    menu.spawn(row.clone()).with_children(|group| {
        for (label, command) in [("分离选面", Separate), ("标记为 B", MarkOperand), ("清除 B", ClearOperand)] {
            button(group, font, label, Action::Object(command), 68., true, false);
        }
        group.spawn((Info::OperandCaption, Text::default(), TextFont { font: font.clone().into(),
            font_size: 12.0.into(), ..default() }, TextColor(colors::TEXT_ACCENT), Pickable::IGNORE));
        for (label, command) in [("合并 B", Join), ("并集", Boolean(Union)),
            ("差集 A−B", Boolean(Difference)), ("交集", Boolean(Intersection))] {
            button(group, font, label, Action::Object(command), 68., true, false);
        }
    });
}

pub(super) fn spawn(bar: &mut ChildSpawnerCommands, font: &Handle<Font>, row: &Node) {
    let caption = |parent: &mut ChildSpawnerCommands, info| {
        parent.spawn((info, Text::default(), TextFont { font: font.clone().into(), font_size: 12.0.into(), ..default() },
            TextColor(colors::TEXT_ACCENT), TextLayout::no_wrap(), Pickable::IGNORE,
            Node { margin: UiRect::horizontal(px(4)), ..default() }));
    };
    bar.spawn((Info::ModifierControls, row.clone())).with_children(|tools| {
        caption(tools, Info::ModifierCaption);
        for (label, action, width) in [
            ("镜像 X", Modifier::Mirror, 59.), ("细分 −", Modifier::Subdivision(-1), 54.),
            ("细分 +", Modifier::Subdivision(1), 54.), ("编辑基础", Modifier::ToggleBase, 64.),
            ("应用", Modifier::Apply, 42.), ("移除", Modifier::Remove, 42.),
        ] { button(tools, font, label, Action::Modifier(action), width, true, false); }
    });
    // 尺寸和件数分别成组；每个按钮都走同一个受保护的修改器事务。
    bar.spawn((Info::ModifierSteps, row.clone())).with_children(|settings| {
        for (label, step) in [(Info::SolidifyCaption, Modifier::Solidify as fn(i8) -> Modifier),
            (Info::BevelCaption, Modifier::Bevel), (Info::ArrayCaption, Modifier::Array)] {
            settings.spawn(row.clone()).with_children(|tools| {
                let extra: &[(&str, Modifier)] = match label {
                    Info::BevelCaption => &[("段数 −", Modifier::Segments(-1)), ("段数 +", Modifier::Segments(1))],
                    Info::ArrayCaption => &[("换轴", Modifier::Axis), ("间距 −", Modifier::Spacing(-1)), ("间距 +", Modifier::Spacing(1))],
                    _ => &[],
                };
                let sizes: &[(&str, i8)] = if matches!(label, Info::ArrayCaption) { &[("−1", -1), ("+1", 1)] }
                    else { &[("−10", -10), ("−1", -1), ("+1", 1), ("+10", 10)] };
                caption(tools, label);
                for &(label, delta) in sizes {
                    button(tools, font, label, Action::Modifier(step(delta)), 34., true, false);
                }
                for &(label, action) in extra {
                    button(tools, font, label, Action::Modifier(action), 50., true, false);
                }
            });
        }
    });
    bar.spawn((Info::InspectionControls, row.clone())).with_children(|tools| {
        caption(tools, Info::InspectionCaption);
        for issue in MeshIssue::ALL {
            button(tools, font, issue.label(), Action::SelectIssue(issue), 72., true, false);
        }
        button(tools, font, "关闭检查", Action::Inspect, 66., true, false);
    });
    bar.spawn((Info::AdjustmentControls, row.clone())).with_children(|tools| {
        caption(tools, Info::AdjustmentCaption);
        for step in [-10, -1, 1, 10] {
            button(tools, font, "", Action::AdjustParameter(step), 48., true, true);
        }
        button(tools, font, "鼠标调节", Action::PointerParameter, 66., true, true);
    });
}

pub(super) fn dynamic_label(action: Action) -> bool {
    matches!(action, Action::SelectIssue(_) | Action::AdjustParameter(_)
        | Action::Precision(feathrise_editor_mesh_model::precision::Action::Apply)
        | Action::Modifier(Modifier::ToggleBase | Modifier::Apply))
}
