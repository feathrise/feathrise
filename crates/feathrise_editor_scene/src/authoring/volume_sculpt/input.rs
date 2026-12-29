//! 视口只冻结一个段和一个最新尾段；缺页、模式与来源身份均为写入门。
use super::types::*;
use crate::{
    authoring::{EditorAuthoringSession, WaterFileHandoff},
    components::SceneEditorViewport,
    resources::{SceneCursorHit, SceneEditorState},
    types::EditorTool,
    ui::file_manager::FileWriteReservations,
    viewport::{
        VegetationGroundCursor,
        modes::{ViewportMode, ViewportModeState},
        vegetation_ground::GroundCursorTarget,
    },
};
use bevy::{prelude::*, ui::RelativeCursorPosition};
use feathrise_scene::ClipmapGroundHit;
use feathrise_scene_content::{SceneTerrainKind, SurfacePresetRegistry};
use feathrise_terrain::volume::{VolumeBrush, VolumeBrushKind};

pub(super) fn kind(tool: EditorTool) -> Option<VolumeBrushKind> {
    match tool {
        EditorTool::VolumeDig => Some(VolumeBrushKind::Dig),
        EditorTool::VolumeFill => Some(VolumeBrushKind::Fill),
        EditorTool::VolumeSmooth => Some(VolumeBrushKind::Smooth),
        EditorTool::VolumeFlatten => Some(VolumeBrushKind::Flatten),
        _ => None,
    }
}

/// 首次真实命中后锁定整平面；后台忙、缺页重试和鼠标高度变化都不能改变本笔基准。
fn lock_flatten_height(stroke: &mut Stroke, point: &mut Vec3) {
    if stroke.tool == EditorTool::VolumeFlatten
        || stroke.tool.is_volume_sculpt() && stroke.lock_height
    {
        point.y = *stroke.flatten_height.get_or_insert(point.y);
    }
}

pub(super) fn brush(
    time: Res<Time<Real>>,
    mouse: Res<ButtonInput<MouseButton>>,
    keyboard: Res<ButtonInput<KeyCode>>,
    viewport: Query<&RelativeCursorPosition, With<SceneEditorViewport>>,
    mode: Res<ViewportModeState>,
    mut state: ResMut<VolumeAuthoringState>,
    mut session: ResMut<EditorAuthoringSession>,
    (mut editor, cursor_hit): (ResMut<SceneEditorState>, Res<SceneCursorHit>),
    mut ground: ResMut<VegetationGroundCursor>,
    object_cursor: Option<Res<super::super::terrain_ground::TerrainGroundCursor>>,
    surface: Option<feathrise_scene::TerrainObjectClipmapGround>,
    handoff: Res<WaterFileHandoff>,
    stream: Res<feathrise_scene::TerrainVolumeStreamControl>,
    mut spatial: Option<ResMut<crate::viewport::spatial_brush::SpatialBrushState>>,
    paint_scope: Option<Res<crate::authoring::vegetation_paint_scope::VegetationPaintSettings>>,
    (presets, files, tools): (
        Option<Res<SurfacePresetRegistry>>,
        Option<Res<FileWriteReservations>>,
        Res<VolumeSculptTools>,
    ),
) {
    let sparse = session
        .draft
        .as_ref()
        .is_some_and(|d| d.terrain_manifest().terrain.kind == SceneTerrainKind::SparseClipmap);
    let field_selection = session.draft.as_ref().and_then(|d| match editor.tool {
        EditorTool::Puddles => Some((
            feathrise_terrain::volume::sparse::paged::VolumeFieldChannel::Puddles,
            "puddles".to_owned(),
            GroundCursorTarget::Puddles,
        )),
        EditorTool::Surface => {
            let id = editor.surface_selected_preset_id.as_ref()?;
            if session.blocks_surface_preset_reference(id, presets.as_deref()) {
                return None; // 旧落笔目标同时失效，未受理的尾段不会在删除预检后写入。
            }
            let layer = d
                .surface
                .as_ref()?
                .layers
                .get(editor.selected_surface_layer)?;
            Some((
                feathrise_terrain::volume::sparse::paged::VolumeFieldChannel::Surface,
                id.clone(),
                GroundCursorTarget::Surface {
                    layer_id: layer.id.clone(),
                    preset_id: Some(id.clone()),
                },
            ))
        }
        EditorTool::Vegetation
            if crate::authoring::layer_categories::edit_error(d, true).is_none() =>
        {
            d.vegetation
                .as_ref()?
                .authoring
                .as_ref()?
                .layers
                .get(editor.selected_vegetation_layer)
                .filter(|l| l.enabled && !l.locked)
                .map(|layer| {
                    (
                        feathrise_terrain::volume::sparse::paged::VolumeFieldChannel::Vegetation,
                        layer.output_layer_id.clone(),
                        GroundCursorTarget::Vegetation(layer.id.clone()),
                    )
                })
        }
        _ => None,
    });
    let field_selection = field_selection.filter(|_| {
        editor.tool != EditorTool::Vegetation
            || paint_scope.as_ref().is_none_or(|s| {
                s.scope == crate::authoring::vegetation_paint_scope::PaintScope::Current
            })
    }); // 跨网格首版只写室外本地R8，不能同时落到当前网格的三维作者层。
    let field_ray = if let Some(draft) = session
        .draft
        .as_ref()
        .filter(|draft| draft.manifest.terrains.is_some())
    {
        object_cursor
            .as_ref()
            .and_then(|cursor| cursor.volume_ray)
            .map(|(origin, direction)| {
                let inverse =
                    draft
                        .terrain_documents
                        .active
                        .as_ref()
                        .map_or(Mat4::IDENTITY, |active| {
                            active
                                .definition
                                .transform
                                .as_transform()
                                .to_matrix()
                                .inverse()
                        });
                (
                    inverse.transform_point3(origin),
                    inverse.transform_vector3(direction).normalize(),
                )
            })
    } else {
        ground.volume_paint_ray()
    };
    if field_ray.is_some() && field_selection.is_some() {
        editor.brush_radius = editor.brush_radius.clamp(0.1, 8.0);
    } // 光标与实际三维笔触共用半径。
    let field_allowed = field_selection.is_some()
        && (field_ray.is_some() || state.stroke.as_ref().is_some_and(|s| s.field.is_some()));
    let base_allowed = editor.open
        && !editor.close_requested
        && !session.saving
        && !files.as_ref().is_some_and(|files| session.placement_file_locked(files))
        && !stream.retirement_busy // 退役字段达到信用上限时不接收新源任务，保留当前笔触收口意图。
        && sparse
        && super::super::terrain_documents::canvas_writable(&session, &editor)
        && mode.mode == ViewportMode::Edit
        && (kind(editor.tool).is_some() || field_allowed);
    let allowed = base_allowed
        && !mode.pointer_over_controls
        && !(editor.tool.is_volume_sculpt() && spatial.as_ref().is_some_and(|s| s.enabled()))
        && !keyboard.pressed(KeyCode::ControlLeft)
        && !keyboard.pressed(KeyCode::ControlRight);
    // 【需求设计】执行按钮只交一个冻结段；摆放/拖动不建立Stroke，也不消耗撤销历史。
    let spatial_available = spatial.as_ref().is_some_and(|s| s.authoring_available());
    if let Some(spatial) = spatial.as_mut() {
        match spatial.take_request(&editor, &session) {
            Ok(Some(request)) if base_allowed && spatial_available && !state.busy() => {
                state.stroke = Some(spatial_stroke(
                    request,
                    editor.tool,
                    session.revision,
                    time.elapsed_secs_f64(),
                ));
            }
            Ok(Some(_)) => editor.status = "空间雕刻暂不能执行，请待当前任务结束后重新确认".into(),
            Err(error) => editor.status = error,
            Ok(None) => {}
        }
    }
    let mut cancel_spatial = false;
    if let Some(stroke) = state.stroke.as_mut() {
        let selection_changed = stroke.field.as_ref().is_some_and(|(old, _, _)| {
            field_selection
                .as_ref()
                .is_none_or(|(channel, id, _)| old.channel != *channel || old.id != *id)
        });
        stroke.released |= !mouse.pressed(MouseButton::Left)
            || !allowed
            || stroke.tool != editor.tool
            || selection_changed;
        if selection_changed
            || stroke.tool != editor.tool
            || !editor.open
            || editor.close_requested
            || stroke.spatial.as_ref().is_some_and(|r| {
                !base_allowed
                    || !spatial_available
                    || !crate::viewport::spatial_brush::request_matches(r, &editor, &session)
            })
        {
            stroke.first_click_done = true;
            stroke.tail = None; // 工具取消只保留已受理后台段，尚未受理意图不迟到落笔。
            stroke.seed = None;
            cancel_spatial = stroke.spatial.take().is_some();
        }
    }
    if cancel_spatial {
        state.spatial_transaction = None; // 尚未正式采用的批次一起取消，已运行任务继续占槽直至结束。
    }
    if allowed
        && (mouse.just_pressed(MouseButton::Left)
            || field_allowed && mouse.pressed(MouseButton::Left))
        && !state.busy()
    {
        state.stroke = Some(Stroke {
            spatial: None,
            shape: editor.volume_brush_shape,
            half_height: editor.volume_brush_half_height,
            lock_height: editor.volume_brush_lock_height,
            flatten_height: None,
            field: None,
            tool: editor.tool,
            revision: session.revision,
            before: None,
            index: 0,
            released: false,
            last: None,
            tail: None,
            first_click_done: field_allowed,
            seed: None,
            new_region: false,
            history_slot: None,
            started: time.elapsed_secs_f64(),
        });
    }
    let Some((tool, revision)) = state.stroke.as_ref().map(|s| (s.tool, s.revision)) else {
        return;
    };
    if revision != session.revision {
        return;
    } // 外部作者写入会由poll失败关闭本笔。
    let Some(draft) = session.draft.as_ref() else {
        return;
    };
    if state.work.is_none()
        && state.adoption.is_none()
        && time.elapsed_secs_f64() - state.stroke.as_ref().unwrap().started > 30.0
    {
        let stroke = state.stroke.as_mut().unwrap();
        stroke.tail = None;
        stroke.seed = None;
        stroke.released = true;
        stroke.first_click_done = true;
        let spatial = stroke.spatial.take().is_some();
        state.spatial_transaction = None;
        editor.cancel_close_request(if spatial {
            "空间雕刻等待基础页超时；整条路径未采用，可重新执行"
        } else {
            "三维笔刷等待完整基础页超时；已采用部分保留，可重试落笔"
        });
        editor.save_requested = false;
        return;
    }
    if state
        .stroke
        .as_ref()
        .is_some_and(|s| s.released && !s.first_click_done)
        && !ground.volume_click_pending(&draft.scene_id, tool)
    {
        state.stroke.as_mut().unwrap().first_click_done = true; // 视口外或模式控件吞掉点击时也能正常收口。
    }
    if handoff.placement_handoff_in_flight_for(&draft.scene_id) {
        return;
    }
    let Some(snapshot) = surface
        .as_ref()
        .and_then(|s| s.snapshot.as_ref())
        .filter(|s| {
            s.scene_id == draft.scene_id
                && s.ready
                && (draft.manifest.terrains.is_some()
                    || s.authoring_height_revision() == Some(session.terrain_revision))
        })
    else {
        return;
    };
    let frozen_click = (!state.stroke.as_ref().unwrap().first_click_done)
        .then(|| ground.take_volume_click(snapshot, &draft.scene_id, tool, session.revision))
        .flatten();
    if frozen_click.is_some() {
        state.stroke.as_mut().unwrap().first_click_done = true;
    }
    let point =
        if draft.manifest.terrains.is_some() && allowed && !state.stroke.as_ref().unwrap().released
        {
            super::super::terrain_documents::paint_point(
                &session,
                &editor,
                &cursor_hit,
                cursor_hit.brush_cursor_world,
            )
        } else if let Some(ClipmapGroundHit::Hit(p)) = frozen_click {
            Some(p)
        } else if allowed
            && !state.stroke.as_ref().unwrap().released
            && viewport
                .single()
                .is_ok_and(RelativeCursorPosition::cursor_over)
        {
            ground
                .accepted_paint_hit(
                    snapshot,
                    &draft.scene_id,
                    &field_selection
                        .as_ref()
                        .map(|s| s.2.clone())
                        .unwrap_or(GroundCursorTarget::VolumeSculpt(tool)),
                    session.terrain_revision,
                )
                .filter(|p| cursor_hit.brush_cursor_world == Some(*p))
        } else {
            None
        };
    if let Some(mut point) = point {
        let stroke = state.stroke.as_mut().unwrap();
        lock_flatten_height(stroke, &mut point);
        let from = stroke.last.unwrap_or(point);
        if let Some((channel, id, _)) = field_selection
            && let Some((ray_origin, ray_direction)) = field_ray
        {
            let erase =
                keyboard.pressed(KeyCode::ShiftLeft) || keyboard.pressed(KeyCode::ShiftRight);
            let (strength, flow_exposure) = if channel
                == feathrise_terrain::volume::sparse::paged::VolumeFieldChannel::Vegetation
            {
                let (strength, flow) = super::super::paint::vegetation_paint_exposure(
                    editor.brush_strength,
                    time.delta_secs(),
                    stroke.last.is_none() && stroke.tail.is_none(),
                );
                // 单飞任务忙时仍累计未受理曝光；只保留最新落点，但不能丢掉等待期间的绘制强度。
                let pending = stroke
                    .field
                    .as_ref()
                    .filter(|(field, _, _)| {
                        stroke.tail.is_some()
                            && field.channel == channel
                            && field.id == id
                            && field.erase == erase
                    })
                    .map(|(field, _, _)| (field.strength, field.flow_exposure));
                pending.map_or((strength, flow), |(stamp, old_flow)| {
                    (stamp, old_flow + flow)
                })
            } else {
                (
                    (1.0 - (-editor.brush_strength * time.delta_secs().min(0.1) * 12.0).exp())
                        .clamp(0.0, 1.0),
                    0.0,
                )
            };
            stroke.field = Some((
                feathrise_terrain::volume::sparse::paged::VolumeFieldBrush {
                    channel,
                    id,
                    from: from.to_array(),
                    to: point.to_array(),
                    normal: Vec3::Y.to_array(),
                    radius: editor.brush_radius.clamp(0.1, 8.0),
                    strength,
                    flow_exposure,
                    erase,
                    source_to_world: draft.terrain_documents.active.as_ref().map_or(
                        Mat3::IDENTITY,
                        |active| {
                            Mat3::from_mat4(active.definition.transform.as_transform().to_matrix())
                        },
                    ),
                },
                ray_origin,
                ray_direction,
            ));
        }
        stroke.tail = Some((
            point,
            VolumeBrush {
                kind: kind(tool).unwrap_or(VolumeBrushKind::Dig),
                from: from.to_array(),
                to: point.to_array(),
                radius: editor.brush_radius,
                strength: editor.brush_strength,
                shape: stroke.shape,
                half_height: stroke.half_height,
                plane_height: stroke.flatten_height.unwrap_or(point.y),
                source_to_world: draft.terrain_documents.active.as_ref().map_or(
                    Mat3::IDENTITY,
                    |active| {
                        Mat3::from_mat4(active.definition.transform.as_transform().to_matrix())
                    },
                ),
                frame: None,
            },
        ));
        stroke.first_click_done = true; // 持续命中已经受理时，不再重复消费同一按下点击。
    }
    if state.work.is_some() || state.adoption.is_some() || state.release.is_some() {
        return;
    }
    if stream.native_busy {
        return;
    } // 共用IO/计算槽：运行时任务真正结束后才开始作者段。
    if !state.index.ready {
        editor.status = "正在按固定预算建立三维地形区域索引…".into();
        return;
    }
    if let Some(error) = state.index.error.as_ref() {
        editor.status = error.clone();
        state.spatial_transaction = None;
        let stroke = state.stroke.as_mut().unwrap();
        stroke.tail = None;
        stroke.seed = None;
        stroke.first_click_done = true;
        return;
    }
    let active = draft.terrain_documents.active.as_ref();
    let context = SegmentInput {
        scene_id: draft.scene_id.clone(),
        revision: session.revision,
        folder: draft.terrain_folder().to_owned(),
        terrain_id: active.map(|a| a.definition.id.clone()),
        transform: active.map_or(Mat4::IDENTITY, |a| {
            a.definition.transform.as_transform().to_matrix()
        }),
        bounds: super::lifecycle::scene_bounds(&session).expect("上方已确认活动草稿"),
        next_index: draft.placements.placements.len(),
        ground: snapshot,
        // 普通笔触和空间路径共用世界坐标的玩家焦点。先转入地形源坐标，预览再减去体积记录原点。
        physics: stream.physics_focus.map(|point| draft.terrain_point(point)),
        lods: stream.display_lods.clone(),
    };
    // 新区域真正建种子才向当前会话领号，等缺页、重开和续段不会消耗作者身份。
    if let Err(error) = (tools.start_segment)(&mut state, context, &mut || {
        super::super::next_author_id(&mut session, "volume")
    }) {
        editor.status = error;
        state.spatial_transaction = None;
        if let Some(stroke) = state.stroke.as_mut() {
            stroke.tail = None;
            stroke.seed = None;
            stroke.last = None;
        }
    }
}

fn spatial_stroke(
    request: crate::viewport::spatial_brush::SpatialBrushRequest,
    tool: EditorTool,
    revision: u64,
    started: f64,
) -> Stroke {
    let brush = request.brush;
    Stroke {
        spatial: Some(request),
        shape: brush.shape,
        half_height: brush.half_height,
        lock_height: false,
        flatten_height: (tool == EditorTool::VolumeFlatten).then_some(brush.plane_height),
        field: None,
        tool,
        revision,
        before: None,
        index: 0,
        released: true,
        last: None,
        tail: Some((Vec3::from_array(brush.to), brush)),
        first_click_done: true,
        seed: None,
        new_region: false,
        history_slot: None,
        started,
    }
}

#[cfg(test)]
#[path = "input_tests.rs"]
mod tests;
