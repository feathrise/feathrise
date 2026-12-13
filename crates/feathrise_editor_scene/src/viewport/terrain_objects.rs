//! 地形对象变换和兼容体素的选择提示。高度地形向公共描边提供真实渲染网格。
use super::tool_preview::AuthorToolFrame;
use feathrise_author_tools::{AuthorTool, SelectionPreview};
use crate::{
    authoring::EditorAuthoringSession, resources::SceneEditorState,
    ui::terrain_objects::TerrainObjectsEditorState,
};
use bevy::prelude::*;

pub(crate) fn install(app: &mut App) {
    super::terrain_transform::install(app);
    super::water_transform::install(app);
    app.add_systems(Update, draw.run_if(super::context::scene_document).in_set(crate::SceneEditorSystemSet::Presentation));
}

fn draw(
    editor: Res<SceneEditorState>,
    session: Res<EditorAuthoringSession>,
    selection: Res<TerrainObjectsEditorState>,
    preview: Res<feathrise_scene::TerrainObjectTransformPreview>,
    candidates: Res<super::LayerCandidateState>,
    mut tools: ResMut<AuthorToolFrame>,
) {
    if !editor.open {
        return;
    }
    let Some(object) = crate::ui::terrain_objects::selected(&session, &selection) else {
        return;
    };
    if object.voxel.is_none() || !object.enabled || selection.hidden.contains(&object.id) {
        return;
    }
    if !matches!(&candidates.selected, Some(super::LayerTarget::TerrainObject(id)) if id == object.id.as_str())
    {
        return;
    }
    let Some(voxel) = &object.voxel else { return; };
    let min = Vec3::from_array(voxel.min);
    let max = Vec3::from_array(voxel.max);
    let matrix = preview
        .for_object(&session.draft.as_ref().unwrap().scene_id, &object.id)
        .unwrap_or(object.transform)
        .as_transform()
        .to_matrix();
    let half = (max - min) * 0.5;
    tools.push(AuthorTool::Selection(SelectionPreview {
        target: format!("terrain:{}/{}", session.draft.as_ref().unwrap().scene_id.as_str(), object.id.as_str()),
        center: matrix.transform_point3((min + max) * 0.5).to_array(),
        half_axes: [Vec3::X * half.x, Vec3::Y * half.y, Vec3::Z * half.z]
            .map(|axis| matrix.transform_vector3(axis).to_array()),
        color: Color::srgb(0.745, 0.529, 0.243).to_linear().to_f32_array(),
    }));
}
