//! 索引按固定16上下文预算捕获，后台核对完整对象集合；迟到结果不获得当前作者修订信用。
use bevy::{prelude::*, tasks::{AsyncComputeTaskPool, futures::check_ready}};
use feathrise_scene::TerrainQuerySources;
use std::sync::Arc;
use super::{resources::*, TerrainGroundSnapshot};
use super::super::terrain_documents::TerrainBackend;
use feathrise_editor_scene_model::terrain::GroundRay;
use crate::{authoring::{AuthoringRetirement, EditorAuthoringSession}, resources::{SceneCursorHit, SceneEditorState}};

const SURFACES_PER_FRAME: usize = 16;
type Retirement<'w> = Option<ResMut<'w, AuthoringRetirement>>;

/// 索引与光标共享快照，只把最后一份大对象交给作者后台析构队列。
fn release(retire: &mut Retirement, ground: Arc<TerrainGroundSnapshot>) {
    if Arc::strong_count(&ground) == 1 && let Some(retire) = retire {
        retire.push(ground);
    }
}

fn revoke(state: &mut TerrainGroundCapture, retire: &mut Retirement) {
    if let Some(capture) = state.capture.take() {
        if let Some((ground, _)) = capture.review { release(retire, ground); }
        if !capture.inputs.is_empty() && let Some(retire) = retire { retire.push(capture.inputs); }
    }
}

/// 撤下的地面只留下递增代次，避免切换后恢复同一批次时旧内容票据重获权限。
fn withdraw(state: &mut TerrainGroundCapture, session: &mut ResMut<EditorAuthoringSession>, retire: &mut Retirement) {
    if let Some(old) = session.draft.as_ref().and_then(|draft| draft.terrain_ground.as_ref()) {
        state.retired = Some((old.scene_id.clone(), old.generation));
        release(retire, session.draft.as_mut().unwrap().terrain_ground.take().unwrap());
    }
}

/// 驻留切换会跳过整个 Tasks 组和光标系统，必须在组外收回所有排队和在途操作的采用权。
pub(crate) fn suspend(
    mut session: ResMut<EditorAuthoringSession>, state: Option<ResMut<TerrainGroundCapture>>,
    cursor: Option<ResMut<TerrainGroundCursor>>, candidates: Option<ResMut<crate::viewport::LayerCandidateState>>,
    mut retire: Retirement,
) {
    if let Some(mut state) = state {
        revoke(&mut state, &mut retire);
        withdraw(&mut state, &mut session, &mut retire);
        if let Some(result) = state.work.as_mut().and_then(|task| check_ready(task)) {
            state.work = None;
            if let Ok(ground) = result { release(&mut retire, ground); }
        }
    }
    if let Some(mut cursor) = cursor {
        cursor.cancel_click();
        if let Some((ground, ..)) = cursor.accepted.take() { release(&mut retire, ground); }
        if cursor.work.as_ref().is_some_and(|work| work.task.is_finished()) {
            release(&mut retire, cursor.work.take().unwrap().snapshot);
        }
        *cursor = TerrainGroundCursor {
            click_ticket: cursor.click_ticket,
            work: cursor.work.take(),
            ..default()
        };
    }
    if let Some(mut candidates) = candidates { candidates.suspend_pending(); }
}

pub(crate) fn capture(
    editor: Res<SceneEditorState>, mut session: ResMut<EditorAuthoringSession>,
    mut state: ResMut<TerrainGroundCapture>, queries: TerrainQuerySources, backend: TerrainBackend,
    transform: Res<crate::ui::terrain_objects::TerrainObjectsEditorState>, mut retire: Retirement,
) {
    let revision = session.terrain_revision;
    let draft = session.draft.as_ref().filter(|_| editor.open);
    let solver = backend.ground();
    let epoch = draft.filter(|draft| draft.manifest.terrains.is_some())
        .and_then(|draft| queries.ground_epoch(&draft.scene_id));
    if epoch.is_some() && solver.is_none() {
        bevy::log::warn_once!("地形查询后端尚未就绪，等待 TerrainEditorPlugin 安装后再采集地面索引");
    }
    if state.retired.as_ref().is_some_and(|(map, _)| draft.is_none_or(|draft| map != &draft.scene_id)) {
        state.retired = None;
    }
    if let Some(draft) = draft
        && let Some(old) = draft.terrain_ground.as_ref()
        && (old.scene_id != draft.scene_id || Some(old.epoch) != epoch
            || solver.is_none_or(|solver| !old.uses_solver(solver))
            || draft.manifest.terrains.as_ref().is_none_or(|objects| !old.uses_manifest(objects)))
    {
        withdraw(&mut state, &mut session, &mut retire);
    }

    let source = session.draft.as_ref().filter(|_| !transform.preparing() && !transform.transforming
        && !editor.scene_transition_in_progress && editor.pending_scene_transition.is_none())
        .and_then(|draft| Some((draft, draft.manifest.terrains.as_ref()?, epoch?, solver?)));
    // 采集、等待、分帧复核共用首次冻结的身份。切换过一帧也永久撤销本次采用权。
    if state.capture.as_ref().is_some_and(|capture| source.is_none_or(|(draft, objects, epoch, solver)|
        capture.scene_id != draft.scene_id || capture.revision != revision || capture.epoch != epoch
            || !std::ptr::eq(capture.solver, solver) || !Arc::ptr_eq(&capture.objects, objects))) {
        revoke(&mut state, &mut retire);
    }
    if let Some(task) = state.work.as_mut() {
        let Some(result) = check_ready(task) else { return; };
        state.work = None;
        let Ok(snapshot) = result else { state.capture = None; return; };
        let Some(capture) = state.capture.as_mut() else {
            release(&mut retire, snapshot);
            return;
        };
        // 后台比对后返回原索引，未发生发布，无需再分帧复核或排队回收。
        if source.is_some_and(|(draft, ..)| draft.terrain_ground.as_ref().is_some_and(|old| Arc::ptr_eq(old, &snapshot))) {
            state.capture = None;
            return;
        }
        capture.review = Some((snapshot, 0));
    }
    let Some((draft, objects, epoch, solver)) = source else { return; };
    let capture = state.capture.get_or_insert_with(|| Capture {
        solver, scene_id: draft.scene_id.clone(), revision, objects: objects.clone(), epoch,
        cursor: None, inputs: Vec::new(), review: None,
    });
    if let Some((snapshot, checked)) = &mut capture.review {
        // 只复核实际地表内容和姿态。相机翻页与同源冷页补齐不撤销整张索引。
        let end = (*checked + SURFACES_PER_FRAME).min(snapshot.versions.len());
        if snapshot.epoch != epoch || snapshot.versions[*checked..end].iter()
            .any(|version| !queries.is_surface_current(&draft.scene_id, version)) {
            revoke(&mut state, &mut retire);
            return;
        }
        *checked = end;
        if end == snapshot.versions.len() {
            if let Some(old) = session.draft.as_mut().unwrap().terrain_ground.replace(snapshot.clone()) {
                release(&mut retire, old);
            }
            state.capture = None;
            state.retired = None;
        }
        return;
    }
    for _ in 0..SURFACES_PER_FRAME {
        let Some(entity) = queries.next_instance(capture.cursor) else {
            let inputs = std::mem::take(&mut capture.inputs);
            let map = draft.scene_id.clone();
            let objects = objects.clone();
            let current = draft.terrain_ground.clone();
            let retired = state.retired.as_ref().filter(|(owner, _)| current.is_none() && owner == &map)
                .map(|(_, generation)| *generation);
            state.work = Some(AsyncComputeTaskPool::get().spawn(async move {
                let mut ground = TerrainGroundSnapshot::refresh(solver, current, map, revision, objects, inputs, epoch)?;
                if let Some(previous) = retired {
                    Arc::get_mut(&mut ground).expect("无旧快照时仅后台持有新索引").generation = previous.wrapping_add(1);
                }
                Ok(ground)
            }));
            return;
        };
        capture.cursor = Some(entity);
        if let Some(input) = queries.capture_versioned(entity, &draft.scene_id) {
            capture.inputs.push(input);
        }
    }
}
pub(super) fn cursor(mut editor: ResMut<SceneEditorState>,
    mut cursor_hit: ResMut<SceneCursorHit>, session: Res<EditorAuthoringSession>, mut cursor: ResMut<TerrainGroundCursor>,
    ownership: (
        Option<Res<crate::resources::SceneEditorNumericScrubMouseGuard>>,
        Option<Res<crate::resources::SceneBrowserState>>,
        Option<Res<crate::resources::SceneBrowserDragState>>,
        Option<Res<crate::authoring::TerrainExternalChangeState>>,
        Option<Res<crate::viewport::placement_move::PlacementMoveState>>,
        Option<Res<crate::resources::SceneEditorSettingsState>>,
        Option<Res<crate::viewport::modes::ViewportModeState>>,
        Option<Res<feathrise_editor_core::PresetWorkspaceState>>,
    ),
    keys: Option<Res<ButtonInput<KeyCode>>>, mouse: Option<Res<ButtonInput<MouseButton>>>,
    lod: crate::authoring::mesh_lod::MeshLodInputGate,
    backend: TerrainBackend, queries: TerrainQuerySources, mut retire: Retirement,
    windows: Query<&Window, With<bevy::window::PrimaryWindow>>) {
    let current = session.draft.as_ref().and_then(|draft| draft.terrain_ground.clone()
        .filter(|ground| ground.scene_id == draft.scene_id && ground.revision == session.terrain_revision
            && queries.ground_epoch(&draft.scene_id) == Some(ground.epoch)));
    if cursor.accepted.as_ref().is_some_and(|(old, ..)| current.as_ref().is_none_or(|ground| !Arc::ptr_eq(old, ground))) {
        release(&mut retire, cursor.accepted.take().unwrap().0);
    }
    let owns_cursor = session.draft.as_ref().is_some_and(|draft| draft.manifest.terrains.is_some());
    let usable = owns_cursor && editor.open && lod.ready() && !editor.close_requested && !editor.save_requested
        && session.draft.as_ref().is_some_and(|draft|
            editor.selected_scene_id.as_ref() == Some(&draft.scene_id));
    let input_available = usable && !session.saving && !editor.new_scene_dialog_open
        && !editor.suppress_world_pick_this_frame && !editor.unsaved_changes_confirmation_open()
        && editor.pending_scene_transition.is_none() && !editor.scene_transition_in_progress
        && !ownership.0.as_ref().is_some_and(|guard| guard.blocked())
        && !ownership.1.as_ref().is_some_and(|browser| browser.dialog.is_some())
        && !ownership.2.as_ref().is_some_and(|drag| drag.blocks_other_mouse())
        && !ownership.3.as_ref().is_some_and(|conflict| conflict.modal_open())
        && !ownership.4.as_ref().is_some_and(|movement| movement.owns_mouse())
        && !ownership.5.as_ref().is_some_and(|settings| settings.open || settings.owns_mouse_this_frame)
        && !ownership.6.as_ref().is_some_and(|mode| mode.pointer_over_controls)
        && !ownership.7.as_ref().is_some_and(|workspace| workspace.active_tab != feathrise_editor_core::PresetWorkspaceTab::Scene)
        && !keys.as_ref().is_some_and(|keys| keys.just_pressed(KeyCode::Escape))
        && !mouse.as_ref().is_some_and(|mouse| mouse.any_pressed([MouseButton::Right, MouseButton::Middle]))
        && windows.iter().all(|window| window.focused);
    cursor.input_available = input_available;
    cursor.paint_hit = None;
    cursor.paint_pending = false;
    let paint_available = input_available
        && mouse.as_ref().is_some_and(|mouse| mouse.pressed(MouseButton::Left))
        && !keys.as_ref().is_some_and(|keys| keys.any_pressed([KeyCode::ControlLeft, KeyCode::ControlRight]))
        && matches!(editor.tool, crate::types::EditorTool::Surface | crate::types::EditorTool::Vegetation
            | crate::types::EditorTool::Raise | crate::types::EditorTool::Lower
            | crate::types::EditorTool::Smooth | crate::types::EditorTool::Flatten | crate::types::EditorTool::Water)
        && cursor.ray.is_some() && cursor.identity.is_some();
    if !paint_available { cursor.paint_anchor = None; }
    let mut paint_completed = false;
    // hover仍占槽时pending尚无CursorWork快照；必须直接核对按下时冻结的地形身份，换代后永久废票。
    let pending_changed = cursor.pending_click.as_ref().is_some_and(|(identity, _)| cursor.identity.as_ref() != Some(identity)
        || identity.revision != session.revision || !identity.matches_ground(session.terrain_revision, current.as_ref()));
    let running_changed = cursor.work.as_ref().is_some_and(|work| work.click && work.click_ticket == cursor.click_ticket
        && (cursor.identity.as_ref() != Some(&work.identity) || work.identity.revision != session.revision
            || !work.identity.matches_ground(session.terrain_revision, current.as_ref()) || !Arc::ptr_eq(&editor.terrain_hidden, &work.hidden)
            || current.as_ref().is_none_or(|ground| !ground.same_ground(&work.snapshot))));
    if !input_available || pending_changed || running_changed {
        cursor.cancel_click(); // 阻塞帧立即换票；解锁、相机或偏好恢复后，旧原始射线也不能重新获得点击权限。
        cursor_hit.ground_click_world = None;
        cursor_hit.ground_click_is_lower_layer = false;
    }
    if !input_available || cursor.display.as_ref().is_some_and(|sample|
        sample.authority != cursor.click_ticket
            || cursor.ray.is_none_or(|ray| ray.epoch != sample.ray.epoch)
            || cursor.identity.as_ref().is_none_or(|identity| !super::paint_cursor::same_display_context(
                sample, identity, session.draft.as_ref()))) {
        cursor.display = None; // 只复用同源真点；退出视口、切换场景、相机/按压换代立即交回普通鼠标。
    }
    if let Some(result) = cursor.work.as_mut().and_then(|work| check_ready(&mut work.task)) {
        let work = cursor.work.take().unwrap();
        let strict_context = cursor.identity.as_ref() == Some(&work.identity);
        // 本笔密度/地表采用会推进通用修订，但真实几何没有变；连续消费者各自核对预期作者修订。
        // 严格点击和悬停仍走完整相等，不能借这条门把旧射线变成新的对象选择。
        let continuous_context = cursor.identity.as_ref().is_some_and(|identity|
            super::paint_cursor::same_context(&work.identity, identity));
        if usable && (strict_context || continuous_context)
            && Arc::ptr_eq(&editor.terrain_hidden, &work.hidden)
            && current.as_ref().is_some_and(|ground| ground.same_ground(&work.snapshot)) {
            if input_available && work.click_ticket == cursor.click_ticket
                && cursor.ray.is_some_and(|ray| ray.epoch == work.ray.epoch) {
                cursor.display = result.visible.as_ref().map(|hit| CursorDisplaySample {
                    identity: work.identity.clone(), ray: work.ray, authority: cursor.click_ticket,
                    hit: CursorDisplayHit { terrain: hit.terrain.clone(), point: hit.point, volume_surface: hit.volume_surface },
                    definition: work.snapshot.object_definition(&hit.terrain).cloned(),
                }); // 显示新完成真点，不把它冒充当前严格射线命中或单击。
            }
            if paint_available && work.click_ticket == cursor.click_ticket
                && cursor.ray.is_some_and(|ray| ray.epoch == work.ray.epoch) {
                paint_completed = true;
                cursor.paint_hit = result.visible.as_ref().and_then(|hit| hit.paint_point.map(|point|
                    CursorPaintHit { terrain: hit.terrain.clone(), point, from: hit.paint_from }));
                cursor.paint_anchor = cursor.paint_hit.clone().map(|hit| CursorPaintAnchor {
                    identity: work.identity.clone(), ray: work.ray, authority: cursor.click_ticket, hit,
                });
                // 连续鼠标移动只改变射线位置，不能把真实后台完成点当成悬停过期而永久饿死。
            }
            if strict_context && work.click && input_available && work.click_ticket == cursor.click_ticket {
                // 点击必须完整判定上层遮挡。保留悬停点，也不能把它当成本次点击的落点。
                match (&result.complete, &result.visible) {
                    (Ok(()), Some(hit)) => {
                        cursor_hit.ground_click_world = Some(hit.point);
                        cursor_hit.ground_click_is_lower_layer = hit.lower_layer;
                        cursor.click_terrain = Some(hit.terrain.clone());
                        cursor.click_snap = work.click_snap;
                    }
                    (Ok(()), None) => editor.status = "本次单击没有命中真实地形表面".into(),
                    (Err(feathrise_scene::ClipmapGroundHit::WaitingForHeight), _) =>
                        editor.status = "地形高度页尚未就绪，请稍后重新单击".into(),
                    (Err(_), _) => editor.status = "地形查询失败，本次单击未生效".into(),
                }
            }
            if strict_context && cursor.ray == Some(work.ray) && current.as_ref().is_some_and(|ground| Arc::ptr_eq(ground, &work.snapshot)) {
                cursor.accepted = Some((work.snapshot.clone(), work.ray, work.hidden, result));
            }
        }
        if current.as_ref().is_none_or(|ground| !Arc::ptr_eq(ground, &work.snapshot)) { release(&mut retire, work.snapshot); }
    }
    if !input_available {
        cursor.accepted = None; cursor.terrain = None; cursor.volume_ray = None;
        cursor_hit.brush_terrain_id = None;
        // 旧单地形由相机系统发布真实GLB命中；多对象查询退出时只回收自己的槽，不能抹掉另一条拾取路径。
        if owns_cursor {
            cursor_hit.cursor_world = None; cursor_hit.brush_cursor_world = None;
            cursor_hit.cursor_triangle = None; cursor_hit.brush_cursor_triangle = None;
        }
        return; // 阻塞只轮询既有任务；解锁后可恢复悬停，但必须有新按下才重新获得点击权限。
    }
    // 持续悬停缓存仍按实际页快照重查，不能让旧缺页结果挡住新到的作者页。
    let accepted = cursor.accepted.as_ref().filter(|(snapshot, ray, hidden, _)| cursor.ray == Some(*ray)
        && Arc::ptr_eq(hidden, &editor.terrain_hidden)
        && current.as_ref().is_some_and(|ground| Arc::ptr_eq(ground, snapshot))).map(|(_, _, _, trace)| trace);
    // 悬停由 display 单独保留。雕刻、积水等工具直接读取世界落点，遮挡未判明时不能发布后层坐标。
    let hit = accepted.filter(|trace| trace.complete.is_ok()).and_then(|trace| trace.visible.as_ref());
    let terrain = hit.map(|hit| hit.terrain.clone());
    let point = hit.map(|hit| hit.point);
    let volume_ray = hit.filter(|hit| hit.volume_surface).and(cursor.ray).map(|ray| (ray.origin, ray.direction));
    let stationary_paint = hit.and_then(|hit| hit.paint_point.map(|point|
        CursorPaintHit { terrain: hit.terrain.clone(), point, from: Some(point) }));
    if paint_available && cursor.paint_hit.is_none() && !paint_completed {
        cursor.paint_hit = stationary_paint;
        if let (Some(hit), Some(identity), Some(ray)) = (cursor.paint_hit.clone(), cursor.identity.clone(), cursor.ray) {
            cursor.paint_anchor = Some(CursorPaintAnchor { identity, ray, authority: cursor.click_ticket, hit });
        }
    }
    cursor.terrain = terrain;
    cursor.volume_ray=volume_ray;
    cursor_hit.brush_terrain_id = cursor.terrain.clone();
    cursor_hit.cursor_world = point; cursor_hit.brush_cursor_world = cursor_hit.cursor_world;
    cursor_hit.cursor_triangle = None; cursor_hit.brush_cursor_triangle = None;
    if cursor.work.is_some() {
        cursor.paint_pending = paint_available && !paint_completed && cursor.paint_hit.is_none()
            && cursor.work.as_ref().is_some_and(|work| cursor.identity.as_ref().is_some_and(|identity|
                super::paint_cursor::same_context(&work.identity, identity))
                && work.click_ticket == cursor.click_ticket && cursor.ray.is_some_and(|ray| ray.epoch == work.ray.epoch));
        return;
    }
    let Some(snapshot) = current else { return; };
    let request = if let Some((identity, ray)) = cursor.pending_click.take() { Some((identity, ray, true)) }
        else { cursor.identity.clone().zip(cursor.ray).filter(|(_, ray)| cursor.accepted.as_ref()
            .is_none_or(|(accepted, old, hidden, _)| !Arc::ptr_eq(accepted, &snapshot) || *old != *ray
                || !Arc::ptr_eq(hidden, &editor.terrain_hidden))).map(|(identity, ray)| (identity, ray, false)) };
    if let Some((identity, ray, click)) = request {
        let frozen = snapshot.clone();
        let hidden = editor.terrain_hidden.clone(); let frozen_hidden = hidden.clone();
        let click_ticket = cursor.click_ticket;
        let click_snap = if click { cursor.pending_click_snap.take() } else { None };
        let previous = cursor.paint_anchor.as_ref().filter(|anchor| paint_available
            && anchor.authority == click_ticket && anchor.ray.epoch == ray.epoch
            && super::paint_cursor::same_context(&anchor.identity, &identity))
            .map(|anchor| (anchor.hit.terrain.clone(), anchor.hit.point));
        let request = GroundRay {
            origin: ray.origin, direction: ray.direction, camera: identity.camera,
            orthographic: identity.orthographic, paint: paint_available.then_some(identity.tool), previous,
        };
        let trace = backend.tools().trace;
        let task = AsyncComputeTaskPool::get().spawn(async move { trace(&frozen, &frozen_hidden, request) });
        cursor.work = Some(CursorWork { snapshot, ray, identity, click, click_ticket, click_snap, hidden, task });
        cursor.paint_pending = paint_available && !paint_completed && cursor.paint_hit.is_none();
    }
}
