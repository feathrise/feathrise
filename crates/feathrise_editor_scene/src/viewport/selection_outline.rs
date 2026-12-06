//! 普通网格、地形和空气墙共享相机的投影描边。各来源只提供已显示的网格实体。

use super::{LayerCandidateState, LayerTarget, placement_selection::SelectedPlacementViewportState};
use crate::{
    authoring::{EditorAuthoringSession, mesh_edit::MeshEditState},
    components::SceneEditorCamera,
    resources::SceneEditorState,
    ui::terrain_objects::{self, TerrainObjectsEditorState},
};
use bevy::prelude::*;
use feathrise_editor_core::{EditorSelectionColor, EditorSettings};
use feathrise_scene::{TerrainObjectQueries, author_view::SelectionOutline};

pub(crate) fn selection_color(settings: Option<&EditorSettings>) -> LinearRgba {
    outline_color(settings.map_or_else(EditorSelectionColor::default, |settings| settings.editor_selection_color))
}

/// 色块、网格编辑和对象描边从同一组颜色取值，沿用原亮橙色作为旧设置的默认值。
pub(crate) fn outline_color(color: EditorSelectionColor) -> LinearRgba {
    match color {
        EditorSelectionColor::Orange => SelectionOutline::DEFAULT_COLOR,
        EditorSelectionColor::Yellow => LinearRgba::rgb(1.48, 1.02, 0.018),
        EditorSelectionColor::Green => LinearRgba::rgb(0.12, 1.25, 0.19),
        EditorSelectionColor::Cyan => LinearRgba::rgb(0.025, 1.26, 1.46),
        EditorSelectionColor::Violet => LinearRgba::rgb(0.96, 0.21, 1.51),
        EditorSelectionColor::White => LinearRgba::rgb(1.32, 1.32, 1.32),
    }
}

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
    settings: Option<Res<EditorSettings>>,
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
        })
        .flatten()
        .map(|outline| outline.with_color(selection_color(settings.as_deref())));
    if current != outline.as_ref() {
        if let Some(outline) = outline {
            commands.entity(camera).insert(outline);
        } else {
            commands.entity(camera).remove::<SelectionOutline>();
        }
    }
}
