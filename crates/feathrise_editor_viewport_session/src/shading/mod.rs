//! 公共视口负责着色控件和模型相机的实际渲染设置。
pub(crate) mod camera;
pub(crate) mod ui;
use bevy::prelude::*;
use feathrise_editor_core::SceneEditorSystemSet;
use feathrise_editor_scene_model::viewport::shading::{resources::ShadingMenuState, ApplyShading, ShadingInputs};

pub(super) fn install(app: &mut App) {
    app.add_systems(Update, ui::setup.run_if(resource_exists::<ShadingMenuState>))
        .add_systems(Update, (ui::sync_toolbar_visibility, ui::style, ui::place_overlays, camera::sync)
            .chain().in_set(ApplyShading).in_set(SceneEditorSystemSet::Presentation)
            .run_if(resource_exists::<ShadingInputs>))
        .add_systems(Update, camera::sync_source_environment
            .after(feathrise_atmosphere::WorldTimeSystemSet::ApplyLighting)
            .after(SceneEditorSystemSet::Presentation)
            .run_if(resource_exists::<ShadingInputs>));
}
