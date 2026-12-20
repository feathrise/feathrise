//! 三种网格编辑入口共用的建模算法。宿主只注册计算能力，场景仍独占输入、预览与历史。
mod brush;
mod loops;
mod proportional;
mod quality;
mod sculpt;
mod topology_ops;
mod transform;

use bevy::prelude::{App, Plugin};
use feathrise_editor_mesh_model::{MeshOperations, TopologyOperations};

pub const OPERATIONS: MeshOperations = MeshOperations {
    transform: transform::native_positions,
    brush: &brush::BRUSH,
    check: quality::check,
    topology: &TopologyOperations {
        shape: topology_ops::shape_native_checked,
        subdivide: topology_ops::subdivide_native,
        join: topology_ops::join_triangles::join,
        extrusion_normal: topology_ops::extrusion_normal_native,
        extrude: topology_ops::extrude_native,
        knife: topology_ops::knife_native,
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
