//! 普通网格、地形和空气墙共享相机的投影描边。各来源只提供已显示的网格实体。

use super::{LayerCandidateState, LayerTarget, placement_selection::SelectedPlacementViewportState};
use crate::{
    authoring::{EditorAuthoringSession, mesh_edit::MeshEditState},
    components::SceneEditorCamera,
    resources::SceneEditorState,
    ui::terrain_objects::{self, TerrainObjectsEditorState},
};
use bevy::prelude::*;
use feathrise_scene::{TerrainObjectQueries, author_view::SelectionOutline};

#[derive(Default, Resource)]
pub(crate) struct WallOutline(pub Vec<Entity>);

pub(crate) fn install(app: &mut App) {
    app.init_resource::<WallOutline>().add_systems(PostUpdate, sync);
}

fn sync(
    mut commands: Commands,
    cameras: Query<(Entity, Option<&SelectionOutline>), With<SceneEditorCamera>>,
    editor: Res<SceneEditorState>,
    session: Res<EditorAuthoringSession>,
    candidates: Res<LayerCandidateState>,
    mesh_edit: Res<MeshEditState>,
    placements: Res<SelectedPlacementViewportState>,
    walls: Res<WallOutline>,
    terrain_selection: Res<TerrainObjectsEditorState>,
    terrain: TerrainObjectQueries,
) {
    let Ok((camera, current)) = cameras.single() else { return; };
    // 点边面模式由公共元素高亮接管。这里只为当前对象提交轮廓，不修改网格和材质。
    let outline = (editor.open && !editor.close_requested && !editor.scene_transition_in_progress
        && !mesh_edit.active())
        .then(|| match candidates.selected.as_ref() {
            Some(LayerTarget::TerrainObject(id)) => {
                let draft = session.draft.as_ref()?;
                let object = terrain_objects::selected(&session, &terrain_selection)?;
                if id != object.id.as_str() || !object.enabled || terrain_selection.hidden.contains(&object.id) {
                    return None;
                }
                let entity = terrain.height_render_entity(&draft.scene_id, &object.id)?;
                Some(SelectionOutline::new(vec![entity]))
            }
            Some(LayerTarget::Boundary(_)) => {
                (!walls.0.is_empty()).then(|| SelectionOutline::new(walls.0.clone()))
            }
            _ if !placements.outline_sources.is_empty() => {
                Some(SelectionOutline::new(placements.outline_sources.clone()))
            }
            _ => None,
        }).flatten();
    if current != outline.as_ref() {
        if let Some(outline) = outline {
            commands.entity(camera).insert(outline);
        } else {
            commands.entity(camera).remove::<SelectionOutline>();
        }
    }
}
