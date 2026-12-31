//! 独立宿主将只读场景来源交给工程视口。注册本身不启动捕获，也不改变草稿或历史。
mod overlays;
mod placement;
mod snapshot;
#[cfg(test)]
mod tests;

use crate::authoring::EditorAuthoringSession;
use bevy::prelude::*;
use feathrise_editor_scene_model::embedded::{LiveScene, PreviewRead, ScenePreviewSources};
use feathrise_scene_content::SceneInstanceId;

pub(crate) const SOURCES: ScenePreviewSources = ScenePreviewSources {
    identity: snapshot::source_identity,
    busy_reason: snapshot::busy_reason,
    snapshot_header: snapshot::header,
    snapshot_draft: snapshot::draft,
    live,
    subscene_target,
    placement: placement::current,
    author_revision: placement::author_revision,
    authority: placement::authority,
    final_member: placement::final_member,
};

pub struct ScenePreviewSourcesPlugin;

/// 场景动画由运行端从已保存的主 GLB 加载。摆放快照获采用不能证明动画草稿也已生效。
pub fn has_unsaved_scene_motion(world: &World, scene_id: &str) -> bool {
    world.get_resource::<EditorAuthoringSession>().and_then(EditorAuthoringSession::draft)
        .is_some_and(|draft| draft.scene_id.as_str() == scene_id && draft.motion.dirty)
}

impl Plugin for ScenePreviewSourcesPlugin {
    fn build(&self, app: &mut App) {
        overlays::install(app);
        app.insert_resource(SOURCES).configure_sets(
            Update,
            (
                PreviewRead::Placements
                    .after(crate::viewport::placement_move::handle_placement_move)
                    .after(
                        crate::ui::placement_transform::handle_placement_transform_numeric_input,
                    ),
                PreviewRead::Vegetation.after(crate::authoring::sync_live_blade_density),
            ),
        );
    }
}

fn live(world: &World) -> Option<LiveScene<'_>> {
    let session = world.get_resource::<EditorAuthoringSession>()?;
    let draft = session.draft.as_ref()?;
    if draft.terrain_documents.loading
        || !draft.manifest.is_data_driven()
        || world
            .get_resource::<crate::resources::SceneEditorState>()
            .is_some_and(|editor| editor.scene_transition_in_progress)
    {
        return None;
    }
    Some(LiveScene {
        scene_id: &draft.scene_id,
        manifest: &draft.manifest,
        active: draft
            .terrain_documents
            .active
            .as_ref()
            .map(|active| &active.definition.id),
        terrain_revision: session.terrain_revision,
        vegetation_structure_revision: session.vegetation_structure_revision,
        vegetation_compiled_structure_revision: session.vegetation_compiled_structure_revision,
        vegetation_compiled_revision: session.vegetation_compiled_revision,
    })
}

fn subscene_target(world: &World) -> Option<SceneInstanceId> {
    let session = world.get_resource::<EditorAuthoringSession>()?;
    world
        .get_resource::<crate::viewport::subscenes::SubsceneTransformState>()
        .and_then(|source| source.embedded_target(session))
        .or_else(|| {
            world
                .get_resource::<crate::ui::subscenes::SubsceneEditorState>()
                .and_then(|source| source.embedded_target(session))
        })
}
