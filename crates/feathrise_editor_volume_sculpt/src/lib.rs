//! 局部雕刻和独立体素共用地形核心。作者宿主只负责冻结输入与确认场景回执。
mod jobs;
mod lifecycle;
mod native;
mod native_fields;
mod preview;
mod publish;
mod save;
mod segment;
mod source;
mod spatial;
mod streamed;
mod voxel;

use bevy::{
    prelude::*,
    tasks::{AsyncComputeTaskPool, IoTaskPool},
};
use feathrise_editor_core::SceneEditorSystemSet;
use feathrise_editor_scene_queries::volume_sculpt::{VolumeAuthoringState, VolumeSculptTools};

pub struct VolumeSculptPlugin;

pub const VOLUME_SCULPT_TOOLS: VolumeSculptTools = VolumeSculptTools {
    edit_voxel: |root, owner, object, input, version| {
        AsyncComputeTaskPool::get().spawn(voxel::edit(root, owner, object, input, version))
    },
    edit_fields: |root, owner, object, input, version| {
        AsyncComputeTaskPool::get().spawn(native_fields::edit_fields(
            root, owner, object, input, version,
        ))
    },
    start_segment: segment::start,
    restore: |snapshot, folder, physics, lods| {
        IoTaskPool::get().spawn(streamed::restore(snapshot, folder, physics, lods))
    },
    poll: lifecycle::poll,
    publish: publish::publish,
    verify: save::verify,
    prepare_verified: save::prepare_verified,
};

impl Plugin for VolumeSculptPlugin {
    fn build(&self, app: &mut App) {
        app.insert_resource(VOLUME_SCULPT_TOOLS)
            .init_resource::<VolumeAuthoringState>()
            .init_resource::<feathrise_scene::TerrainVolumePreviewRequest>()
            .init_resource::<feathrise_scene::TerrainVolumeStreamControl>()
            .add_systems(
                Update,
                sync_stream_control
                    .after(SceneEditorSystemSet::Tasks)
                    .before(feathrise_scene::TerrainVolumeStreamSystems::Drive),
            );
    }
}

fn sync_stream_control(
    state: Res<VolumeAuthoringState>,
    mut control: ResMut<feathrise_scene::TerrainVolumeStreamControl>,
) {
    control.editing = state.busy()
        || (state.unsaved_region.is_some()
            && state.current.as_ref().is_some_and(|s| {
                !matches!(
                    s.source.as_ref(),
                    feathrise_terrain::volume::sparse::VolumeSource::Paged(_)
                )
            }));
    control.excluded = if state.current.is_none() {
        state.unsaved_region.clone()
    } else {
        None
    };
}

#[cfg(feature = "test-support")]
pub mod test_support {
    pub use super::jobs::{edit, edit_layer, open_at, restore};
    pub use super::lifecycle::scan_records;
}
