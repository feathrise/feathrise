//! 场景与体积雕刻共享单帧只读视图，网格和预览由 SDK 的同一联合发布门接收。
use super::Adoption;
use bevy::{ecs::system::SystemParam, prelude::*};
use feathrise_scene::{
    TerrainObjectAuthoringTarget, TerrainObjectClipmapGround, TerrainVolumePreviewRequest,
    TerrainVolumeStreamControl,
};
use feathrise_scene_content::{SceneId, ScenePlacementRecord, TerrainId};

pub struct VolumeDocument<'a> {
    pub scene_id: &'a SceneId,
    pub terrain_id: Option<&'a TerrainId>,
    pub bounds: Rect,
    pub placements: &'a [ScenePlacementRecord],
    pub structure_revision: u64,
}

impl VolumeDocument<'_> {
    pub fn accepts(&self, pending: &Adoption) -> bool {
        if self.placements.get(pending.index) != pending.expected.as_ref()
            || pending
                .expected
                .as_ref()
                .is_some_and(|record| !self.owns(record))
        {
            return false;
        }
        match &pending.next {
            Some(snapshot) => {
                pending.index <= self.placements.len()
                    && pending.bytes.is_some()
                    && self.owns(&snapshot.record)
                    && pending
                        .expected
                        .as_ref()
                        .is_none_or(|record| record.id == snapshot.record.id)
            }
            None => self.placements.len().checked_sub(1) == Some(pending.index),
        }
    }

    /// 无显式地形的旧记录仅归属旧画布，切到另一地形后不能继续采用旧任务。
    pub fn owns(&self, record: &ScenePlacementRecord) -> bool {
        record
            .terrain_patch
            .as_ref()
            .is_some_and(|patch| match patch.terrain_id.as_ref() {
                Some(id) => self.terrain_id == Some(id),
                None => self.terrain_id.is_none_or(|id| *id == TerrainId::legacy()),
            })
    }
}

pub struct VolumeFrame<'a> {
    pub document: Option<VolumeDocument<'a>>,
    pub revision: u64,
    pub save_sequence: u64,
    pub spatial_active: bool,
}

#[derive(Default)]
pub struct VolumeUpdate {
    pub staged: Option<Entity>,
    pub status: Option<String>,
}

#[derive(SystemParam)]
pub struct VolumeRuntime<'w, 's> {
    pub commands: Commands<'w, 's>,
    pub request: ResMut<'w, TerrainVolumePreviewRequest>,
    pub meshes: Option<Res<'w, Assets<Mesh>>>,
    pub materials: Option<ResMut<'w, Assets<StandardMaterial>>>,
    pub material: Local<'s, Option<Handle<StandardMaterial>>>,
    pub ground: Option<TerrainObjectClipmapGround<'w>>,
    pub time: Res<'w, Time<Real>>,
    pub stream: ResMut<'w, TerrainVolumeStreamControl>,
    pub owner: Option<Res<'w, TerrainObjectAuthoringTarget>>,
}
