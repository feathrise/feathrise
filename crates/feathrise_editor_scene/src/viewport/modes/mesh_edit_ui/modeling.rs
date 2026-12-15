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

pub(super) fn caption(state: &MeshEditState, action: Action, locale: EditorLocale) -> Option<String> {
    Some(match action {
        Action::SelectIssue(issue) => format!("{} {}", locale.editor_label(issue.label()), state.issue_count(issue)),
        Action::AdjustParameter(delta) => {
            let (slide, ..) = state.adjustment()?;
            if slide { format!("{delta:+}%") } else { format!("{:+.1} mm", delta as f32 / 10.) }
        }
        Action::Modifier(Modifier::ToggleBase) => locale.editor_label(if state.modifiers()?.show_base {
            "显示结果"
        } else { "编辑基础" }).into(),
        Action::Modifier(Modifier::Apply) => locale.editor_label(if state.stale_modifiers() { "保留结果" } else { "应用" }).into(),
        _ => return None,
    })
}

pub(super) fn modifier_caption(state: &MeshEditState, locale: EditorLocale) -> String {
    if state.stale_modifiers() { return locale.editor_label("修改器配方已失效").into(); }
    let Some(current) = state.modifiers() else { return locale.editor_label("修改器").into(); };
    locale.format("mesh.modifiers.caption", &[("level", current.subdivisions.to_string())])
}

pub(super) fn adjustment_caption(state: &MeshEditState, locale: EditorLocale) -> Option<String> {
    let (slide, value, _) = state.adjustment()?;
    Some(if slide { format!("{} {:+.1}%", locale.editor_label("边环滑移"), value * 100.) }
        else { format!("{} {:.3} mm", locale.editor_label("合并距离"), value * 1000.) })
}
