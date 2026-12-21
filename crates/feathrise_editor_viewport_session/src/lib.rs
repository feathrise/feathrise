//! 共用相机工厂、实例创建与渲染目标绑定。文档及工具模式由工作台提供。
mod instances;
mod shading;
pub mod wrapping;

use bevy::prelude::*;
use feathrise_editor_core::{SceneEditorSystemSet, viewport::OffscreenCamera};
use feathrise_editor_scene_model::viewport::{ViewportHosts, MountViewport, SCENE_EDITOR_BRUSH_RENDER_LAYER};
use instances::*;

/// 分镜和预览共用的离屏相机。无场景的集成测试也用同一个工厂。
pub const OFFSCREEN_CAMERA: OffscreenCamera = OffscreenCamera {
    brush_layer: SCENE_EDITOR_BRUSH_RENDER_LAYER,
    spawn: spawn_offscreen_camera,
};

pub struct ViewportSessionPlugin;

impl Plugin for ViewportSessionPlugin {
    fn build(&self, app: &mut App) {
        shading::install(app);
        wrapping::install(app);
        app.init_resource::<ViewportHosts>()
            .insert_resource(OFFSCREEN_CAMERA)
            .add_systems(Update, setup_editor_viewport
                .in_set(MountViewport)
                .in_set(SceneEditorSystemSet::Tasks)
                .before(feathrise_editor_domain_api::AssetPreviewLoading))
            .add_systems(PostUpdate, (
                bind_editor_viewport_camera
                    .after(bevy::ui::UiSystems::Layout)
                    .before(bevy::ui::widget::update_viewport_render_target_size),
                sync_editor_viewport_render_size
                    .after(bevy::ui::widget::update_viewport_render_target_size)
                    .before(bevy::asset::AssetEventSystems)
                    .before(bevy::camera::visibility::VisibilitySystems::UpdateFrusta),
            )); // 暖恢复的相机、RTT 与资源提取使用同一帧布局，空布局不触发目标重分配。
    }
}

#[cfg(feature = "test-support")]
pub mod testing {
    pub use super::shading::{camera::sync, ui::{setup,style,place_overlays}};
    pub use super::instances::{bind_editor_viewport_camera, editor_viewport_render_layers, setup_editor_viewport, sync_editor_viewport_render_size};
}
