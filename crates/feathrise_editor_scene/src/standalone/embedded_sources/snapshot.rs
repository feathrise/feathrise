//! 作者私有草稿的来源身份与只读借用。跨帧进度和编码结果由独立预览插件持有。
use crate::authoring::{EditorAuthoringSession, GlobalEnvironmentAuthoringState, terrain_documents::{root_water, root_vegetation}};
use bevy::prelude::*;
use feathrise_editor_scene_model::embedded::{SnapshotDraft, SnapshotHeader, SourceIdentity, WaterSource};
use feathrise_scene_content::SparseHeightLiveOverride;

pub(super) fn source_identity(world: &World) -> Option<SourceIdentity> {
    let session = world.get_resource::<EditorAuthoringSession>()?;
    let draft = session.draft.as_ref()?;
    Some(SourceIdentity {
        scene_id: draft.scene_id.clone(),
        glbs: draft.source_glb_edits.identity(),
        active: draft
            .terrain_documents
            .active
            .as_ref()
            .map(|active| active.definition.id.clone()),
        revisions: [
            session.revision,
            session.placement_derived_pose_revision,
            session.scene_objects_revision,
            session.portal_revision,
            session.terrain_revision,
            session.surface_revision,
            session.vegetation_revision,
            session.vegetation_compiled_revision,
            session.vegetation_compiled_structure_revision,
            session.water_revision,
            session.environment_revision,
            session.boundary_revision,
            draft.terrain_documents.root_water_revision,
            world
                .get_resource::<GlobalEnvironmentAuthoringState>()
                .map_or(0, |global| global.revision),
            world
                .get_resource::<SparseHeightLiveOverride>()
                .map_or(0, |height| height.revision()),
        ],
    })
}

pub(super) fn header(world: &World) -> Option<SnapshotHeader<'_>> {
    let draft = world.get_resource::<EditorAuthoringSession>()?.draft.as_ref()?;
    let root = root_vegetation::source(draft)
        .filter(|source| draft.manifest.terrains.is_none() || source.has_document());
    Some(SnapshotHeader {
        domain_dirty: draft.domain_dirty(),
        boundary_path: draft.boundaries.as_ref().map(|_| draft.boundary_asset_path()),
        root_vegetation: root.and_then(|source| source.vegetation),
    })
}

pub(super) fn draft(world: &World) -> Option<SnapshotDraft<'_>> {
    let draft = world.get_resource::<EditorAuthoringSession>()?.draft.as_ref()?;
    let root = root_water::source(draft);
    Some(SnapshotDraft {
        scene_id: &draft.scene_id,
        folder: &draft.folder,
        manifest: &draft.manifest,
        source_glb_edits: &draft.source_glb_edits,
        placements: &draft.placements,
        portals: &draft.portals,
        boundaries: draft.boundaries.as_ref(),
        terrain_manifest: draft.terrain_manifest(),
        terrain_folder: draft.terrain_folder(),
        terrain_values: &draft.terrain_documents.values,
        surface: draft.surface.as_ref(),
        surface_weights: &draft.surface_weights,
        surface_indices: &draft.surface_indices,
        puddle_mask: &draft.puddle_mask,
        vegetation: draft.vegetation.as_ref(),
        vegetation_densities: &draft.vegetation_densities,
        water: WaterSource {
            water: draft.water.as_ref(),
            masks: &draft.water_masks,
            asset_path: &draft.water_asset_path,
        },
        root_water: WaterSource {
            water: root.water,
            masks: root.masks,
            asset_path: root.asset_path,
        },
    })
}

/// 原作者完整笔划/派生事务未结束时保持上一显示值，F12 必须等待当前原始输入形成完整版本。
pub(super) fn busy_reason(world: &World) -> Option<&'static str> {
    let session = world.get_resource::<EditorAuthoringSession>()?;
    let draft = session.draft.as_ref()?;
    // 公共鼠标门也被日志、设置、关闭确认及其静默释放帧占有，只说明输入归属，
    // 不能据此把已经完整的作者数据重新标为pending，或阻止被遮挡视口的首份快照。
    // 此处只等待真实作者事务；数值取消后的按压锁存不再代表临时值尚待提交。
    if world
        .get_resource::<feathrise_editor_ui::ActiveNumericInputScrub>()
        .is_some_and(|scrub| scrub.entity.is_some())
        || world
            .get_resource::<crate::ui::placement_transform::PlacementTransformInputState>()
            .is_some_and(|state| state.transaction_active())
        || world
            .get_resource::<crate::viewport::placement_move::PlacementMoveState>()
            .is_some_and(|state| state.exit_pending())
        || world
            .get_resource::<crate::viewport::subscenes::SubsceneTransformState>()
            .is_some_and(|state| state.transaction_active())
        || crate::viewport::terrain_transform_transaction_active(world)
        || crate::viewport::water_transform_transaction_active(world)
        || world
            .get_resource::<crate::authoring::WaterLevelScrubState>()
            .is_some_and(|scrub| scrub.target.is_some() && !scrub.aborted)
        || world
            .get_resource::<crate::authoring::placement_batch::PlacementBatchState>()
            .is_some_and(|state| state.busy())
        || world
            .get_resource::<crate::ui::scene_objects::SceneObjectState>()
            .is_some_and(|state| state.busy())
        || world
            .get_resource::<crate::ui::terrain_objects::TerrainObjectsEditorState>()
            .is_some_and(|state| state.preparing() || state.brushing || state.documents_loading)
        || crate::ui::scene_documents::SceneMeshGate::scene_changing(world, session)
        || session.saving
        || session.vegetation_cross_busy
        || draft.terrain_documents.loading
        || world
            .get_resource::<crate::resources::SceneEditorState>()
            .is_some_and(|editor| editor.scene_transition_in_progress || editor.save_requested)
        || world
            .get_resource::<crate::authoring::SurfaceBrushStroke>()
            .is_some_and(|stroke| stroke.active)
        || world
            .get_resource::<crate::authoring::VegetationBrushStroke>()
            .is_some_and(|stroke| stroke.active)
        || world
            .get_resource::<crate::authoring::WaterBrushStroke>()
            .is_some_and(|stroke| stroke.active)
        || world
            .get_resource::<crate::authoring::TerrainBrushStroke>()
            .is_some_and(|stroke| stroke.active)
        || world
            .get_resource::<crate::authoring::SurfaceLayerEditTask>()
            .is_some_and(|task| task.is_deleting())
        || world
            .get_resource::<crate::authoring::PuddleAuthoringState>()
            .is_some_and(|state| state.busy())
        || world
            .get_resource::<crate::authoring::sparse_terrain::SparseTerrainAuthoringState>()
            .is_some_and(|state| !state.document_can_park())
        || world
            .get_resource::<crate::authoring::volume_sculpt::VolumeAuthoringState>()
            .is_some_and(|state| state.busy())
        || world
            .get_resource::<crate::authoring::boundary::BoundaryThicknessInputState>()
            .is_some_and(|state| state.busy())
    {
        return Some("等待当前作者操作完整收口");
    }
    // 容器未选择地形时没有活动密度画布，不启动二维编译。
    // 与encode的来源范围一致：空图不能等待一个永远不会产生的编译回执；停放画布
    // 由其自身完整快照提供运行源，活动画布仍必须等待真实编译修订追平。
    if crate::authoring::density_canvas_is_active(draft)
        && draft
            .vegetation
            .as_ref()
            .is_some_and(|vegetation| vegetation.authoring.is_some())
        && (session.vegetation_compiled_revision != session.vegetation_revision
            || session.vegetation_compiled_structure_revision
                != session.vegetation_structure_revision)
    {
        return Some("等待植被作者层完整编译");
    }
    None
}
