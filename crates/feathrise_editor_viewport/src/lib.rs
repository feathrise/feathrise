//! 编辑器公共三维视口渲染。场景、模型与动画工具向同一个前景通道发布画面。

mod camera;
mod foreground;
mod navigation;
mod orientation_axis;
mod resources;
mod tools;
mod transform;
#[cfg(test)]
mod tests;

use bevy::{prelude::*, render::{RenderApp, extract_resource::ExtractResourcePlugin}};
use feathrise_editor_animation_model::gizmo::resources::{Foreground, ToolRenderer};
use feathrise_editor_core::viewport::{ExtractedForeground, ViewportControls};

pub use orientation_axis::axis_angles;
pub use tools::{draw_move, draw_scale_center};

fn controls() -> ViewportControls {
    ViewportControls {
        navigate: navigation::navigate,
        spawn_axis: orientation_axis::spawn_orientation_axis,
        align_axis: orientation_axis::align_axis,
        sync_axis: orientation_axis::sync_orientation_nodes,
        project: camera::project,
    }
}

fn renderer() -> ToolRenderer {
    ToolRenderer { handles: transform::draw, draw: tools::draw }
}

pub struct ViewportPlugin;

impl Plugin for ViewportPlugin {
    fn build(&self, app: &mut App) {
        app.insert_resource(controls()).insert_resource(renderer()).init_resource::<Foreground>();
        if app.get_sub_app(RenderApp).is_some() {
            app.add_plugins(ExtractResourcePlugin::<ExtractedForeground, Foreground>::default());
        }
        foreground::install(app);
    }
}
