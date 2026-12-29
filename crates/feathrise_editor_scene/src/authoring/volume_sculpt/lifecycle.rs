//! 仅在活动草稿与当前工具仍匹配时交接三维候选，正式历史仍由场景会话持有。
use super::types::*;
use crate::{
    authoring::{EditorAuthoringSession, EditorCommand, WaterFileHandoff},
    components::EditorPlacedAsset,
    resources::SceneEditorState,
    ui::file_manager::{BLENDER_FILE_BLOCKER, FileWriteReservations},
    ui::placement_instances::{PlacementInstanceIndex, PlacementRoots, for_each_active_root},
};
use bevy::prelude::*;
use feathrise_scene::{
    TerrainVolumePreviewRequest, TerrainVolumePreviewTarget,
};

pub(super) fn poll(
    mut runtime: VolumeRuntime,
    mut state: ResMut<VolumeAuthoringState>,
    session: Res<EditorAuthoringSession>,
    mut editor: ResMut<SceneEditorState>,
    mode: Option<Res<crate::viewport::modes::ViewportModeState>>,
    spatial: Option<Res<crate::viewport::spatial_brush::SpatialBrushState>>,
    tools: Res<VolumeSculptTools>,
) {
    let spatial_active = state
        .work
        .as_ref()
        .and_then(|work| work.spatial.as_ref())
        .is_none_or(|request| {
            super::spatial::request_active(
                &state,
                request,
                &editor,
                &session,
                mode.as_deref(),
                spatial.as_deref(),
            )
        });
    let frame = VolumeFrame {
        document: document(&session),
        revision: session.revision,
        save_sequence: session.successful_save_sequence,
        spatial_active,
    };
    let update = (tools.poll)(&mut state, &mut runtime, frame);
    if let Some(root) = update.staged {
        runtime.commands.entity(root).insert(EditorPlacedAsset); // 场景切换与保存回收由当前作者会话接管。
    }
    if let Some(status) = update.status {
        editor.status = status;
    }
}

pub(super) fn document(session: &EditorAuthoringSession) -> Option<VolumeDocument<'_>> {
    let draft = session.draft.as_ref()?;
    let terrain = draft.terrain_manifest();
    Some(VolumeDocument {
        scene_id: &draft.scene_id,
        terrain_id: draft
            .terrain_documents
            .active
            .as_ref()
            .map(|active| &active.definition.id),
        bounds: Rect::from_corners(
            Vec2::from_array(terrain.world_min),
            Vec2::from_array(terrain.world_max),
        ),
        placements: &draft.placements.placements,
        structure_revision: session.placement_structure_revision,
    })
}

pub(super) fn scene_bounds(session: &EditorAuthoringSession) -> Option<Rect> {
    document(session).map(|d| d.bounds)
}

pub(super) fn history(
    mut state: ResMut<VolumeAuthoringState>,
    mut editor: ResMut<SceneEditorState>,
    session: Res<EditorAuthoringSession>,
    mut request: ResMut<TerrainVolumePreviewRequest>,
    index: Res<PlacementInstanceIndex>,
    roots: PlacementRoots,
    time: Res<Time<Real>>,
    handoff: Res<WaterFileHandoff>,
    stream: Res<feathrise_scene::TerrainVolumeStreamControl>,
    mut documents: Option<ResMut<super::super::terrain_documents::TerrainDocumentTask>>,
    mut terrain_selection: Option<ResMut<crate::ui::terrain_objects::TerrainObjectsEditorState>>,
    files: Option<Res<FileWriteReservations>>,
    tools: Res<VolumeSculptTools>,
) {
    if !(editor.undo_requested || editor.redo_requested)
        || state.busy()
        || stream.native_busy
        || session.saving
        // 等流送的历史请求可能撞上地形拖动。与普通历史共用忙碌门，只在画布姿态稳定后恢复。
        || terrain_selection.as_ref().is_some_and(|state| state.busy())
    {
        return;
    }
    let undoing = editor.undo_requested;
    let command = if undoing {
        session.undo.last()
    } else {
        session.redo.last()
    };
    let Some(EditorCommand::VolumeSculptChanged(change)) = command else {
        return;
    };
    let Some(draft) = session
        .draft
        .as_ref()
        .filter(|d| d.scene_id == change.scene_id)
    else {
        return;
    };
    if files
        .as_ref()
        .is_some_and(|files| draft.placement_file_locked(files))
    {
        editor.undo_requested = false;
        editor.redo_requested = false;
        editor.status = BLENDER_FILE_BLOCKER.into();
        return; // 不先恢复拓扑或洞口，历史和原预览继续归同一个主 GLB 版本。
    }
    if draft.manifest.terrains.is_some() {
        let id = change
            .after
            .record
            .terrain_patch
            .as_ref()
            .and_then(|patch| patch.terrain_id.clone())
            .unwrap_or_else(feathrise_scene_content::TerrainId::legacy);
        if draft
            .terrain_documents
            .active
            .as_ref()
            .is_none_or(|active| active.definition.id != id)
        {
            if let (Some(documents), Some(selection)) =
                (documents.as_deref_mut(), terrain_selection.as_deref_mut())
            {
                super::super::terrain_documents::request_focus(documents, selection, draft, &id);
            }
            return; // 先恢复历史所属的作者源，再进入原有密度恢复与联合采用门。
        }
    }
    if state
        .unsaved_region
        .as_ref()
        .is_some_and(|id| *id != change.after.record.id)
    {
        editor.undo_requested = false;
        editor.redo_requested = false;
        editor.status = "请先保存当前三维区域，再撤销另一块区域；历史记录仍保留".into();
        return;
    }
    if handoff.placement_handoff_in_flight_for(&draft.scene_id) {
        return;
    }
    let expected = if undoing {
        Some(&change.after.record)
    } else {
        change.before.as_ref().map(|s| &s.record)
    };
    if draft.placements.placements.get(change.index) != expected {
        editor.undo_requested = false;
        editor.redo_requested = false;
        editor.status = "三维历史与当前摆放记录不一致，历史未弹出".into();
        return;
    }
    let next = if undoing {
        change.before.clone()
    } else {
        Some(change.after.clone())
    };
    if let Some(snapshot) = next {
        if let Err(error) = state.reserve_restore() {
            editor.status = error;
            return;
        }
        let folder = draft.terrain_folder().to_owned();
        // 撤销和重做可能先切回所属地形。用已核对的当前画布转换玩家焦点，体积原点仍由预览扣除。
        let physics = stream.physics_focus.map(|point| draft.terrain_point(point));
        let lods = stream.display_lods.clone();
        state.work = Some(Work {
            task: (tools.restore)(snapshot, folder, physics, lods),
            scene_id: draft.scene_id.clone(),
            revision: session.revision,
            source: None,
            index: change.index,
            history: Some((undoing, change.clone())),
            ground: None,
            opening: false,
            spatial: None,
        });
    } else {
        let mut candidates = Vec::new();
        for_each_active_root(&index, &draft.scene_id, &change.after.record.id, &roots, |root| {
            if roots
                .get(root)
                .is_ok_and(|(_, r)| r.matches_record(&draft.scene_id, &change.after.record))
            {
                candidates.push(root);
            }
        });
        let streamed = request.target.as_ref().filter(|t| {
            t.scene_id == draft.scene_id
                && t.record.id == change.after.record.id
                && t.record.asset_path == change.after.record.asset_path
                && t.record
                    .terrain_patch
                    .as_ref()
                    .is_some_and(|p| p.streamed_volume)
        });
        let Some(root) = streamed.map(|t| t.entity).or_else(|| {
            state
                .root
                .filter(|root| candidates.contains(root))
                .or_else(|| candidates.first().copied())
        }) else {
            editor.status = "等待三维地形正式根Ready后撤销创建…".into();
            return;
        };
        let render_record = streamed
            .map(|t| t.record.clone())
            .unwrap_or_else(|| change.after.record.clone());
        let Ok(Some(hole)) = render_record.terrain_cutout(scene_bounds(&session).unwrap()) else {
            editor.undo_requested = false;
            editor.redo_requested = false;
            editor.status = "三维历史洞口与当前地形不符，历史未弹出".into();
            return;
        };
        state.adoption = Some(Adoption {
            root,
            revision: session.revision,
            index: change.index,
            next: None,
            bytes: None,
            previous: request.target.clone(),
            history: Some((undoing, change.clone())),
            started: time.elapsed_secs_f64(),
            expected: Some(change.after.record.clone()),
            spatial: None,
        });
        request.target = Some(TerrainVolumePreviewTarget {
            scene_id: draft.scene_id.clone(),
            entity: root,
            record: render_record,
            world_cutout: hole,
            removal: true,
        });
    }
    editor.undo_requested = false;
    editor.redo_requested = false;
    editor.status = "正在后台恢复三维源，并等待地表与碰撞共同采用…".into();
}

#[cfg(test)]
#[path = "density_refresh_tests.rs"]
mod density_refresh_tests;
