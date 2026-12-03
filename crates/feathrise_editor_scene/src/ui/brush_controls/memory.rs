//! 视口笔刷的工程级记忆。确认值进入作者偏好，工具切换时投影到原有实时笔刷状态。

use bevy::prelude::*;
use feathrise_editor_core::{EditorSettings, SceneBrushPreferences, SceneBrushSettings};
use feathrise_editor_ui::{ActiveNumericInput, ActiveNumericInputScrub, NumericInputSetValue, NumericValue};

use super::{BrushNumericInputState, displayed_value, raw_brush_value, restore_brush_scrub_if_owned};
use crate::components::{SceneEditorBrushSlider, SceneEditorBrushSliderKind};
use crate::resources::SceneEditorState;
use crate::types::EditorTool;

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum BrushGroup {
    Sculpt,
    Surface,
    Vegetation,
}

impl BrushGroup {
    fn for_tool(tool: EditorTool) -> Option<Self> {
        match tool {
            EditorTool::Raise | EditorTool::Lower | EditorTool::Smooth | EditorTool::Flatten => Some(Self::Sculpt),
            EditorTool::Surface => Some(Self::Surface),
            EditorTool::Vegetation => Some(Self::Vegetation),
            _ => None,
        }
    }

    fn values(self, preferences: &SceneBrushPreferences) -> SceneBrushSettings {
        match self {
            Self::Sculpt => preferences.sculpt,
            Self::Surface => preferences.surface,
            Self::Vegetation => preferences.vegetation,
        }
    }

    fn values_mut(self, preferences: &mut SceneBrushPreferences) -> &mut SceneBrushSettings {
        match self {
            Self::Sculpt => &mut preferences.sculpt,
            Self::Surface => &mut preferences.surface,
            Self::Vegetation => &mut preferences.vegetation,
        }
    }
}

pub(super) fn current_group(editor: &SceneEditorState) -> Option<BrushGroup> {
    if editor.domain_brush_active { return None; }
    BrushGroup::for_tool(editor.tool)
}

pub(crate) fn tool_has_brush_memory(tool: EditorTool) -> bool {
    BrushGroup::for_tool(tool).is_some()
}

/// 快捷键从目标工具的确认值计算，允许切工具与快捷键落在同一帧。
pub(crate) fn brush_shortcut_start(
    kind: SceneEditorBrushSliderKind,
    editor: &SceneEditorState,
    settings: &EditorSettings,
) -> f32 {
    use SceneEditorBrushSliderKind::*;
    let Some(group) = current_group(editor) else { return raw_brush_value(kind, editor); };
    let values = group.values(&settings.scene_brushes);
    match kind {
        Radius => values.radius,
        Strength => values.strength,
        _ => raw_brush_value(kind, editor),
    }
}

/// 只保存本次确认的字段。按住期间的其他实时预览不进入后台写者。
pub(crate) fn remember_brush_value(
    kind: SceneEditorBrushSliderKind,
    editor: &SceneEditorState,
    settings: &mut EditorSettings,
) {
    use SceneEditorBrushSliderKind::*;
    let Some(group) = current_group(editor) else { return; };
    let value = raw_brush_value(kind, editor);
    match kind {
        Radius => group.values_mut(&mut settings.scene_brushes).radius = value,
        Strength => group.values_mut(&mut settings.scene_brushes).strength = value,
        TerrainSpeed if group == BrushGroup::Sculpt => settings.scene_brushes.terrain_sculpt_speed = value,
        _ => (),
    }
}

/// 在实际工具和场景交接收口后采用工程偏好，再由原笔刷与数值框读取实时状态。
pub(crate) fn restore_brush_preferences(
    mut editor: ResMut<SceneEditorState>,
    mut state: ResMut<BrushNumericInputState>,
    settings: Res<EditorSettings>,
    active_input: Res<ActiveNumericInput>,
    active_scrub: Res<ActiveNumericInputScrub>,
    sliders: Query<&SceneEditorBrushSlider>,
    mut set_values: MessageWriter<NumericInputSetValue>,
) {
    let next = editor.open.then(|| current_group(&editor)).flatten();
    if state.group == next && state.scene_id == editor.selected_scene_id {
        return;
    }
    // 数值框实体在不同工具间共享，先收口旧手势，连未越过拖动阈值的按下也隔离到松键。
    if let Some(drag) = state.scrub.take() {
        restore_brush_scrub_if_owned(&mut editor, drag);
    }
    if let Some(entity) = active_scrub.entity && let Ok(slider) = sliders.get(entity) {
        state.abort_until_release(entity, slider.0);
    }
    state.group = next;
    state.scene_id.clone_from(&editor.selected_scene_id);
    if let Some(group) = next {
        let values = group.values(&settings.scene_brushes);
        editor.brush_radius = values.radius;
        editor.brush_strength = values.strength;
        if group == BrushGroup::Sculpt {
            editor.terrain_sculpt_speed = settings.scene_brushes.terrain_sculpt_speed;
        }
    }
    if let Some(entity) = active_input.entity && let Ok(slider) = sliders.get(entity) {
        set_values.write(NumericInputSetValue {
            entity,
            value: NumericValue::F32(displayed_value(slider.0, &editor)),
            cancel_edit: true,
        }); // 外部工具切换后，旧字符缓冲不属于新工具，即使显示值相同也要收口。
    }
}
