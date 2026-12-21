//! F4 与作者会话的衔接。只在显示刷新点临时借用报告数据，逐档应用独立于面板显隐。

use crate::{
    authoring::{self, EditorAuthoringSession, EditorSceneDraft, GlobalEnvironmentAuthoringState,
        VegetationPreviewState, WaterPreviewState},
    resources::SceneEditorState,
};
use bevy::prelude::*;
use feathrise_atmosphere::{WeatherDebugOverride, WeatherState};
use feathrise_editor_monitor_model::*;
use feathrise_fps_display::{LodControlApplySet, LodControlPresetBindings};
use feathrise_scene_content::SceneId;

pub(super) fn install(app: &mut App) {
    app.configure_sets(Update, MonitorRefreshSet.after(authoring::start_vegetation_preview_rebuild))
        .add_observer(refresh_report)
        .add_systems(PostUpdate, sync_author_lods.after(LodControlApplySet).before(MonitorLodSet));
}

fn vegetation_source(draft: &EditorSceneDraft, index: usize) -> VegetationSource<'_> {
    VegetationSource {
        asset: draft.vegetation.as_ref(),
        selected: authoring::selected_vegetation_layer(draft, index),
    }
}

fn sync_author_lods(
    editor: Res<SceneEditorState>,
    session: Res<EditorAuthoringSession>,
    bindings: Option<Res<LodControlPresetBindings>>,
    mut last: Local<Option<(usize, bool)>>,
    mut lods: ResMut<AuthorLods>,
) {
    // 鼠标移动也会改变编辑器资源，只跟踪图层选择和分类移除边沿。
    let key = (editor.selected_vegetation_layer, bindings.is_some());
    if *last == Some(key) && !session.is_changed() && bindings.as_ref().is_none_or(|b| !b.is_changed()) {
        return;
    }
    *last = Some(key);
    let source = session.draft.as_ref().map(|draft| vegetation_source(draft, key.0)).unwrap_or_default();
    let targets = (lods.resolve)(source, bindings.as_deref());
    if targets != lods.targets {
        lods.targets = targets;
    }
}

fn refresh_report(
    request: On<RefreshReport>,
    editor: Res<SceneEditorState>,
    session: Res<EditorAuthoringSession>,
    vegetation: Res<VegetationPreviewState>,
    water: Res<WaterPreviewState>,
    environment: Option<Res<GlobalEnvironmentAuthoringState>>,
    weather: Res<WeatherState>,
    weather_override: Res<WeatherDebugOverride>,
    bindings: Option<Res<LodControlPresetBindings>>,
    mut texts: Query<&mut Text>,
) {
    let Ok(mut text) = texts.get_mut(request.text) else { return; };
    let draft = session.draft.as_ref().map(|draft| DraftView {
        scene_id: &draft.scene_id,
        folder: &draft.folder,
        manifest: &draft.manifest,
        placements: &draft.placements,
        portals: &draft.portals,
        boundaries: draft.boundaries.as_ref(),
        boundary_heights: |path| {
            let shape = authoring::boundary::BoundaryShape::from(path);
            (shape.bottom, shape.top)
        },
        boundaries_dirty: draft.boundaries_dirty,
        environment_dirty: draft.environment_dirty,
        terrain_dirty: draft.terrain_dirty,
        height_samples: draft.heights.as_ref().map(|h| h.len()),
        surface: draft.surface.as_ref(),
        surface_dirty: draft.surface_dirty,
        weight_bytes: draft.surface_weights.as_ref().map(|w| w.len()),
        index_bytes: draft.surface_indices.as_ref().map(|i| i.len()),
        vegetation: vegetation_source(draft, editor.selected_vegetation_layer),
        vegetation_density_stats: &draft.vegetation_density_stats,
        vegetation_nonzero_layers: draft.vegetation_nonzero_layers.len(),
        vegetation_preview: &*vegetation,
        water: draft.water.as_ref(),
        water_masks: &draft.water_masks,
        water_dirty_layers: draft.water_dirty_layers.len(),
        water_preview: water_preview(&water, &draft.scene_id, session.water_revision, session.terrain_revision),
    });
    let report = (request.render)(&ReportInput {
        editor: EditorView {
            open: editor.open,
            dirty: editor.dirty,
            brush_radius: editor.brush_radius,
            brush_strength: editor.brush_strength,
        },
        session: SessionView {
            draft,
            saving: session.saving,
            revision: session.revision,
            placement_structure_revision: session.placement_structure_revision,
            placement_previews: session.placement_previews.len(),
            portal_previews: session.portal_previews.len(),
            undo: session.undo.len(),
            redo: session.redo.len(),
            boundary_revision: session.boundary_revision,
            terrain_revision: session.terrain_revision,
            surface_revision: session.surface_revision,
            vegetation_revision: session.vegetation_revision,
            vegetation_compiled_revision: session.vegetation_compiled_revision,
            water_revision: session.water_revision,
            environment_revision: session.environment_revision,
        },
        bindings: bindings.as_deref(),
        environment: environment.as_ref().map(|global| &global.draft),
        weather: &weather,
        weather_override: &weather_override,
    });
    if text.as_str() != report { **text = report; }
}

impl VegetationPreview for VegetationPreviewState {
    fn totals(&self, scene: &SceneId) -> (usize, u64) {
        self.layers.values().filter(|layer| &layer.scene_id == scene)
            .fold((0, 0), |(count, total), layer| {
                (count + 1, total.saturating_add(layer.instance_count as u64))
            })
    }

    fn layer(&self, scene: &SceneId, id: &str, revision: u64) -> MeshPreview {
        MeshPreview {
            active: self.layers.get(id).filter(|active| &active.scene_id == scene).map(|active| ActiveMesh {
                applied_revision: active.applied_revision,
                instance_count: active.instance_count,
                batch_count: active.batch_count,
                render_node_count: active.render_node_count,
            }),
            installing: self.install.as_ref().filter(|install| {
                &install.scene_id == scene && install.layer_id == id && install.revision == revision
            }).map(|install| (install.cursor, install.build.transforms.len())),
            computing: self.task.is_some() && self.desired_scene_id.as_ref() == Some(scene)
                && self.desired_layer_id.as_deref() == Some(id) && self.desired_revision == revision,
        }
    }
}

fn water_preview(water: &WaterPreviewState, id: &SceneId, revision: u64, terrain: u64) -> WaterPreview {
    WaterPreview {
        ready: water.ready_for(id, revision, terrain),
        failed: water.failed_for(id, revision, terrain),
        in_flight: water.task.is_some() || water.pending.is_some(),
        computing: water.task.is_some() && water.desired_scene_id.as_ref() == Some(id)
            && water.desired_water_revision == revision && water.desired_terrain_revision == terrain,
        pending: water.pending.as_ref().filter(|pending| {
            &pending.source.scene_id == id && pending.water_revision == revision && pending.terrain_revision == terrain
        }).map(|pending| WaterInstall {
            remaining: pending.remaining.len(),
            staged: pending.staged.len(),
            triangle_count: pending.triangle_count,
        }),
        spawns: water.spawns.len(),
    }
}

#[cfg(test)]
mod tests;
