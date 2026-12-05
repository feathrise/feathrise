//! F12 全局静水外观预设：连续目录、中央多标签表单、引用保护与热采用。

mod assets;
mod components;
mod color_controls;
mod defaults;
mod fields;
mod form;
mod ids;
mod interaction;
mod numeric;
pub(in crate::ui) use components::WaterNumericField;
mod live_preview; // 水体仅提供公共三维视口的内容。
mod persistence;
pub(crate) mod project_close;
mod presentation;
mod scene;
mod types;
mod workspace;
mod widgets;

#[cfg(test)]
mod workbench_tests;

#[cfg(feature = "validation")]
pub(crate) mod validation;

use bevy::prelude::*;
use feathrise_atmosphere::WeatherSystemSet; // 样品相机在正式天气和世界光照得到最终值后再镜像环境。

pub(in crate::ui) use types::SaveWaterPreset;
pub(crate) use scene::{water_preset_feedback, water_preset_panel};
pub(crate) use types::{WaterPresetButton, WaterPresetEditorState};
pub(crate) use workspace::{spawn_active_water_editor, spawn_water_tabs};

use crate::SceneEditorSystemSet;

pub(crate) fn install(app: &mut App) {
    app.init_resource::<WaterPresetEditorState>()
        .add_message::<SaveWaterPreset>()
        .add_observer(color_controls::change)
        .init_resource::<live_preview::WaterPresetLivePreview>() // 活动编辑标签只发布固定样品外观。
        .init_resource::<live_preview::WaterPresetLivePreviewRuntime>() // 样品根与材质保持稳定身份。
        .add_systems(Update, live_preview::setup_live_preview_scene
            .before(crate::game_authoring::AssetPreviewLoading).in_set(SceneEditorSystemSet::Tasks))
        .add_systems(
            Update,
            (interaction::handle_text_input, numeric::read_inputs, interaction::handle_buttons,
                interaction::handle_save.after(crate::ui::actions::handle_editor_action_buttons)
                    .after(crate::ui::actions::handle_editor_shortcuts))
                .chain()
                .after(feathrise_editor_ui::EditorUiSystemSet::NumericInput)
                .in_set(SceneEditorSystemSet::Input),
        )
        .add_systems(
            Update,
            (
                persistence::advance_delete_preflight, // 元数据检查有界推进，完成后才进入原后台写入事务。
                persistence::poll_catalog_write, // 先接收目录热采用，再投影当前完整样品快照。
                live_preview::sync_live_preview_draft,
            )
                .chain()
                .in_set(SceneEditorSystemSet::Tasks),
        )
        .add_systems(
            Update,
            (
                live_preview::sync_live_preview_material, // 只替换固定样品材质并推进可见画面时间。
                live_preview::sync_live_preview_visibility, // 折叠、切页或关闭编辑器后停止样品渲染。
                presentation::sync_panel,
                presentation::sync_document_badge,
                color_controls::sync,
                numeric::sync_values,
                presentation::sync_button_styles,
            )
                .chain()
                .after(crate::ui::vegetation_preset_editor::PresetWorkspaceRebuildSet) // 共享正文提交后再同步页头和按钮，避免丢失换代边沿。
                .in_set(SceneEditorSystemSet::Presentation),
        )
        .add_systems(
            Update,
            live_preview::sync_live_preview_lighting.after(WeatherSystemSet::ApplyEffects), // 映射已采用的地图环境。
        );
}
