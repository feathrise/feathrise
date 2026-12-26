//! 场景摆放的可视预览与后台计算。持久化、撤销和当前文档的采用门由场景会话统一负责。
mod apply_transform;
mod basic_shapes;
mod batch;
mod grounding;
mod group;
mod guides;
mod instances;
mod selection;
#[cfg(test)]
mod tests;

pub use batch::BATCH;
pub use grounding::GROUNDING;
pub use guides::GUIDES;
pub use selection::LOOKUP;

use bevy::prelude::*;
use feathrise_editor_core::SceneEditorSystemSet;
use feathrise_editor_mesh_projection_model::BuiltinProjection;
use feathrise_editor_scene_model::placement::{
    BasicShapePreview, SampleBasicShape, transform::TransformOperations,
};

pub const TRANSFORMS: TransformOperations = TransformOperations {
    group: group::prepare_group_transform,
    bake: apply_transform::bake,
};

/// 直接读取运行时的摆放根，投影不缓存第二份实例或另行实现几何生成。
pub const BUILTIN_PROJECTION: BuiltinProjection = BuiltinProjection {
    asset_target: |world, root| world.get::<feathrise_scene::ScenePlacementInstance>(root)
        .map(feathrise_scene::ScenePlacementInstance::asset_target),
    generate: feathrise_scene::editable_mesh_mesh,
};

pub struct PlacementPlugin;

impl Plugin for PlacementPlugin {
    fn build(&self, app: &mut App) {
        instances::install(app);
        app.insert_resource(BATCH)
            .insert_resource(BUILTIN_PROJECTION)
            .insert_resource(TRANSFORMS)
            .insert_resource(GROUNDING)
            .insert_resource(GUIDES)
            .insert_resource(LOOKUP)
            .init_resource::<BasicShapePreview>()
            .add_systems(Startup, basic_shapes::setup_preview)
            .add_systems(
                Update,
                basic_shapes::update_preview
                    .after(SampleBasicShape)
                    .in_set(SceneEditorSystemSet::Cursor),
            );
    }
}

#[cfg(feature = "test-support")]
pub mod test_support {
    pub use crate::basic_shapes::{CuboidGhost, PlaneGhost, setup_preview, update_preview};
    pub use crate::batch::{ghost_records, prepare_removal};
    pub use crate::grounding::resolve_batch;
    pub use crate::instances::{
        install_placement_instance_lifecycle, observe_placement_asset_inserted,
        observe_placement_world_inserted, observe_placement_world_ready,
        observe_placement_world_removed, unregister_placement_instance_root,
    };
}
