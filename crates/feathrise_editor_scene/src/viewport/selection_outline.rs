//! 普通网格、地形和空气墙共享相机的投影描边。各来源只提供已显示的网格实体。

use super::{
    LayerCandidateState, LayerTarget,
    components::{ViewportCamera, ViewportHost},
    context::ActiveDocument,
    placement_selection::{
        PlacementSelectionFrame, PlacementWorldBounds, SelectedPlacementViewportState,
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
    gltf::GltfMeshName, prelude::*, transform::TransformSystems,
};
use feathrise_author_tools::{AuthorTool, SelectionPreview};
use feathrise_editor_core::{EditorSelectionColor, EditorSettings};
use feathrise_scene::{TerrainObjectQueries, author_view::{SelectionOutline, supports_selection_outline}};

mod candidates;
mod node;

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
    candidates::install(app);
    app.init_resource::<WallOutline>().add_systems(PostUpdate, sync
        .after(TransformSystems::Propagate)
        .after(VisibilitySystems::VisibilityPropagate)
        .before(tool_preview::configure_host));
}

#[derive(Clone, Copy, Debug)]
pub(super) enum Unavailable { Invalid, Hidden }

/// 对象来源只给出图元身份。轮廓和取景读取同一组可见表面，选中不替换或复制材质。
#[derive(SystemParam)]
pub(crate) struct SelectionMeshes<'w, 's> {
    candidates: candidates::Displayed<'w, 's>,
    meshes: Res<'w, Assets<Mesh>>,
    materials: Res<'w, Assets<StandardMaterial>>,
    surfaces: Query<'w, 's, (
        Option<&'static GltfMeshName>, &'static Mesh3d, Option<&'static MeshMaterial3d<StandardMaterial>>,
        &'static GlobalTransform, Option<&'static Aabb>, Option<&'static InheritedVisibility>,
    )>,
}

impl SelectionMeshes<'_, '_> {
    pub(super) fn project(
        &self, entities: impl Iterator<Item = Entity>, expected_name: Option<&str>,
        frame_only: bool, outline: &mut Vec<Entity>,
    ) -> Result<Option<PlacementSelectionFrame>, Unavailable> {
        let mut bounds: Option<PlacementWorldBounds> = None;
        let mut complete = true;
        let mut supported = !frame_only;
        outline.clear();
        for original in entities {
            let Ok(surface @ (name, .., visible)) = self.surfaces.get(original) else {
                outline.clear();
                return Err(Unavailable::Invalid);
            };
            if expected_name.is_some_and(|expected| name.map_or("", |name| name.0.as_str()) != expected) {
                outline.clear();
                return Err(Unavailable::Invalid);
            }
            // 身份始终属于原图元，描边和取景使用当前接管显示的真实表面。
            let (entity, (_, mesh, material, global, aabb, _)) = if visible.is_some_and(|v| !v.get()) {
                let Some(candidate) = self.candidates.visible(original)
                    .and_then(|entity| self.surfaces.get(entity).ok().map(|surface| (entity, surface)))
                else {
                    if expected_name.is_none() { continue; }
                    outline.clear();
                    return Err(Unavailable::Hidden);
                };
                candidate
            } else { (original, surface) };
            if let Some(aabb) = aabb {
                let part = transformed_placement_bounds(global, aabb);
                bounds = Some(bounds.map_or(part, |current| current.merge(part)));
            } else {
                complete = false;
            }
            supported = supported && material.and_then(|handle| self.materials.get(&handle.0))
                .zip(self.meshes.get(&mesh.0))
                .is_some_and(|(material, mesh)| supports_selection_outline(mesh, material));
            if supported { outline.push(entity); }
        }
        // 有变形、裁切或透明材质时整件改用范围，不能只给部分图元描边。
        if !supported { outline.clear(); }
        Ok(bounds.filter(|_| complete).map(PlacementWorldBounds::frame))
    }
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
    snapshot: Option<Res<crate::standalone::embedded_snapshot::EmbeddedSnapshotState>>,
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
