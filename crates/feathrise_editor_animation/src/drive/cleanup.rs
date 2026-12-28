//! 复核尚未保存的资源重排。场景宿主分帧检查，历史候选留在原任务槽，保存尚不触及磁盘。

use super::*;

pub(super) fn advance(state: &mut AnimationEditorState, host: &AnimationHost,
    references: Option<&mut CleanupReferences>, escape: bool) -> bool {
    let Some(mut gate) = state.cleanup_gate.take() else { return true; };
    if gate.rejection.is_none() {
        match check(&mut gate, state, host, references, escape) {
            None => {
                state.cleanup_gate = Some(gate);
                return false;
            }
            Some(result) => gate.rejection = result.err(),
        }
    }
    if state.pending_saved_document.is_some() {
        let snapshot = match gate.rejection {
            Some(reason) => Err(reason),
            None => Ok(state.sessions[&gate.path].document.clone()),
        };
        start_save(state, gate.path, gate.origin, snapshot);
    } else {
        // 撤销重做已经在后台准备。未归还工作槽前保留拒绝结果，避免下一帧放行刚取消的候选。
        state.cleanup_gate = Some(gate);
    }
    true
}

fn check(gate: &mut CleanupGate, state: &AnimationEditorState, host: &AnimationHost,
    references: Option<&mut CleanupReferences>, escape: bool) -> Option<Result<(), String>> {
    if escape { return Some(Err("GLB 资源操作已取消".into())); }
    if let Some(reason) = state.cleanup_write_blocker(&gate.path) { return Some(Err(reason.into())); }
    if gate.origin.as_ref().map(|o| &o.project) != host.project_identity.as_ref()
        || state.sessions.get(&gate.path).is_none_or(|s| !gate.version.matches(s) || s.source_changed || s.pose.is_some())
        || host.reserves_file(&gate.path)
    {
        return Some(Err(if gate.source_only { "场景草稿已变化，请重新检查引用" }
            else { "清理预览已过期，请重新检查未使用资源" }.into()));
    }
    // 普通保存无需许可。组合保存一旦失去许可，应在等待期间拒绝，不能退回普通保存。
    if state.pending_saved_document.is_some() && state.transfer_save.is_none()
        && state.sessions[&gate.path].transfer_dirty()
    {
        return Some(Err(TRANSFER_SAVE_CANCELLED.into()));
    }
    let Some(references) = references else {
        return Some(if gate.submitted { Err("场景文档未就绪，请重新检查引用".into()) } else { Ok(()) });
    };
    if gate.origin.is_none() { return Some(Err("GLB 保存目标不属于当前工程资产目录".into())); }
    if !gate.submitted {
        *references = CleanupReferences { review: Arc::downgrade(&gate.impact), result: None };
        gate.submitted = true;
        return None;
    }
    if references.review.as_ptr() != Arc::as_ptr(&gate.impact) {
        return Some(Err("场景草稿已变化，请重新检查引用".into()));
    }
    references.result.clone()
}
