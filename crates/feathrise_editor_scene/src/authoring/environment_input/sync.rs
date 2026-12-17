//! 天空盒环境四个公共数值框的作者值、禁用态和倍率同步。

use bevy::prelude::*; // Commands、Query和资源读取。
use feathrise_editor_core::EditorSettings; // 下一次左右拖动读取持久倍率。
use feathrise_editor_ui::{
    NumericFieldSync, NumericInputDisabled, NumericInputScrubConfig, NumericInputValue,
    NumericRefresh, NumericValue,
}; // 公共模型桥避免直接覆盖字符缓冲。

use super::{
    EnvironmentNumericInput, EnvironmentNumericInputState, authored_target,
    rollback_environment_scrub_if_owned,
}; // 字段身份决定场景作者值与可用性。
use crate::authoring::resources::EditorAuthoringSession; // 当前环境草稿和保存门。
use crate::resources::SceneEditorState; // F12 作者上下文。

/// 选择、撤销、重做、切换场景和设置恢复后同步四个公共根。
pub(crate) fn sync_environment_numeric_inputs(
    modals: crate::ui::input_ownership::EditorModals,
    mut fields: NumericFieldSync,
    editor: Res<SceneEditorState>,                     // F12上下文决定天空作者字段可用性。
    mut session: ResMut<EditorAuthoringSession>,     // 当前草稿；异常隐藏只回滚本天空字段。
    shared: Option<Res<crate::ui::environment::SharedEnvironment>>,
    settings: Res<EditorSettings>,                     // 四个字段各自持久倍率。
    mut state: ResMut<EnvironmentNumericInputState>, // 隐藏稳定帧释放旧身份。
    mut inputs: Query<(
        Entity,
        &EnvironmentNumericInput,
        &NumericInputValue,
        Has<NumericInputDisabled>,
        &mut NumericInputScrubConfig,
    )>, // 四个固定根的小型查询。
) {
    if state.scrub.as_ref().is_some_and(|drag| modals.blocks_scene_edit(&editor) || fields.active_scrub.entity != Some(drag.entity))
        && let Some(drag) = state.scrub.take() && !drag.aborted {
        // 原控件被卸载时可能收不到松手消息，也要撤回临时值并释放等待中的保存。
        rollback_environment_scrub_if_owned(&mut session, &drag);
    }
    if !editor.open && fields.active.entity.is_none() && fields.active_scrub.entity.is_none() {
        state.focus = None;
    }
    let environment = shared.as_deref().and_then(|cache| cache.value()).map(|resolved| &resolved.environment)
        .or_else(|| session.draft.as_ref().map(|draft| &draft.manifest.environment)); // 共享来源回显实际生效的天空值。
    let authored_enabled = authored_target(&session).is_some()
        && !modals.blocks_scene_edit(&editor)
        && !session.saving; // 持久环境只允许动态场景正常作者上下文。
    for (entity, marker, current, disabled, scrub) in &mut inputs {
        let kind = marker.0; // 当前根唯一字段身份。
        let value = kind.displayed_value(environment); // 场景环境原单位显示。
        let should_enable = authored_enabled && value.is_some(); // 固定场景与空草稿禁用天空作者值。
        fields.sync(entity, current, disabled, should_enable,
            Some(NumericValue::F32(value.unwrap_or_default())), NumericRefresh::Idle);
        fields.sync_sensitivity(entity, scrub, &settings, kind.sensitivity_field());
    }
}
