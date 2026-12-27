//! 普通GLB/高度场吸附的有界后台补查；原主光标不变，只有点放和重定位消费结果。
use feathrise_editor_scene_model::selection::snapping::{MeshSnapKey, ObjectSnapIdentity};
use feathrise_editor_scene_queries::snapping::{
    CursorFrame, MeshSnapCursor, SnapOperations, SnapSurface, TerrainHeight,
};
use crate::{
    authoring::{EditorAuthoringSession, PlacementTerrainSampler},
    components::SceneEditorViewport,
    resources::{SceneCursorHit, SceneEditorState, SceneEditorViewportState},
    types::EditorTool,
    ui::{asset_preview::AssetPreviewState, placement_transform::PlacementTransformInputState},
    viewport::vegetation_ground::GroundCursorTarget,
};
use bevy::{
    prelude::*,
    tasks::futures::check_ready,
    ui::RelativeCursorPosition,
};
use feathrise_editor_core::EditorSettings;
use std::sync::Arc;

pub(crate) fn update_mesh_cursor(
    mut state: ResMut<MeshSnapCursor>,
    (editor, cursor_hit): (Res<SceneEditorState>, Res<SceneCursorHit>),
    session: Res<EditorAuthoringSession>,
    settings: Res<EditorSettings>,
    viewport: Option<Res<SceneEditorViewportState>>,
    preview: Res<AssetPreviewState>,
    transform: Res<PlacementTransformInputState>,
    keyboard: Res<ButtonInput<KeyCode>>,
    mouse: Res<ButtonInput<MouseButton>>,
    nodes: Query<&RelativeCursorPosition, With<SceneEditorViewport>>,
    mode: Option<Res<crate::viewport::modes::ViewportModeState>>,
    ui: (
        Option<Res<crate::resources::SceneEditorSettingsState>>,
        Option<Res<feathrise_editor_core::PresetWorkspaceState>>,
        Res<SnapOperations>,
    ),
    ownership: (
        Res<crate::resources::SceneEditorNumericScrubMouseGuard>,
        Res<crate::resources::SceneBrowserState>,
        Res<crate::resources::SceneBrowserDragState>,
        Res<crate::authoring::TerrainExternalChangeState>,
        Option<Res<crate::viewport::placement_move::PlacementMoveState>>,
        Option<Res<crate::workbench::WorkbenchHostPageState>>,
    ),
    terrain_cursor: Option<Res<crate::authoring::terrain_ground::TerrainGroundCursor>>,
    lod: crate::authoring::mesh_lod::MeshLodInputGate,
    windows: Query<&Window, With<bevy::window::PrimaryWindow>>,
) {
    // 无场景、关闭或取消时也轮询，旧任务结束后才释放唯一槽。
    let completion = state.task.as_mut().and_then(check_ready);
    if completion.is_some() {
        state.task = None;
    }
    // 【输入所有权】与点放消费者使用同一公共门；禁用帧必须丢弃冻结点击，不能留待解锁后补执行。
    // 轮询放在门外，取消仍保留未完成句柄，确保模态/和弦期间不会泄漏或扩增CPU槽。
    if !lod.ready() || !crate::ui::numeric_scrub_mouse_guard::scene_editor_numeric_scrub_mouse_available(
        Res::clone(&ownership.0),
        ownership.5.as_ref().map(Res::clone),
    ) || !crate::scene_browser::scene_browser_general_input_available(
        Res::clone(&editor),
        Res::clone(&ownership.1),
        Res::clone(&ownership.2),
        Res::clone(&ownership.3),
        ownership.4.as_ref().map(Res::clone),
    ) {
        state.cancel();
        return;
    }
    if mouse.just_pressed(MouseButton::Left) {
        state.cancel(); // 新单击取代旧点击权限，但旧任务仍占用唯一槽直到完成。
    }
    let key_and_source = (|| {
        if !editor.open
            || editor.close_requested
            || editor.save_requested
            || editor.new_scene_dialog_open
            || editor.suppress_world_pick_this_frame
            || editor.scene_transition_in_progress
            || session.saving
            || keyboard.just_pressed(KeyCode::Escape)
            || mouse.any_pressed([MouseButton::Right, MouseButton::Middle])
            || mode.as_ref().is_some_and(|mode| mode.pointer_over_controls)
            || ui
                .0
                .as_ref()
                .is_some_and(|state| state.open || state.owns_mouse_this_frame)
            || ui.1.as_ref().is_some_and(|state| {
                state.active_tab != feathrise_editor_core::PresetWorkspaceTab::Scene
            })
            || windows.single().is_ok_and(|window| !window.focused)
        {
            return None;
        }
        let draft = session.draft.as_ref()?;
        if editor.selected_scene_id.as_ref() != Some(&draft.scene_id) {
            return None;
        }
        let viewport = viewport.as_deref()?;
        let (source, object, mesh_identity, index_identity, bounds) =
            if draft.manifest.terrains.is_some() {
                let cursor = terrain_cursor.as_ref()?;
                let ground = draft.terrain_ground.as_ref()
                    .filter(|ground| ground.scene_id == draft.scene_id && ground.revision == session.terrain_revision)?;
                // 只有当前完整快照仍承认的点击才能冻结承托对象；换代后回到当前hover，不能被旧ID卡住查询。
                let frozen = state.pending.as_ref().and_then(|key| key.object.as_ref())
                    .or_else(|| state.completed.as_ref().and_then(|(key, _)| key.object.as_ref()))
                    .filter(|object| object.snapshot == Arc::as_ptr(ground) as usize
                        && object.generation == ground.generation
                        && object.visibility == Arc::as_ptr(&editor.terrain_hidden) as usize
                        && !editor.terrain_hidden.contains(&object.id)
                        && ground.bindings.pose(&object.id).is_some_and(|pose|
                            object.pose == [pose.translation[0], pose.translation[1], pose.translation[2],
                                pose.yaw_degrees, pose.scale[0], pose.scale[1], pose.scale[2]].map(f32::to_bits)));
                // 同一有效快照内，移向空隙或另一对象不能改写尚在补查的真实点击落点。
                let id = if cursor_hit.ground_click_world.is_some() {
                    cursor.click_terrain.as_ref()
                } else {
                    frozen.map(|object| &object.id).or(cursor.terrain.as_ref())
                }?;
                if editor.terrain_hidden.contains(id) {
                    return None;
                }
                let pose = ground.bindings.pose(id)?;
                let query = ground.object_query(id)?;
                let identity = ObjectSnapIdentity {
                    id: id.clone(),
                    pose: [pose.translation[0], pose.translation[1], pose.translation[2],
                        pose.yaw_degrees, pose.scale[0], pose.scale[1], pose.scale[2]].map(f32::to_bits),
                    generation: ground.generation,
                    snapshot: Arc::as_ptr(ground) as usize,
                    visibility: Arc::as_ptr(&editor.terrain_hidden) as usize,
                };
                // 独立对象由查询中的真实边界裁剪，不能读取空容器的0×0源范围。
                (SnapSurface::Object(query), Some(identity), 0, 0, [0.0; 4])
            } else {
                if draft.uses_legacy_clipmap_cursor() {
                    return None;
                }
                let mesh = draft.terrain_mesh.clone()?;
                let index = draft.terrain_editing_index.clone()?;
                let source = draft.terrain_manifest();
                let bounds = [source.world_min[0], source.world_min[1], source.world_max[0], source.world_max[1]];
                let mesh_identity = Arc::as_ptr(&mesh) as usize;
                let index_identity = Arc::as_ptr(&index) as usize;
                (SnapSurface::Legacy { mesh, index },
                    None, mesh_identity, index_identity, bounds)
            };
        let (target, origin) = if let Some((map, record_index, id, structure, author)) =
            transform.relocation_ground_identity()
        {
            if map != &draft.scene_id
                || structure != session.placement_structure_revision
                || author != session.revision
            {
                return None;
            }
            let record = draft
                .placements
                .placements
                .get(record_index)
                .filter(|record| record.id == id)?;
            if record.building_preset_id.is_some() {
                return None;
            }
            (
                GroundCursorTarget::RelocatePlacement(id.to_owned()),
                record.translation,
            )
        } else if editor.tool == EditorTool::PlaceAsset {
            let path = editor.selected_asset.as_ref()?;
            (
                GroundCursorTarget::PlaceAsset {
                    asset_path: path.clone(),
                    asset_target: preview.placement_target_for(path).ok()?,
                },
                [0.0; 3],
            )
        } else {
            return None;
        };
        let snap = settings.editor_snapping.translation_snap(
            keyboard.any_pressed([KeyCode::ControlLeft, KeyCode::ControlRight]),
            origin,
        );
        let key = MeshSnapKey {
            scene_id: draft.scene_id.clone(),
            target,
            author: session.revision,
            terrain: session.terrain_revision,
            mesh: mesh_identity,
            index: index_identity,
            object,
            bounds: bounds.map(f32::to_bits),
            camera: viewport.camera,
            view: editor.view,
            projection: editor.orthographic,
            camera_pose: [
                viewport.center.x,
                viewport.center.y,
                viewport.center.z,
                viewport.extent,
                viewport.yaw,
                viewport.pitch,
                viewport.scene_center.y,
            ]
            .map(f32::to_bits),
            render_size: viewport.render_size,
            point: cursor_hit
                .ground_click_world
                .or(cursor_hit.cursor_world)
                .unwrap_or(Vec3::ZERO)
                .to_array()
                .map(f32::to_bits),
            snap,
        };
        Some((key, source))
    })();
    let Some((current, source)) = key_and_source else {
        state.cancel();
        return;
    };
    let ground_clicked = cursor_hit.ground_click_world.is_some();
    let raw_object_snap = (current.object.is_some() && ground_clicked)
        .then(|| terrain_cursor.as_ref().and_then(|cursor| cursor.click_snap)).flatten();
    let hovered = nodes.single().is_ok_and(|cursor| cursor.cursor_over()) && cursor_hit.cursor_world.is_some();
    (ui.2.advance)(&mut state, CursorFrame {
        current, source, completion, raw_object_snap, ground_clicked, hovered, pressed: mouse.just_pressed(MouseButton::Left),
    }, &|| {
        let sampler = PlacementTerrainSampler::from_draft(session.draft.as_ref()?).ok()?;
        Some(Box::new(sampler))
    });
}

impl TerrainHeight for PlacementTerrainSampler {
    fn sample(&self, x: f32, z: f32) -> Result<f32, String> {
        PlacementTerrainSampler::sample(self, x, z)
    }
}
