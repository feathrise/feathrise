//! 场景、场景引用和独立 GLB 共同安装的网格显示交接。源文档、标签和历史由各自会话管理。

mod candidate;
mod candidate_asset;
mod geometry_swap;
mod hierarchy_watch;
mod instance_scan;
mod mesh_equivalence;
mod primitive_copy;
#[cfg(test)]
mod primitive_visibility_tests;
mod retirement;
#[cfg(test)]
mod candidate_first_watch_tests;
#[cfg(test)]
mod geometry_tests;
#[cfg(any(test, feature = "test-support"))]
pub mod test_glb;

use bevy::prelude::*;
use feathrise_editor_animation_model::surface::SurfaceChange;
use feathrise_editor_mesh_projection_model::{group_watch, mesh_asset_versions, MeshProjection};

/// 实例、图元、候选与回收使用同一份操作和监听。只在宿主装配一次，文档适配器不重复安装。
pub struct MeshProjectionPlugin;

impl Plugin for MeshProjectionPlugin {
    fn build(&self, app: &mut App) {
        instance_scan::install_instance_origins(app);
        hierarchy_watch::install_hierarchy_watch(app.world_mut());
        mesh_asset_versions::install(app);
        mesh_asset_versions::install_gltf_assets(app);
        group_watch::install(app);
        app.insert_resource(operations())
            .add_message::<SurfaceChange>()
            .add_systems(Update, retirement::release_retained_assets);
    }
}

fn operations() -> MeshProjection {
    MeshProjection {
        assets: &candidate_asset::Loader,
        primitives: &primitive_copy::Assembler,
        scan: instance_scan::advance,
        compare: mesh_equivalence::begin,
        compare_content: mesh_equivalence::begin_content,
        swap: geometry_swap::begin,
        prepare: candidate::prepare,
        reclaim: retirement::reclaim,
    }
}
