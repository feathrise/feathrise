//! F12局部体积雕刻：后台计算→真实碰撞与高度面联合采用→单笔历史→原子保存。
mod adoption;
mod input;
mod lifecycle;
mod native_fields;
mod spatial;
use crate::SceneEditorSystemSet;
use bevy::prelude::*;
use feathrise_editor_scene_queries::volume_sculpt as types;
pub(crate) use types::{VolumeAuthoringState, VolumeSaveFile, VolumeSculptChange};

#[cfg(test)]
pub(crate) fn run_brush_for_test(world: &mut World) {
    use bevy::ecs::system::RunSystemOnce;
    world.insert_resource(feathrise_editor_volume_sculpt::VOLUME_SCULPT_TOOLS);
    world.run_system_once(input::brush).unwrap();
}

pub(crate) fn install(app: &mut App) {
    app.init_resource::<native_fields::NativeFieldGesture>()
        .add_systems(
            Update,
            lifecycle::poll
                .in_set(SceneEditorSystemSet::Tasks)
                .after(super::poll_draft_load)
                .before(super::start_draft_save),
        )
        .add_systems(
            Update,
            adoption::validate
                .after(SceneEditorSystemSet::Tasks)
                .before(feathrise_scene::TerrainTopologySystems::Collect)
                .before(SceneEditorSystemSet::Cursor),
        )
        .add_systems(
            Update,
            adoption::acknowledge
                .after(adoption::validate)
                .after(feathrise_scene::TerrainTopologySystems::Publish)
                .before(SceneEditorSystemSet::Cursor),
        )
        .add_systems(
            Update,
            lifecycle::history
                .in_set(SceneEditorSystemSet::Input)
                .before(super::apply_undo_redo),
        )
        .add_systems(
            Update,
            input::brush
                .in_set(SceneEditorSystemSet::Presentation)
                .after(crate::viewport::resolve_vegetation_ground_cursor),
        )
        .add_systems(
            Update,
            native_fields::input
                .in_set(SceneEditorSystemSet::Cursor)
                .after(crate::viewport::source_fence::update)
                .before(crate::viewport::select_editor_viewport_content)
                .run_if(crate::scene_residency::document_active),
        );
}

#[cfg(test)]
pub(crate) fn test_terrain_canvas(draft: &mut super::resources::EditorSceneDraft, slot: usize) {
    use feathrise_scene_content::{SceneTerrainKind, TerrainId};
    use std::sync::Arc;
    if draft.manifest.terrains.is_none() {
        draft.folder = "scenes/命名场景".into();
        let mut owner = draft.manifest.terrain_objects_for_edit()[0].clone();
        owner.id = TerrainId::parse("volume-a").unwrap();
        owner.terrain.kind = SceneTerrainKind::SparseClipmap;
        let mut active = owner.clone();
        active.id = TerrainId::parse("volume-b").unwrap();
        draft.manifest.terrains = Some(Arc::from([owner, active]));
    }
    let active = &draft.manifest.terrains.as_ref().unwrap()[slot];
    draft.terrain_documents.active = Some(
        crate::authoring::terrain_documents::TerrainDocumentIdentity {
            manifest: active.source_manifest(&draft.manifest),
            definition: Arc::new(active.clone()),
            folder: active.private_folder(&draft.scene_id),
        },
    );
}
