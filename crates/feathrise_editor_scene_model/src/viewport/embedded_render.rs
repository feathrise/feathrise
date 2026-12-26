//! 宿主和画面验收共用当前作者相机的只读显示投影。

use super::{SceneEditorViewportState, author_wind_preview_playing};
use bevy::prelude::*;
use feathrise_scene_core::author_view::{
    GridView, ShadingView, TerrainBackfacesPreview, TerrainGridPreview, TerrainShadingPreview,
};

/// 固定小型显示投影；作者库不依赖进程协议，宿主只转换纯值。
pub struct EmbeddedRenderView {
    pub shading: [f32; 4],
    pub wire: [f32; 4],
    pub grid: Option<[[f32; 4]; 4]>,
    pub terrain_flat: bool,
    pub terrain_grid: bool,
    pub terrain_backfaces: bool,
    pub physics_debug: bool,
    pub wind_preview: bool,
}

pub fn capture_render(world: &World) -> Option<EmbeddedRenderView> {
    // 与工具栏及相机位姿共用当前作者相机，切换期间忽略尚未退役的相机。
    let camera = world.get_entity(world.get_resource::<SceneEditorViewportState>()?.camera).ok()?;
    let shading = camera.get::<ShadingView>()?;
    Some(EmbeddedRenderView {
        shading: shading.options.to_array(),
        wire: shading.wire.to_array(),
        grid: camera.get::<GridView>().map(|grid| {
            [
                grid.origin_stride.to_array(),
                grid.plane.to_array(),
                grid.axis_u.to_array(),
                grid.axis_v.to_array(),
            ]
        }),
        terrain_flat: world
            .get_resource::<TerrainShadingPreview>()
            .is_some_and(|view| view.flat),
        terrain_grid: world
            .get_resource::<TerrainGridPreview>()
            .is_some_and(|view| view.visible),
        terrain_backfaces: world
            .get_resource::<TerrainBackfacesPreview>()
            .is_some_and(|view| view.enabled),
        physics_debug: world
            .get_resource::<feathrise_editor_core::EditorSettings>()
            .is_some_and(|settings| settings.scene.show_physics_debug),
        wind_preview: author_wind_preview_playing(camera).unwrap_or_default(),
    })
}
