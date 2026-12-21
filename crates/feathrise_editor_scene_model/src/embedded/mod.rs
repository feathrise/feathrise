//! 常驻工程视口只读场景接口。独立宿主挂接数据来源，RPG 不需要安装预览系统。
pub mod overlays;
pub mod placement;
mod snapshot;
pub use snapshot::*;

use bevy::prelude::*;
use feathrise_scene_content::{
    SceneId, SceneInstanceId, SceneManifestAsset, TerrainId,
    embedded_placement_preview::PlacementPreviewFinalMember,
};

/// 由场景端把手势、笔刷完成发布与实际读取系统排序，避免预览插件依赖作者私有系统。
#[derive(SystemSet, Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum PreviewRead {
    Placements,
    Vegetation,
}

/// 连续投影只借用当前有效来源，不读取未提交的完整笔划，也不复制场景记录。
pub struct LiveScene<'a> {
    pub scene_id: &'a SceneId,
    pub manifest: &'a SceneManifestAsset,
    pub active: Option<&'a TerrainId>,
    pub terrain_revision: u64,
    pub vegetation_structure_revision: u64,
    pub vegetation_compiled_structure_revision: u64,
    pub vegetation_compiled_revision: u64,
}

#[derive(Resource)]
pub struct ScenePreviewSources {
    pub identity: fn(&World) -> Option<SourceIdentity>,
    pub busy_reason: fn(&World) -> Option<&'static str>,
    pub snapshot_header: fn(&World) -> Option<SnapshotHeader<'_>>,
    pub snapshot_draft: fn(&World) -> Option<SnapshotDraft<'_>>,
    pub live: fn(&World) -> Option<LiveScene<'_>>,
    pub subscene_target: fn(&World) -> Option<SceneInstanceId>,
    pub placement: fn(&World) -> Result<Option<placement::Source>, String>,
    pub author_revision: fn(&World) -> u64,
    pub authority: fn(&World, &placement::Key) -> Option<[f32; 16]>,
    pub final_member:
        fn(&World, &placement::Source, usize) -> Result<PlacementPreviewFinalMember, String>,
}

impl ScenePreviewSources {
    pub fn live_scene(world: &World) -> Option<LiveScene<'_>> {
        (world.get_resource::<Self>()?.live)(world)
    }
}
