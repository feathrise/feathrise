//! 三种网格编辑入口共用的建模算法。宿主注册交互、预览和计算能力，场景适配文档与历史。
mod brush;
pub mod overlay;
mod render;
mod surface;
mod toolbar;
mod input;
mod loops;
mod proportional;
mod preview;
pub mod symmetry;
mod quality;
mod sculpt;
mod topology_ops;
mod transform;

#[cfg(feature = "test-support")]
pub use surface::test_support;

use bevy::prelude::{App, Plugin};
use feathrise_editor_mesh_model::{MeshOperations, TopologyOperations};

pub const OPERATIONS: MeshOperations = MeshOperations {
    input: &input::INPUT,
    surface: &surface::SURFACE,
    markers: overlay::build,
    draw: render::draw,
    brush_cursor: render::brush,
    toolbar: &toolbar::TOOLBAR,
    preview: preview::pointer_preview,
    transform: transform::native_positions,
    brush: &brush::BRUSH,
    check: quality::check,
    topology: &TopologyOperations {
        modifier: topology_ops::modifier::evaluate,
        shape: topology_ops::shape_native_checked,
        subdivide: topology_ops::subdivide_native,
        join: topology_ops::join_triangles::join,
        extrusion_normal: topology_ops::extrusion_normal_native,
        extrude: topology_ops::extrude_native,
        knife: topology_ops::knife_native,
        boolean: topology_ops::boolean_native,
        inset: topology_ops::inset_native,
        bevel: topology_ops::bevel_native,
        loop_cut: topology_ops::loop_cut_native,
    },
};

pub struct MeshEditorPlugin;

impl Plugin for MeshEditorPlugin {
    fn build(&self, app: &mut App) {
        app.insert_resource(OPERATIONS);
    }
}
