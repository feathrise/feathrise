//! 独立地表编辑实现，预设编辑和作者画布写入与场景宿主并列装配。
mod components;
mod fields;
mod helpers;
mod interaction;
mod layers;
mod paint;
mod persistence;
mod preview;
mod preview_sample;
mod preview_scene;
mod preview_textures;
pub use preview::SurfaceTexturePreview;
mod project_close;
pub use project_close::request_project_save;
mod presentation;
mod terrain;
pub use terrain::TERRAIN_TOOLS;
mod types;
mod vegetation;
pub use vegetation::{VEGETATION_COMPILER, VEGETATION_PRESETS};
mod widgets;
mod workspace;
use bevy::prelude::*;
use feathrise_editor_surface_model::{SurfaceEditorExtension, SurfaceLayerWrites, SurfacePresetEditorState};

/// 独立插件和只安装画布编辑的测试均使用同一套四槽算法。
pub const LAYER_WRITES: SurfaceLayerWrites = SurfaceLayerWrites {
    remove_layer: layers::remove_layer,
    materialize: layers::materialize_snapshot,
    paint: paint::paint_surface_neighborhood,
};

pub struct SurfaceEditorPlugin;
impl Plugin for SurfaceEditorPlugin {
    fn build(&self, app: &mut App) {
        app.init_resource::<SurfacePresetEditorState>()
            .insert_resource(LAYER_WRITES)
            .insert_resource(TERRAIN_TOOLS)
            .insert_resource(VEGETATION_COMPILER)
            .insert_resource(VEGETATION_PRESETS)
            .insert_resource(extension());
        preview_scene::register(app);
    }
}
/// 真实宿主夹具也使用同一函数表；不复制私有实现或建立第二套调度。
pub fn extension() -> SurfaceEditorExtension {
    SurfaceEditorExtension {
        buttons: interaction::handle_buttons,
        text: interaction::handle_text_input,
        persistence: persistence::poll_catalog_write,
        panel: presentation::sync_panel,
        badge: presentation::sync_document_badge,
        styles: presentation::sync_button_styles,
        spawn: workspace::spawn_active_surface_editor,
    }
}
