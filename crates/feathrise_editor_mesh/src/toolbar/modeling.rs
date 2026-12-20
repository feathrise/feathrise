//! 网格工具栏中的修改器、检查结果和微调行。只展示当前工作网格可执行的命令。
use super::*;
use MeshEditAction as Action;
use MeshEditInfo as Info;
use ModifierAction as Modifier;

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
        | Action::Modifier(Modifier::ToggleBase | Modifier::Apply))
}
