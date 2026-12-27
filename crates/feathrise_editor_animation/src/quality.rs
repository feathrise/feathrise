//! GLB 动作全片段检查。借用动画作者的唯一任务槽，报告直到整批完成才可见。
use crate::{
    resources::{AnimationEditorState, QualityReport, Retired, TaskResult},
    types::BakeTarget,
};

pub(crate) mod repair;
mod scan;
mod slip;
pub(crate) mod ui;

#[cfg(test)]
mod tests;

pub(crate) fn current(state: &AnimationEditorState) -> Option<&QualityReport> {
    let report = state.quality.as_ref()?;
    // 退出编辑后不显示报告，也不允许继续预览修复。
    (state.editing_animation() && !state.retargeting()
        && state.mix.is_none() && report.matches(state))
        .then_some(report)
}

pub(crate) fn start(state: &mut AnimationEditorState) {
    if state.busy() || !state.visible || !state.editable() || state.retargeting() {
        return;
    }
    if state.current().is_none_or(|s| s.source_changed) {
        state.status = "动作已变化，请重新检查".into();
        return;
    }
    if state.mix.is_some() || state.current().is_some_and(|s| s.pose.is_some()) {
        state.status = "请先关闭动作组合并处理临时姿势".into();
        return;
    }
    let Some(report) = QualityReport::new(state) else { return; };
    state.playing = false;
    if let Err(error) = crate::rig::bake(state, BakeTarget::InspectQuality(Box::new(report))) {
        state.status = error;
    }
}

pub(super) fn inspect(
    document: &crate::data::AnimationDocument,
    mut report: Box<QualityReport>,
    cancel: &std::sync::atomic::AtomicBool,
) -> TaskResult {
    TaskResult::Quality(scan::inspect(document, &mut report, cancel).map(|()| *report))
}

pub(super) fn publish(state: &mut AnimationEditorState, result: Result<QualityReport, String>) {
    // drive 已核对工作路径、代次、取消及来源票据。这里再核对发起检查时的会话，避免同路径重开。
    match result {
        Ok(report) if report.matches(state) && state.mix.is_none() && !state.retargeting()
            && state.current().is_some_and(|s| s.pose.is_none()) =>
        {
            if let Some(previous) = state.quality.replace(report) {
                retire(state, previous);
            }
            state.status = "动作检查完成".into();
        }
        Ok(stale) => {
            retire(state, stale);
            state.status = "动作已变化，请重新检查".into();
        }
        Err(reason) => state.status = reason,
    }
}

fn retire(state: &mut AnimationEditorState, report: QualityReport) {
    // 跳过原因和定位项可能随片段库增长，与文档相同，交给原工作槽后台释放。
    debug_assert!(state.retired.is_none());
    state.retired = Some(Retired::Result(TaskResult::Quality(Ok(report))));
}

pub(crate) fn close(state: &mut AnimationEditorState) {
    if state.busy() { return; }
    repair::cancel(state);
    if let Some(report) = state.quality.take() {
        retire(state, report);
        state.changed();
    }
}

pub(super) fn poll(state: &mut AnimationEditorState, escape: bool) {
    if escape && state.quality_preview.is_some() {
        repair::cancel(state);
    } else {
        repair::poll(state);
    }
    // 左树双击同文件的另一片段会先回到只读。仅在文档版本失效时丢弃报告和页码。
    if state.quality.as_ref().is_some_and(|report| !report.matches(state)) {
        close(state);
    }
}
