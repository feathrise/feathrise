//! 报告只浏览已采用的诊断。定位复用动画片段、通道树和播放头，不创建编辑历史。
use super::{close, current, repair};
use crate::{components::QualityAction, resources::AnimationEditorState, timeline};
use feathrise_editor_animation_model::request::GlbTreeSelection;
use feathrise_editor_ui::{animation_timeline::panel, localization::EditorLocale, round_to_decimals};

pub(crate) fn enabled(state: &AnimationEditorState, action: QualityAction) -> bool {
    use QualityAction::*;
    let Some(report) = current(state) else { return false };
    if state.busy() || !state.visible() { return false; }
    if action == Close { return true; }
    if repair::active(state) {
        return action == Cancel || action == Confirm && repair::ready(state);
    }
    match action {
        Previous => report.index > 0,
        Next => report.index + 1 < report.items.len() + report.gait_skipped.len(),
        Locate | Preview => state.editable() && state.current().is_some_and(|s| s.pose.is_none())
            && report.items.get(report.index).is_some_and(|item| action == Locate || item.repair_key.is_some()),
        _ => false,
    }
}

pub(crate) fn operate(state: &mut AnimationEditorState, action: QualityAction, tree: Option<&mut GlbTreeSelection>) {
    use QualityAction::*;
    // 释放时重新核对报告与草稿，禁用按钮本身不能挡住上一帧已排队的点击。
    if !enabled(state, action) { return; }
    match action {
        Previous | Next => {
            let report = state.quality.as_mut().unwrap();
            report.index = if action == Previous { report.index - 1 } else { report.index + 1 };
            state.changed();
        }
        Locate | Preview => {
            let report = current(state).unwrap();
            let item = report.items[report.index];
            let session = state.current_mut().unwrap();
            // 在时间轴和文件树查看隐藏或锁定的轨道，不调整集合、单显或手动骨架选区。
            if session.clip != item.clip { session.select_clip(item.clip); }
            session.select_channel_row(item.node, item.channel);
            session.locate_node(item.node);
            let mut view = timeline::viewport(session);
            panel::reveal_time(&mut view, item.time);
            timeline::apply_viewport(session, view);
            state.playing = false;
            // GLB 键可以落在小数帧。帧号只供阅读，定位和修复都用原秒值。
            state.seek(item.time);
            state.select_current_clip();
            if let Some(tree) = tree { tree.inspect_animation_node(state); }
            if action == Preview { repair::preview(state); }
        }
        Confirm => repair::confirm(state),
        Cancel => repair::cancel(state),
        Close => close(state),
    }
}

pub(crate) fn summary(state: &AnimationEditorState, locale: EditorLocale) -> String {
    let Some(report) = current(state) else { return String::new() };
    let doc = state.active_document().unwrap();
    let issues = report.items.len();
    let skipped = report.gait_skipped.len();
    let mut text = locale.format("animation.quality.summary", &[
        ("clips", report.clips.to_string()), ("issues", issues.to_string()), ("skipped", skipped.to_string()),
    ]);
    text.push_str(" · ");
    text.push_str(locale.text(if report.loops { "animation.quality.loop" } else { "animation.quality.no_loop" }));
    if !doc.warnings.is_empty() {
        text.push_str(" · ");
        text.push_str(&locale.format("animation.quality.partial", &[("count", doc.warnings.len().to_string())]));
    }
    // 跳过项独立计数，排在全部异常之后，避免把非步态片段当作滑步。
    if let Some(item) = report.items.get(report.index) {
        let (label, measurement) = item.description();
        let frame = round_to_decimals(item.time * state.fps as f32, 3);
        let detail = locale.format("animation.quality.issue", &[
            ("clip", doc.clips[item.clip].name.clone()), ("node", doc.nodes[item.node].name.clone()),
            ("frame", frame.to_string()), ("seconds", format!("{:.4}", item.time)),
            ("kind", locale.editor_label(label).to_owned()), ("value", measurement),
        ]);
        text.push_str(&format!("\n{}/{}  {detail}", report.index + 1, issues));
        if !doc.bone_visible(item.node) { text.push_str(locale.text("rig.collection.is_hidden")); }
        if doc.bone_locked(item.node) { text.push_str(locale.text("rig.collection.is_locked")); }
    } else if let Some((clip, reason)) = report.gait_skipped.get(report.index - issues) {
        let detail = locale.format("animation.quality.skip", &[
            ("clip", doc.clips[*clip].name.clone()), ("reason", locale.editor_notice(reason).into_owned()),
        ]);
        text.push_str(&format!("\n{}/{}  {detail}", report.index - issues + 1, skipped));
    }
    text
}
