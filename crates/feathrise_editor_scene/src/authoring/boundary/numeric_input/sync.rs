//! 三个墙体字段共用选择缓存与UI同步；稳定帧只按已核验索引读取当前墙。
use super::{
    BoundaryThicknessInput, BoundaryThicknessInputState, cached_target, rollback,
};
use crate::authoring::resources::EditorAuthoringSession;
use crate::resources::SceneEditorState;
use bevy::prelude::*;
use feathrise_editor_core::{EditorSettings, SceneEditorScrubField};
use feathrise_editor_ui::{
    NumericFieldSync, NumericInputDisabled, NumericInputScrubConfig, NumericInputValue, NumericRefresh, NumericValue,
};
#[allow(clippy::too_many_arguments)]
pub(crate) fn sync_boundary_thickness_input(
    modals: crate::ui::input_ownership::EditorModals,
    mut fields: NumericFieldSync,
    editor: Res<SceneEditorState>,
    mut session: ResMut<EditorAuthoringSession>,
    settings: Res<EditorSettings>,
    mut state: ResMut<BoundaryThicknessInputState>,
    mut inputs: Query<(
        Entity,
        &BoundaryThicknessInput,
        &NumericInputValue,
        Has<NumericInputDisabled>,
        &mut NumericInputScrubConfig,
    )>,
) {
    let enabled =
        !modals.blocks_scene_edit(&editor) && !session.saving;
    if state
        .scrub
        .as_ref()
        .is_some_and(|scrub| !enabled || fields.active_scrub.entity != Some(scrub.entity))
    {
        if let Some(scrub) = state.scrub.take() {
            rollback(&mut session, &scrub);
        } // 丢失松手消息也不能遗留无历史实时值。
    }
    let target = cached_target(&session, &mut state);
    for (entity, field, current, disabled, scrub) in &mut inputs {
        let value = target
            .as_ref()
            .and_then(|(_, index)| {
                session
                    .draft
                    .as_ref()?
                    .boundaries
                    .as_ref()?
                    .paths
                    .get(*index)
            })
            .map(|path| field.0.get(path));
        fields.sync_sensitivity(entity, scrub, &settings, SceneEditorScrubField::BoundaryThickness);
        fields.sync(entity, current, disabled, enabled && value.is_some(),
            Some(NumericValue::F32(value.unwrap_or(0.0))), NumericRefresh::Idle);
    }
}
