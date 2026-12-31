//! 退出、工程保存和已保存试玩读取同一批原作者事务。各入口只追加自己的确认、草稿和输入条件。

use crate::{authoring, resources, ui, viewport};
use bevy::prelude::*;

pub(in super::super) fn any<T: Resource>(world: &World, check: impl FnOnce(&T) -> bool) -> bool {
    world.get_resource::<T>().is_some_and(check)
}

/// 试玩允许未保存的草稿和未确认的删除，已确认的文件操作必须完成。
pub(in super::super) fn writes_pending(world: &World) -> bool {
    use crate::authoring::blender_mesh::PlacementCopyState;

    any::<resources::SceneEditorState>(world, |state| state.save_requested)
        || any::<authoring::EditorAuthoringSession>(world, |state| state.saving)
        || any::<authoring::DraftSaveTask>(world, |state| state.task.is_some())
        || any::<authoring::GlobalEnvironmentSaveTask>(world, |state| state.task.is_some())
        // 副本预览只读。确认后等到换源或取消收尾，写入回执未到仍为 Writing，加载后复核仍为 Loading。
        || any::<PlacementCopyState>(world, PlacementCopyState::write_pending)
        || any::<resources::SceneCreationTask>(world, resources::SceneCreationTask::busy)
        || any::<resources::SceneDeletionTask>(world, |state| {
            state.task.is_some() || state.pending_start.is_some()
        })
        || any::<resources::SceneFolderPersistence>(world, |state| state.busy())
}

pub(in super::super) fn scene_busy(world: &World) -> bool {
    writes_pending(world)
        || any::<resources::SceneEditorState>(world, |state| state.scene_transition_in_progress)
        || any::<authoring::EditorAuthoringSession>(world, |state| state.vegetation_cross_busy)
        || ui::scene_documents::SceneMeshGate::pending_in_world(world)
        || any::<ui::terrain_objects::TerrainObjectsEditorState>(world, |state| state.busy())
        || any::<ui::scene_objects::SceneObjectState>(world, |state| state.busy())
        || any::<authoring::placement_batch::PlacementBatchState>(world, |state| state.busy())
        || authoring::buildings::exit_pending(world)
        || any::<authoring::courtyards::CourtyardAuthoringState>(world, |state| {
            state.save_pending()
        })
        || any::<authoring::SurfaceLayerEditTask>(world, |state| state.is_pending())
        || any::<authoring::PuddleAuthoringState>(world, |state| state.busy())
        || any::<authoring::vegetation_paint_scope::VegetationPaintState>(world, |state| {
            state.busy()
        })
}

pub(in super::super) fn gesture_active(world: &World) -> bool {
    any::<authoring::TerrainBrushStroke>(world, |stroke| stroke.active)
        || any::<authoring::SurfaceBrushStroke>(world, |stroke| stroke.active)
        || any::<authoring::VegetationBrushStroke>(world, |stroke| stroke.active)
        || any::<authoring::WaterBrushStroke>(world, |stroke| stroke.active)
        || any::<authoring::WaterNetworkEditState>(world, |state| state.dragging())
        || any::<viewport::placement_move::PlacementMoveState>(world, |state| state.exit_pending())
        || any::<authoring::mesh_edit::MeshEditState>(world, |state| state.gesture_in_progress())
}

/// 只读取焦点实体，不扫描 UI，也不提前提交输入法候选。
pub(in super::super) fn text_pending(world: &World) -> bool {
    world
        .get_resource::<bevy::input_focus::InputFocus>()
        .and_then(|focus| focus.get())
        .and_then(|entity| world.get::<bevy::text::EditableText>(entity))
        .is_some_and(|text| {
            text.is_composing() || text.pending_paste.is_some() || !text.pending_edits.is_empty()
        })
}
