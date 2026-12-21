//! 输入和历史都依赖当前场景与模式，取消后的迟到请求不得重新授权。
use super::types::*;
use crate::{
    authoring::EditorAuthoringSession, resources::SceneEditorState,
    viewport::spatial_brush::request_matches,
};

/// 取消后仍保留正在运行的任务信用，但迟到的私有版本和最终候选均不能复活本笔。
pub(super) fn request_active(
    state: &VolumeAuthoringState,
    request: &SpatialBrushRequest,
    editor: &SceneEditorState,
    session: &EditorAuthoringSession,
    mode: Option<&crate::viewport::modes::ViewportModeState>,
    spatial: Option<&crate::viewport::spatial_brush::SpatialBrushState>,
) -> bool {
    request_matches(request, editor, session)
        && !session.saving
        && mode.is_none_or(|m| m.mode == crate::viewport::modes::ViewportMode::Edit)
        && spatial.is_none_or(|s| s.enabled())
        && state
            .stroke
            .as_ref()
            .is_some_and(|s| s.revision == session.revision && s.spatial.is_some())
}
