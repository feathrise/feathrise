//! 吸附只使用后台捕获的真实对象或传统网格，查询结果按原光标凭据采用。
mod resources;
pub mod surface;
pub use resources::MeshSnapCursor;

use bevy::prelude::*;
use feathrise_editor_core::{EditorTranslationSnap, viewport::ViewportView};
use feathrise_editor_scene_model::selection::snapping::{
    EditorGridGizmos, EditorGridOutlineGizmos, GridMarker, MeshSnapKey,
};
use feathrise_scene::ClipmapGroundHit;
use feathrise_scene_core::author_view::GridView;
use std::sync::Arc;

/// 旧图保留作者网格路线；独立对象冻结同一份实际采用的查询，不借用当前画布网格。
pub enum SnapSurface {
    Legacy {
        mesh: Arc<feathrise_terrain::TerrainMeshInput>,
        index: Arc<feathrise_terrain::TerrainEditingIndex>,
    },
    Object(feathrise_scene_queries::TerrainObjectRaySnapshot),
}

/// 当前作者地形采样器仅在启动真实高度场补查时冻结。无目标时不复制草稿或分配回调。
pub trait TerrainHeight: Send + Sync {
    fn sample(&self, world_x: f32, world_z: f32) -> Result<f32, String>;
}

pub struct CursorFrame {
    pub current: MeshSnapKey,
    pub source: SnapSurface,
    pub completion: Option<(MeshSnapKey, ClipmapGroundHit)>,
    pub raw_object_snap: Option<EditorTranslationSnap>,
    pub ground_clicked: bool,
    pub pressed: bool,
    pub hovered: bool,
}

#[derive(Resource, Clone, Copy)]
pub struct SnapOperations {
    pub advance: fn(&mut MeshSnapCursor, CursorFrame, &dyn Fn() -> Option<Box<dyn TerrainHeight>>),
    pub reference: fn(ViewportView, f32) -> Option<GridView>,
    pub marker: fn(GridMarker, &mut Gizmos<EditorGridGizmos>, &mut Gizmos<EditorGridOutlineGizmos>),
}
