//! 普通网格、地形和空气墙共享相机的投影描边。各来源只提供已显示的网格实体。

use super::{
    LayerCandidateState, LayerTarget,
    components::{ViewportCamera, ViewportHost},
    context::ActiveDocument,
    placement_selection::{
        PlacementSelectionFrame, SelectedPlacementViewportState,
        transformed_placement_bounds,
    },
    tool_preview::{self, AuthorToolFrame},
};
use crate::{
    authoring::{EditorAuthoringSession, mesh_edit::MeshEditState},
    resources::SceneEditorState,
    ui::{asset_preview::DisplayedModel, terrain_objects::{self, TerrainObjectsEditorState}},
};
use bevy::{
    camera::{primitives::Aabb, visibility::VisibilitySystems}, ecs::system::SystemParam,
    prelude::*, transform::TransformSystems,
};
use feathrise_author_tools::{AuthorTool, SelectionPreview};
use feathrise_editor_core::EditorSettings;
use {feathrise_scene::author_view::SelectionOutline, feathrise_scene_queries::TerrainObjectQueries};

pub(crate) use feathrise_editor_scene_model::selection::projection::{selection_color, outline_color, SelectionMeshes, Unavailable};
mod node;

#[derive(Default, Resource)]
pub(crate) struct WallOutline(pub Vec<Entity>);

pub(crate) fn install(app: &mut App) {
    #[cfg(test)]
    if !app.is_plugin_added::<feathrise_editor_selection::SelectionPlugin>() {
        app.add_plugins(feathrise_editor_selection::SelectionPlugin);
    }
    app.init_resource::<WallOutline>().add_systems(PostUpdate, sync
        .after(TransformSystems::Propagate)
        .after(VisibilitySystems::VisibilityPropagate)
        .before(tool_preview::configure_host));
}

/// 工程 3D 仍需完整范围和稳定标识供宿主解析，编辑器相机只显示一种选择反馈。
pub(super) fn present(
    sources: &[Entity], frame: Option<PlacementSelectionFrame>, color: LinearRgba,
    embedded: bool, tools: &mut AuthorToolFrame, target: impl FnOnce() -> String,
) -> Option<SelectionOutline> {
    if (embedded || sources.is_empty()) && let Some(PlacementSelectionFrame { center, size }) = frame {
        // 薄片没有厚度，人为拉开前后面会让一张蒙皮平面显示成两个错位线框。
        let half = size * 0.5;
        tools.push(AuthorTool::Selection(SelectionPreview {
            target: target(), center: center.to_array(),
            half_axes: [Vec3::X * half.x, Vec3::Y * half.y, Vec3::Z * half.z].map(|v| v.to_array()),
            color: color.to_f32_array(),
        }));
    }
    (!sources.is_empty()).then(|| SelectionOutline::new(sources.to_vec()).with_color(color))
}

#[derive(SystemParam)]
struct SceneSelection<'w, 's> {
    session: Res<'w, EditorAuthoringSession>,
    candidates: Res<'w, LayerCandidateState>,
    placements: Res<'w, SelectedPlacementViewportState>,
    walls: Res<'w, WallOutline>,
    terrain_selection: Res<'w, TerrainObjectsEditorState>,
    terrain: TerrainObjectQueries<'w, 's>,
}

impl SceneSelection<'_, '_> {
    fn outline(&self, color: LinearRgba, embedded: bool, tools: &mut AuthorToolFrame) -> Option<SelectionOutline> {
        match self.candidates.selected.as_ref() {
            Some(LayerTarget::TerrainObject(id)) => {
                let draft = self.session.draft.as_ref()?;
                let object = terrain_objects::selected(&self.session, &self.terrain_selection)?;
                if id != object.id.as_str() || !object.enabled || self.terrain_selection.hidden.contains(&object.id) {
                    return None;
                }
                let entity = self.terrain.height_render_entity(&draft.scene_id, &object.id)?;
                Some(SelectionOutline::new(vec![entity]).with_color(color))
            }
            Some(LayerTarget::Boundary(_)) => {
                (!self.walls.0.is_empty()).then(|| SelectionOutline::new(self.walls.0.clone()).with_color(color))
            }
            _ => {
                let identity = self.placements.resolved_identity.as_ref()?;
                present(&self.placements.outline_sources, self.placements.frame, color, embedded, tools, ||
                    format!("placement:{}/{}/{}/{}", identity.scene_id.as_str(), identity.placement_id,
                        identity.node_path.join("/"), identity.mesh_name))
            }
        }
    }
}

fn sync(
    mut commands: Commands,
    cameras: Query<(Entity, &ViewportCamera, &Camera, Option<&SelectionOutline>)>,
    document: ActiveDocument,
    editor: Res<SceneEditorState>,
    mesh_edit: Res<MeshEditState>,
    scene: SceneSelection,
    model: DisplayedModel,
    mut node: node::SelectedNodeMeshes,
    meshes: SelectionMeshes,
    mut tools: ResMut<AuthorToolFrame>,
    settings: Option<Res<EditorSettings>>,
    snapshot: Option<Res<feathrise_editor_scene_model::embedded::EmbeddedSnapshotState>>,
) {
    let color = selection_color(settings.as_deref());
    let embedded = snapshot.is_some_and(|state| state.enabled);
    let document = document.host();
    let enabled = editor.open && !editor.close_requested && !editor.scene_transition_in_progress && !mesh_edit.active();
    // 同一相机退出对象模式、切标签或隐藏后必须清掉上一帧轮廓。
    for (entity, host, camera, current) in &cameras {
        let outline = (enabled && document == Some(host.0) && (camera.is_active || embedded))
            .then(|| match host.0 {
                ViewportHost::Scene => scene.outline(color, embedded, &mut tools),
                ViewportHost::Asset => {
                    let selected = model.selected()?;
                    let mut outline = Vec::new();
                    let frame = node.project(&selected, &meshes, &mut outline);
                    present(&outline, frame, color, false, &mut tools, || format!("node:{}", selected.entity))
                }
            }).flatten();
        if current != outline.as_ref() {
            if let Some(outline) = outline {
                commands.entity(entity).insert(outline);
            } else {
                commands.entity(entity).remove::<SelectionOutline>();
            }
        }
    }
}
