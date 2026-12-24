//! 网格工具栏中的修改器、检查结果和微调行。只展示当前工作网格可执行的命令。
use super::*;
use MeshEditAction as Action;
use ModifierAction as Modifier;

pub(super) fn caption(state: &MeshEditState, action: Action, locale: EditorLocale) -> Option<String> {
    Some(match action {
        Action::Precision(feathrise_editor_mesh_model::precision::Action::Apply) =>
            locale.editor_label(if state.precision.mode == feathrise_editor_mesh_model::precision::Mode::Coordinates {
                "移至坐标"
            } else { "应用变换" }).into(),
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

pub(super) fn modifier_caption(state: &MeshEditState, locale: EditorLocale, menu_open: bool) -> String {
    if state.stale_modifiers() { return locale.editor_label("修改器配方已失效").into(); }
    let Some(current) = state.modifiers() else { return locale.editor_label("修改器").into(); };
    let mut text = if current.subdivisions > 0 {
        locale.format("mesh.modifiers.caption", &[("level", current.subdivisions.to_string())])
    } else { locale.editor_label("修改器").to_owned() };
    if !menu_open {
        for (enabled, label) in [(current.solidify_mm > 0, "实体化"), (current.bevel_mm > 0, "倒角"),
            (current.array_count > 1, "阵列")] {
            if enabled {
                text.push_str(" · ");
                text.push_str(locale.editor_label(label));
            }
        }
    }
    text
}

pub(super) fn setting(state: &MeshEditState, item: &MeshEditInfo, locale: EditorLocale) -> Option<String> {
    let m = state.modifiers().unwrap_or_default();
    Some(match item {
        MeshEditInfo::SolidifyCaption => format!("{} {} mm", locale.editor_label("实体化"), m.solidify_mm),
        MeshEditInfo::BevelCaption => format!("{} {} mm · {} {}", locale.editor_label("倒角"), m.bevel_mm,
            m.bevel_segments, locale.editor_label("段")),
        MeshEditInfo::ArrayCaption => format!("{} ×{} · {} {:.1} m", locale.editor_label("阵列"), m.array_count,
            ["X", "Y", "Z"].get(m.array_axis as usize).copied().unwrap_or("?"), m.spacing_mm as f32 / 1000.),
        _ => return None,
    })
}

pub(super) fn adjustment_caption(state: &MeshEditState, locale: EditorLocale) -> Option<String> {
    let (slide, value, _) = state.adjustment()?;
    Some(if slide { format!("{} {:+.1}%", locale.editor_label("边环滑移"), value * 100.) }
        else { format!("{} {:.3} mm", locale.editor_label("合并距离"), value * 1000.) })
}
