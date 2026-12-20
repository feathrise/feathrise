//! 网格工具栏中的修改器、检查结果和微调行。只展示当前工作网格可执行的命令。
use super::*;
use MeshEditAction as Action;
use ModifierAction as Modifier;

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
