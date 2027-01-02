//! 场景中的源 GLB 走公共网格工作台；验收实际表面、历史和同源实例。

use super::{
    ASSET_PATH, GROUP, MAIN_ASSET_PATH, MAIN_MODEL, MODEL, StartupScreenshot, blender_handoff_only, branch_collapsed,
    check_ready, click_control, dense_mesh_only, folder_row, key, main_mesh_only, move_cursor, pointer_click,
    request_screenshot, row_arrow, row_name, scene_row,
};
use super::native_mesh_dense::{CheckSource, ComparedSource, FrameSample, InputFrameTimer, ReadSource, SourceComparison};
use crate::{
    authoring::{
        EditorAuthoringSession, EditorCommand, source_glbs::SourceGlbEdits,
        mesh_edit::{MeshEditAction, MeshEditState, MeshElementKind, MeshSurfaceAction, validation_pick::{PickProgress, ValidationPickScan}},
    },
    components::SceneEditorViewport,
    resources::{SceneEditorState, SceneEditorViewportState},
    standalone::validation_fixture::{canvas_sampled_cursor, key_state},
    viewport::{modes::ViewportMode, placement_move::{MoveAxis, scene_move_camera, MoveInputContext}},
};
use bevy::{
    ecs::system::RunSystemOnce,
    input::{ButtonState, keyboard::Key},
    math::DVec2,
    prelude::*,
    ui::{RelativeCursorPosition, UiGlobalTransform},
    window::PrimaryWindow,
};
use feathrise_editor_animation_model::{surface::CandidateSource, types::{EmbeddedNodeIndex, EmbeddedPrimitive}};
use feathrise_scene::ScenePlacementInstance;
use serde_json::{Value, json};
use std::{collections::BTreeMap, fs, sync::Arc};

pub(super) const DRAG_OFFSET: DVec2 = DVec2::new(35.0, 15.0);
const DRAG_SAMPLES: u8 = 24;

/// 场景和独立模型使用相同的逐帧判据。窗口可能合并指针事件，只统计画布实际取样的变化。
#[derive(Default)]
pub(super) struct DragSamples {
    origin: DVec2,
    last_cursor: Option<Vec2>,
    last_display: Vec<[f32; 3]>,
    samples: u8,
    updates: u8,
    peak_motion: std::time::Duration,
    diagnostic: Option<String>,
}

impl DragSamples {
    fn cursor<C: Component>(world: &mut World) -> Option<Vec2> {
        world.query_filtered::<&RelativeCursorPosition, With<C>>().single(world).ok()?.normalized
    }

    pub(super) fn start<C: Component>(world: &mut World, window: Entity, origin: DVec2, before: &[[f32; 3]]) -> Self {
        let last_cursor = Self::cursor::<C>(world);
        move_cursor(world, window, origin + DRAG_OFFSET / f64::from(DRAG_SAMPLES));
        Self { origin, last_cursor, last_display: before.to_vec(), ..default() }
    }

    pub(super) fn advance<C: Component>(&mut self, world: &mut World, window: Entity, frame: u8,
        current: Vec<[f32; 3]>) -> Result<bool, String> {
        let cursor = Self::cursor::<C>(world);
        let sampled = cursor.is_some() && cursor != self.last_cursor;
        let updated = current != self.last_display;
        let edit = world.resource::<MeshEditState>();
        self.peak_motion = self.peak_motion.max(edit.validation_motion_time);
        if !edit.moving() { return Err("连续拖动期间手势中断".into()); }
        if sampled != updated && self.diagnostic.is_none() {
            self.diagnostic = Some(format!("第 {frame} 帧，取样 {sampled}，显示变化 {updated}，{}，{}，{}",
                world.resource::<SceneEditorState>().status, edit.validation_motion_status(),
                world.resource::<crate::ui::scene_source_glb::SceneProjection>().validation_status(world)));
        }
        if sampled {
            self.samples += 1;
            self.last_cursor = cursor;
        }
        if updated {
            self.updates += 1;
            self.last_display = current;
        }
        if frame == DRAG_SAMPLES {
            if self.samples < 2 || self.diagnostic.is_some() {
                return Err(format!("连续拖动 {:?} 的 {DRAG_SAMPLES} 帧中画布位置变化 {} 次，可见网格更新 {} 次，{}",
                    edit.kind, self.samples, self.updates, self.diagnostic.as_deref().unwrap_or_default()));
            }
            return Ok(true);
        }
        // 拖动中途模拟另一处网格的真实加载与回收。公共预览必须在本帧收口后跟上落点。
        if frame == DRAG_SAMPLES / 2 {
            drop(world.resource_mut::<Assets<Mesh>>().add(Cuboid::default()));
        }
        let offset = DRAG_OFFSET * (f64::from(frame + 1) / f64::from(DRAG_SAMPLES));
        move_cursor(world, window, self.origin + offset);
        Ok(false)
    }

    pub(super) fn proof(&self) -> Value {
        json!({"frames":DRAG_SAMPLES,"samples":self.samples,"updates":self.updates,
            "peak_motion_us":self.peak_motion.as_micros()})
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(in crate::standalone::validation_fixture) enum Step {
    Enter,
    Base,
    Pick(u8),
    Selected,
    ElementsCapture,
    Start,
    Move,
    Drag(u8),
    Preview,
    PreviewCapture,
    Cancel,
    MoveTool(u8),
    Handle(u8),
    Committed,
    Recheck(bool),
    ReleaseUndo,
    Undone,
    ReleaseRedo,
    Redone,
    Switch,
    Exit,
    Exited,
    ExitCapture,
    ReleaseExitUndo,
    ExitUndone,
    ReleaseExitRedo,
    ExitRedone,
    RevealOther(u8),
    SelectOther(u8),
    OtherSelected(u8),
    SelectOriginal(u8),
    OriginalSelected(u8),
    Reenter,
    Reentered,
    OpenSurface,
    Unwrap,
    SurfaceReady,
    SurfaceCapture,
    SurfaceUndo,
    SurfaceRestored,
    Reexit,
    Reexited(u8),
    ReloadStart,
    ReloadWait,
    ReloadCapture,
    Finished,
}

#[derive(Resource, Default)]
struct Witness {
    cursor: DVec2,
    pick: DVec2,
    handle_drag: Option<(Entity, DVec2, DVec2)>,
    release_waited: bool,
    commit_visible_frames: Option<usize>,
    quick_edge_move: bool,
    undo_len: usize,
    counts: [usize; 3],
    kind: usize,
    element: usize,
    affected: Arc<Vec<usize>>,
    cancelled: bool,
    original: Arc<Vec<u8>>,
    before: Vec<[f32; 3]>,
    stage_before: Vec<[f32; 3]>,
    drag: [DragSamples; 3],
    check_deferred: bool,
    before_uv: Option<(SourceGlbEdits, usize)>,
    after: Vec<[f32; 3]>,
    operations: Vec<Value>,
    diagnostic_wait: Option<std::time::Instant>,
    last_motion_diagnostic: String,
    move_key_sequence: u64,
    pick_press_sequence: u64,
    pick_scan: Option<ValidationPickScan>,
    reload_nodes: Vec<Entity>,
    reload_verified_nodes: Vec<Entity>,
    reload_waiting_for_proof: usize,
    reload_saved: u64,
    reload_history: Option<crate::authoring::domain_documents::HistoryRevision>,
    reload_draft: Option<crate::authoring::source_glbs::SourceGlbEdits>,
    reload_undo: usize,
    reload_redo: usize,
    reload_changed_frames: usize,
    reload_frames: usize,
    reload_mismatches: BTreeMap<&'static str, usize>,
    reload_examples: BTreeMap<&'static str, String>,
    dense: DenseWitness,
}

#[derive(Default)]
struct DenseWitness {
    read: Option<ReadSource>,
    file_check: Option<CheckSource>,
    file_verified: bool,
    before: Option<SourceGlbEdits>,
    after: Option<SourceGlbEdits>,
    comparison: Option<SourceComparison>,
    compared: Option<ComparedSource>,
    timing: InputFrameTimer,
    timing_label: Option<String>,
    input_frames: Vec<Value>,
    pick_timed: bool,
    preview_timed: bool,
}

/// 仅存储常数个取样位置；完整源顶点集合由后台比较任务持有。
#[derive(Resource)]
struct DenseSampling { count: usize, affected: Vec<usize> }

fn prepare_dense_sampling(world: &mut World) -> Result<(), String> {
    if !dense_mesh_only() || world.contains_resource::<DenseSampling>() { return Ok(()); }
    let count = std::env::var("FEATHRISE_SCENE_MESH_DENSE_COUNT").map_err(|_| "大网格验收缺少顶点数")?
        .parse::<usize>().map_err(|_| "大网格验收顶点数无效")?;
    if count == 0 { return Err("大网格验收缺少顶点".into()); }
    let affected = std::env::var("FEATHRISE_SCENE_MESH_DENSE_SAMPLES").ok().map(|value|
        value.split(',').map(|item| item.parse::<usize>().map_err(|_| "大网格重开采样索引无效"))
            .collect::<Result<Vec<_>, _>>()).transpose()?.unwrap_or_default();
    if affected.len() > 3 || affected.iter().any(|&index| index >= count) {
        return Err("大网格重开采样索引与来源不符".into());
    }
    world.insert_resource(DenseSampling { count, affected });
    Ok(())
}

fn dense_timing_begin(world: &World, witness: &mut Witness, suffix: &str) -> Result<(), String> {
    if dense_mesh_only() {
        witness.dense.timing.begin(world.resource::<bevy::diagnostic::FrameCount>().0)?;
        witness.dense.timing_label = Some(format!("{}_{suffix}", ["vertex", "edge", "face"][witness.kind]));
    }
    Ok(())
}

fn dense_pick_timing(world: &World, witness: &mut Witness) -> Result<(), String> {
    if !dense_mesh_only() || witness.dense.pick_timed { return Ok(()); }
    let (sequence, handled, _) = world.resource::<MeshEditState>().validation_pick_press();
    if sequence != witness.pick_press_sequence && sequence == handled {
        // Last 中看到拾取实际执行后，下一帧 Real delta 才覆盖该输入处理帧。
        dense_timing_begin(world, witness, "pick")?;
        witness.dense.pick_timed = true;
    }
    Ok(())
}

/// 大文件的撤销重做检查不可在帧内逐字节比较；历史必须回到同一冻结版本。
fn dense_draft_matches(world: &World, expected: Option<&SourceGlbEdits>) -> bool {
    if !dense_mesh_only() { return true; }
    let Some(expected) = expected else { return false; };
    let Some(draft) = world.resource::<EditorAuthoringSession>().draft.as_ref() else { return false; };
    if draft.scene_id.as_str() != "M1-SAMPLE" { return false; }
    !draft.source_glb_edits.differs_at(expected, target().1)
}

pub(super) fn begin() -> Step {
    Step::Enter
}

pub(super) fn begin_blender_draft(world: &mut World) -> Step {
    world.remove_resource::<Witness>();
    begin()
}

fn target() -> (&'static str, &'static str) {
    if main_mesh_only() { (MAIN_MODEL, MAIN_ASSET_PATH) } else { (MODEL, ASSET_PATH) }
}

fn other_instance() -> &'static str {
    if main_mesh_only() { "scene-tree-main-mesh-witness" } else { "scene-tree-group-0" }
}

/// 单图元引用先验证实例交接；原双材质专项仍独立覆盖跨图元建模。
fn single_primitive_fixture() -> bool {
    super::chosen_glb::skinned() || main_mesh_only() || dense_mesh_only() || blender_handoff_only() || super::placement_copy_only()
        || matches!(std::env::var("FEATHRISE_SCENE_TREE_STARTUP_VALIDATION").as_deref(), Ok("mesh-single" | "mesh-recipe"))
}

fn reload_fixture() -> bool {
    std::env::var("FEATHRISE_SCENE_TREE_STARTUP_VALIDATION").as_deref() == Ok("mesh-single")
        && std::env::var("FEATHRISE_SCENE_MESH_RELOAD_VALIDATION").as_deref() == Ok("1")
}

fn element_kind(index: usize) -> MeshElementKind {
    [MeshElementKind::Vertex, MeshElementKind::Edge, MeshElementKind::Face][index]
}

pub(super) fn advance(world: &mut World, step: &mut Step) -> Result<Option<Value>, String> {
    prepare_dense_sampling(world)?;
    if !world.contains_resource::<Witness>() {
        world.init_resource::<Witness>();
    }
    world
        .resource_scope(|world, mut witness: Mut<Witness>| advance_inner(world, step, &mut witness))
}

fn advance_inner(
    world: &mut World,
    step: &mut Step,
    witness: &mut Witness,
) -> Result<Option<Value>, String> {
    // 主场景原生节点和外部 GLB 一样检查延迟编码。大网格摘要与 Blender 交接会主动请求字节。
    if witness.check_deferred && world.resource::<EditorAuthoringSession>().draft.as_ref()
        .and_then(|draft| draft.source_glb_edits.version(target().1))
        .is_some_and(|version| !version.has_deferred_geometry()
            && !(matches!(*step, Step::SurfaceReady | Step::SurfaceCapture | Step::SurfaceUndo | Step::SurfaceRestored)
                && version.mounted_surface.is_some()))
    { return Err(format!("场景引用网格在 {step:?} 期间提前生成了完整 GLB")); }
    if dense_mesh_only() && let Some(milliseconds) = witness.dense.timing.observe(
        world.resource::<bevy::diagnostic::FrameCount>().0, world.resource::<Time<Real>>().delta())? {
        let label = witness.dense.timing_label.take().ok_or("大网格输入帧缺少操作身份")?;
        witness.dense.input_frames.push(json!({"input":label,"milliseconds":milliseconds}));
    }
    let window = world
        .query_filtered::<Entity, With<PrimaryWindow>>()
        .single(world)
        .map_err(|_| "场景源网格验收缺少窗口")?;
    if matches!(*step, Step::RevealOther(_) | Step::SelectOther(_) | Step::OtherSelected(_)
        | Step::SelectOriginal(_) | Step::OriginalSelected(_) | Step::Reenter | Step::Reentered
        | Step::Reexit | Step::Reexited(_))
        && (instance_positions(world, target().0).as_ref() != Some(&witness.after)
            || !other_matches(world, &witness.after, witness))
    {
        // 树滚动、点击和切换后的等待都逐帧核对，不能容许中间一帧闪回磁盘版本。
        return Err("切换实例期间，已确认网格或其他实例的原始网格发生变化".into());
    }
    if witness.handle_drag.is_some() && witness.kind == 0 {
        let state = world.resource::<MeshEditState>();
        let projection = world.resource::<crate::ui::scene_source_glb::SceneProjection>();
        if let Some(entry) = state.native_scene_base() {
            if let Some(error) = projection.error(&entry) {
                return Err(format!("场景源手柄 {step:?} 重新核对失败：{error}"));
            }
            if !witness.operations.is_empty() && state.moving() && projection.waiting_for_assets(&entry) {
                witness.release_waited = true;
            }
        }
        if matches!(*step, Step::Committed) && !state.moving() && !state.committing()
            && world.resource::<EditorAuthoringSession>().undo.len() == witness.undo_len
        {
            let diagnostic = motion_diagnostic(world, window, witness);
            return Err(format!("手柄松手后操作消失，未提交到草稿，按下 {:?}；{diagnostic}",
                world.resource::<MeshEditState>().validation_pick_press()));
        }
        if matches!(*step, Step::Handle(2 | 3)) || matches!(*step, Step::Committed) && state.moving() {
            witness.last_motion_diagnostic = format!("{step:?}，{}，{}",
                world.resource::<SceneEditorState>().status, state.validation_motion_status());
        }
    }
    if matches!(*step, Step::Committed | Step::MoveTool(_) | Step::Handle(_) | Step::Recheck(_)
        | Step::Undone | Step::Redone | Step::Switch)
        && let Some(seconds) = diagnostic_timeout(witness)
    {
        let diagnostic = motion_diagnostic(world, window, witness);
        let session = world.resource::<EditorAuthoringSession>();
        return Err(format!("手柄或提交后等待重新编辑 {step:?} 超过 {seconds} 秒，撤销 {}/{}，按下 {:?}：{diagnostic}",
            session.undo.len(), witness.undo_len + witness.kind + 1, world.resource::<MeshEditState>().validation_pick_press()));
    }
    // 首帧可能只是借用原画面。逐帧核对到新节点正式接回、截图完成及交回保存前。
    if let Some(expected) = witness.reload_draft.as_ref() {
        let session = world.resource::<EditorAuthoringSession>();
        if session.undo.len() != witness.reload_undo || session.redo.len() != witness.reload_redo
            || witness.reload_history.as_ref().is_none_or(|history| !history.current(session))
            || session.successful_save_sequence != witness.reload_saved
            || session.draft.as_ref().is_none_or(|draft| draft.source_glb_edits.verify_current(expected).is_err())
        { return Err("源文件重载改变了已确认草稿、历史或保存序号".into()); }
        if *step != Step::ReloadWait && all_instances(world).is_none_or(|instances|
            instances.iter().any(|(_, positions)| positions != &witness.after)) {
            return Err("重载截图期间未持续显示完整草稿".into());
        }
        if !witness.reload_verified_nodes.is_empty() {
            if instance_nodes(world, &INSTANCE_IDS, target().1).as_ref() != Some(&witness.reload_verified_nodes) {
                return Err("重载截图期间已核实的实例节点再次变化".into());
            }
            if !world.resource::<crate::ui::scene_source_glb::SceneProjection>()
                .validation_reload_ready(world, &witness.reload_verified_nodes, target().1) { return Ok(None); }
        }
    }
    let check_quick_move = witness.kind == 1 && !dense_mesh_only() && !super::chosen_glb::skinned();
    *step = match *step {
        Step::Enter => {
            let Some((cursor, relative)) = canvas(world) else {
                return Ok(None);
            };
            if !relative.cursor_over() {
                move_cursor(world, window, cursor);
                return Ok(None);
            }
            let Some(before) = instance_positions(world, target().0) else {
                return Ok(None);
            };
            let path = feathrise_editor_core::editor_project_paths()
                .ok_or("缺少夹具资产根")?
                .asset_root()
                .join(target().1);
            if dense_mesh_only() {
                let read = witness.dense.read.get_or_insert_with(|| ReadSource::start(path));
                let Some(result) = read.poll() else { return Ok(None); };
                witness.original = result?;
                witness.dense.read = None;
            } else {
                witness.original = Arc::new(fs::read(path).map_err(|error| error.to_string())?);
            }
            witness.before = before;
            witness.cursor = cursor;
            witness.check_deferred = !dense_mesh_only() && !blender_handoff_only();
            witness.undo_len = world.resource::<EditorAuthoringSession>().undo.len();
            key(world, KeyCode::Tab, Key::Tab, None)?;
            Step::Base
        }
        Step::Base => {
            let state = world.resource::<MeshEditState>();
            // 目标认领早于异步工作网格就绪，拾取须等待公共输入条件成立。
            if !state.input_ready() || state.native_node().is_none() || state.moving() {
                // 仅显式启用时缩短本次失败诊断；默认验收时限和成功条件保持原样。
                let seconds = std::env::var("FEATHRISE_SCENE_MESH_DIAGNOSTIC_SECONDS").ok()
                    .and_then(|value| value.parse::<u64>().ok()).filter(|value| *value > 0);
                if let Some(seconds) = seconds {
                    let started = *witness.diagnostic_wait.get_or_insert_with(std::time::Instant::now);
                    if started.elapsed() >= std::time::Duration::from_secs(seconds) {
                        let state = world.resource::<MeshEditState>();
                        let projection = world.get_resource::<crate::ui::scene_source_glb::SceneProjection>()
                            .map_or_else(|| "无场景投影".into(), |projection| projection.validation_status(world));
                        return Err(format!("场景网格基础诊断等待 {seconds} 秒：编辑 {}，输入就绪 {}，手势 {}，待进入 {}，等待确认 {}；{projection}",
                            state.active(), state.input_ready(), state.moving(), state.pending_scene_entry().is_some(),
                            state.committing()));
                    }
                }
                return Ok(None);
            }
            witness.diagnostic_wait = None;
            if super::recipe_mesh_only() && state.mesh_counts() != Some([8, 12, 6]) {
                return Err(format!("引用的参数立方体未按六个四边面打开，实际为 {:?}", state.mesh_counts()));
            }
            Step::Pick(0)
        }
        Step::Pick(frame) => {
            if frame == 0 {
                let state = world.resource::<MeshEditState>();
                if !state.input_ready() || state.kind != element_kind(witness.kind) {
                    return Ok(None);
                }
                let Some((element, cursor, affected)) = pick_target(world, witness)? else { return Ok(None); };
                witness.element = element;
                witness.pick = cursor;
                witness.affected = Arc::new(affected);
                if dense_mesh_only() {
                    witness.dense.pick_timed = false;
                    let affected = witness.affected.as_slice();
                    world.resource_mut::<DenseSampling>().affected = vec![affected[0], affected[affected.len() / 2], affected[affected.len() - 1]];
                }
            }
            if frame == 1 {
                witness.pick_press_sequence = world.resource::<MeshEditState>().validation_pick_press().0;
                if check_quick_move { backlog_mesh_events(world); }
            }
            if frame >= 2 { dense_pick_timing(world, witness)?; }
            let mut pending = Some((witness.pick, frame));
            pointer_click(world, &mut pending, window, witness.pick, MouseButton::Left);
            if frame == 2 && check_quick_move {
                // 松开选边的同一帧按 G，不等校验结束，也不补发按键。
                let state = world.resource::<MeshEditState>();
                if !state.validation_pick_pending() {
                    return Err(format!("快速移动未覆盖等待中的选边，按下记录 {:?}", state.validation_pick_press()));
                }
                witness.move_key_sequence = state.validation_move_key().0;
                key(world, KeyCode::KeyG, Key::Character("g".into()), None)?;
            }
            pending.map_or(Step::Selected, |(_, next)| Step::Pick(next))
        }
        Step::Selected => {
            dense_pick_timing(world, witness)?;
            let state = world.resource::<MeshEditState>();
            let (sequence, handled, context) = state.validation_pick_press();
            // 同源实例正在登记图元时，实际输入会把点击保留至资产收口。等待原按下的
            // 处理回执，既不补发点击，也不能拿上次相同的选区冒充本次成功。
            if sequence != witness.pick_press_sequence && state.validation_pick_pending() { return Ok(None); }
            if sequence == witness.pick_press_sequence || handled != sequence
                || !state.selected_only(element_kind(witness.kind), witness.element) {
                return Err(format!("场景源网格未通过窗口选中单个{:?} {}，当前数量 {}；按下已采样 {}，已执行拾取 {}，{context}；窗口目标 {:?}，状态 {:?}",
                    element_kind(witness.kind), witness.element, state.selected_count(), sequence != witness.pick_press_sequence,
                    sequence != witness.pick_press_sequence && handled == sequence, witness.pick,
                    world.resource::<SceneEditorState>().status));
            }
            if check_quick_move && !witness.quick_edge_move {
                let (sequence, started, context) = state.validation_move_key();
                if sequence == witness.move_key_sequence || sequence != started || !state.moving() {
                    return Err(format!("选边后紧接的 G 未启动变换，{context}"));
                }
                witness.quick_edge_move = true;
                key(world, KeyCode::Escape, Key::Escape, None)?;
                return Ok(None);
            }
            witness.counts[witness.kind] = state.selected_count();
            if dense_mesh_only() && !witness.dense.pick_timed { return Err("大网格选择缺少真实拾取帧回执".into()); }
            let Some(before) = instance_positions(world, target().0) else { return Ok(None); };
            if check_quick_move && (world.resource::<MeshEditState>().moving() || before != witness.after
                || world.resource::<EditorAuthoringSession>().undo.len() != witness.undo_len + witness.kind)
            {
                return Err("取消快速移动后，网格、手势或历史没有恢复".into());
            }
            witness.stage_before = before;
            if dense_mesh_only() {
                witness.dense.before = world.resource::<EditorAuthoringSession>().draft.as_ref()
                    .map(|draft| draft.source_glb_edits.clone());
                witness.dense.comparison = None;
                witness.dense.compared = None;
                witness.dense.after = None;
                witness.dense.file_check = None;
                witness.dense.file_verified = false;
            }
            if witness.kind == 0 && witness.cancelled {
                Step::MoveTool(0)
            } else if witness.kind == 2 {
                let file = crate::ui::gltf_browser::asset_file_name(target().1);
                for label in ["面模式", "已选 1 面", "挤出 E", &format!("源文件 {file}"),
                    &format!("正在编辑 {file}，修改影响该源节点的全部引用。")] {
                    if !super::visible_text(world, label) {
                        return Err(format!("选面后未显示「{label}」"));
                    }
                }
                request_screenshot(world, "scene-glb-mesh-elements.png")?;
                Step::ElementsCapture
            } else {
                move_cursor(world, window, witness.cursor);
                Step::Start
            }
        }
        Step::ElementsCapture => {
            if !screenshot_done(world)? {
                return Ok(None);
            }
            move_cursor(world, window, witness.cursor);
            Step::Start
        }
        Step::Start => {
            if !canvas_sampled_cursor::<SceneEditorViewport>(world, window, witness.cursor) {
                move_cursor(world, window, witness.cursor);
                return Ok(None);
            }
            let state = world.resource::<MeshEditState>();
            if !state.selected_only(element_kind(witness.kind), witness.element) {
                return Err("开始移动前，场景源网格的元素选区已变化".into());
            }
            let Some(entry) = state.native_scene_base() else {
                return Err("开始移动前，场景源网格的编辑目标已失效".into());
            };
            let session = world.resource::<EditorAuthoringSession>();
            let current_draft = session.draft.as_ref().is_some_and(|draft|
                draft.scene_id == entry.object.scene_id
                    && draft.source_glb_edits.verify_current(&entry.edits).is_ok());
            let current_root = world.get::<ScenePlacementInstance>(entry.root).is_some_and(|root|
                root.is_active() && root.scene_id() == &entry.object.scene_id
                    && root.id() == target().0 && root.asset_path() == target().1);
            if !current_root || entry.source.path != target().1 {
                return Err("开始移动前，场景 GLB 的真实实例或来源已变化".into());
            }
            // 工作网格存在并不代表来源、草稿与实际画面的交接票据已就绪。
            let ready = state.input_ready()
                && current_draft && !session.source_glb_busy && !session.saving
                && world.get_resource::<crate::ui::scene_source_glb::SceneProjection>()
                    .is_some_and(|projection| projection.ready(&entry));
            if !ready {
                if let Some(seconds) = diagnostic_timeout(witness) {
                    let diagnostic = motion_diagnostic(world, window, witness);
                    return Err(format!("场景网格移动准备等待 {seconds} 秒：{diagnostic}"));
                }
                return Ok(None);
            }
            witness.diagnostic_wait = None;
            witness.move_key_sequence = state.validation_move_key().0;
            witness.dense.preview_timed = false;
            key(world, KeyCode::KeyG, Key::Character("g".into()), None)?;
            Step::Move
        }
        Step::Move => {
            let state = world.resource::<MeshEditState>();
            if !state.moving() {
                let (sequence, started_sequence, input) = state.validation_move_key();
                let observed = sequence != witness.move_key_sequence;
                let started = observed && started_sequence == sequence;
                let input = input.to_owned();
                let diagnostic = motion_diagnostic(world, window, witness);
                return Err(format!("场景网格移动未保持：输入系统收到 G {observed}，已启动手势 {started}，按键当帧 [{input}]；{diagnostic}"));
            }
            witness.last_motion_diagnostic = state.validation_motion_status();
            dense_timing_begin(world, witness, "move_key")?;
            if (!witness.cancelled || witness.kind != 0) && !dense_mesh_only() && !blender_handoff_only() {
                witness.drag[witness.kind] = DragSamples::start::<SceneEditorViewport>(world, window,
                    witness.cursor, &witness.stage_before);
                Step::Drag(1)
            } else {
                move_cursor(world, window, witness.cursor + DRAG_OFFSET);
                Step::Preview
            }
        }
        Step::Drag(frame) => {
            // 连续移动期间直接读当前可见图元。只在指针停下后刷新一次的实现也能通过单落点测试。
            let current = instance_positions(world, target().0).ok_or("连续拖动时缺少完整的可见网格")?;
            if !other_matches(world, &witness.stage_before, witness)
                || world.resource::<EditorAuthoringSession>().undo.len() != witness.undo_len + witness.kind
            {
                return Err("连续拖动期间同源实例变化或提前写入历史".into());
            }
            if witness.drag[witness.kind].advance::<SceneEditorViewport>(world, window, frame, current)? {
                Step::Preview
            } else {
                Step::Drag(frame + 1)
            }
        }
        Step::Preview => {
            let state = world.resource::<MeshEditState>();
            if !state.moving() {
                // 手势退出后 movement 已被清空；保留上一帧票据和实际状态供验收定位。
                let diagnostic = motion_diagnostic(world, window, witness);
                return Err(format!("场景源网格的移动意外退出：{diagnostic}"));
            }
            witness.last_motion_diagnostic = state.validation_motion_status();
            let requested = state.native_scene_surface_candidate().is_some();
            let moved_cursor = witness.cursor + DRAG_OFFSET;
            let sampled = canvas_sampled_cursor::<SceneEditorViewport>(world, window, moved_cursor);
            if sampled && dense_mesh_only() && !witness.dense.preview_timed {
                dense_timing_begin(world, witness, "drag")?;
                witness.dense.preview_timed = true;
            }
            // 窗口后端可在下一帧以真实光标覆盖合成事件；验证画布已取到落点、公共手势已产出候选且表面确实变化。
            if !sampled || !requested
                || moved_positions(world, witness).is_none()
            {
                // 仅专用诊断缩短等待；完整验收仍要求真实网格改变和截图。
                let seconds = std::env::var("FEATHRISE_SCENE_MESH_DIAGNOSTIC_SECONDS").ok()
                    .and_then(|value| value.parse::<u64>().ok()).filter(|value| *value > 0);
                if let Some(seconds) = seconds {
                    let started = *witness.diagnostic_wait.get_or_insert_with(std::time::Instant::now);
                    if started.elapsed() >= std::time::Duration::from_secs(seconds) {
                        let diagnostic = motion_diagnostic(world, window, witness);
                        return Err(format!("场景网格手势诊断等待 {seconds} 秒：{diagnostic}"));
                    }
                }
                move_cursor(world, window, moved_cursor);
                return Ok(None);
            }
            witness.diagnostic_wait = None;
            if !witness.cancelled {
                request_screenshot(world, "scene-glb-mesh-drag.png")?;
                Step::PreviewCapture
            } else {
                witness.commit_visible_frames = Some(0);
                key(world, KeyCode::Enter, Key::Enter, None)?;
                Step::Committed
            }
        }
        Step::PreviewCapture => {
            if !screenshot_done(world)? {
                move_cursor(world, window, witness.cursor + DRAG_OFFSET);
                return Ok(None);
            }
            key(world, KeyCode::Escape, Key::Escape, None)?;
            Step::Cancel
        }
        Step::Cancel => {
            if world.resource::<MeshEditState>().moving()
                || instance_positions(world, target().0)
                    .is_none_or(|positions| positions != witness.stage_before)
                || !dense_draft_matches(world, witness.dense.before.as_ref())
            {
                return Ok(None);
            }
            if world.resource::<EditorAuthoringSession>().undo.len() != witness.undo_len + witness.kind {
                return Err("取消场景源网格预览不应增加历史".into());
            }
            witness.cancelled = true;
            if !single_primitive_fixture() {
                Step::MoveTool(0)
            } else {
                move_cursor(world, window, witness.cursor);
                Step::Start
            }
        }
        Step::MoveTool(frame) => {
            if frame == 0 && world.resource::<MeshEditState>().tool == ViewportMode::Move {
                Step::Handle(0)
            } else {
                let Some(button) = super::air_wall::mode_button(world, ViewportMode::Move) else { return Ok(None); };
                click_control(world, button, frame)?.map_or(Step::Handle(0), Step::MoveTool)
            }
        }
        Step::Handle(frame) => {
            // 只在按下前投影一次，移动后顶点和手柄会随鼠标改变位置。
            if frame == 0 {
                let state = world.resource::<MeshEditState>();
                let origin = state.vertex_position(witness.element).ok_or("手柄拖动时丢失场景编辑顶点")?;
                witness.handle_drag = [MoveAxis::X, MoveAxis::Y, MoveAxis::Z].into_iter()
                    .find_map(|axis| super::air_wall::axis_drag(world, origin, axis, 0.25));
            }
            let pointer = witness.handle_drag.ok_or("无法投影场景源顶点的移动手柄")?;
            if frame == 1 || frame == 3 {
                let cursor = if frame == 1 { pointer.1 } else { pointer.2 };
                if !canvas_sampled_cursor::<SceneEditorViewport>(world, window, cursor) {
                    move_cursor(world, window, cursor);
                    return Ok(None);
                }
            }
            if frame == 2 && !witness.operations.is_empty() {
                // 第二次按下后打断资产校验。即使松手早于重验完成，也必须处理这次落点。
                backlog_mesh_events(world);
            }
            if frame == 3 {
                // 第一笔等真实模型发生位移才松手。第二笔故意在资产复核中松手，首个可见落点出现后再连续核验。
                let moved = world.resource::<MeshEditState>().native_scene_surface_candidate().is_some()
                    && moved_positions(world, witness).is_some();
                if !moved && witness.operations.is_empty() {
                    move_cursor(world, window, pointer.2);
                    return Ok(None);
                }
                witness.commit_visible_frames = moved.then_some(0);
            }
            super::air_wall::drag(world, pointer, frame);
            if frame == 3 { Step::Committed } else { Step::Handle(frame + 1) }
        }
        Step::Committed => {
            // 回执和工作网格可以稍后抵达。已显示过的位移在此期间任一帧丢失都必须失败。
            let Some(positions) = moved_positions(world, witness) else {
                let Some(frames) = witness.commit_visible_frames else { return Ok(None); };
                let diagnostic = motion_diagnostic(world, window, witness);
                return Err(format!("场景 {:?} 确认第 {} 帧可见模型缺失或退回原位，{diagnostic}",
                    element_kind(witness.kind), frames + 1));
            };
            *witness.commit_visible_frames.get_or_insert(0) += 1;
            let session = world.resource::<EditorAuthoringSession>();
            if session.source_glb_busy
                || session.undo.len() != witness.undo_len + witness.kind + 1
                || !matches!(
                    session.undo.last(),
                    Some(EditorCommand::SourceGlbsChanged { .. })
                )
            {
                return Ok(None);
            }
            let edits = session.draft.as_ref().ok_or("确认后缺少场景草稿")?.source_glb_edits.clone();
            if dense_mesh_only() {
                if witness.dense.compared.is_none() {
                    if witness.dense.comparison.is_none() {
                        let before = witness.dense.before.clone().ok_or("大网格操作缺少冻结基线")?;
                        witness.dense.after = Some(edits.clone());
                        let original = witness.original.clone();
                        let path = target().1;
                        // 大模型专项要对照每笔完整 GLB 的摘要，仅在独立验收任务中取得对应字节。
                        witness.dense.comparison = Some(SourceComparison::start(move || {
                            let before = before.version(path).map(|v| v.encoded_bytes()).transpose()?.unwrap_or(original);
                            let after = edits.version(path).ok_or("大网格确认后缺少真实源草稿")?.encoded_bytes()?;
                            Ok((before, after))
                        }, 0, witness.affected.clone()));
                    }
                    let Some(result) = witness.dense.comparison.as_mut().unwrap().poll() else { return Ok(None); };
                    witness.dense.compared = Some(result?);
                    witness.dense.comparison = None;
                }
            } else {
                let changed: Vec<_> = witness.stage_before.iter().zip(&positions).enumerate()
                    .filter_map(|(index, (before, after))| (before != after).then_some(index)).collect();
                if positions.len() != witness.stage_before.len() || changed.as_slice() != witness.affected.as_slice() {
                    return Err(format!("{:?}移动的源顶点与真实选区不符：预期 {:?}，实际 {:?}",
                        element_kind(witness.kind), witness.affected, changed));
                }
            }
            let state = world.resource::<MeshEditState>();
            if !state.active() { return Err("确认后意外退出了场景网格编辑".into()); }
            let session = world.resource::<EditorAuthoringSession>();
            if !state.input_ready()
                || !state.native_scene_base().is_some_and(|entry| entry.object.revision == session.revision
                    && session.draft.as_ref().is_some_and(|draft| draft.source_glb_edits.verify_current(&entry.edits).is_ok())
                    && world.resource::<crate::ui::scene_source_glb::SceneProjection>().ready(&entry))
            {
                return Ok(None);
            }
            if !state.selected_only(element_kind(witness.kind), witness.element) {
                return Err("同源实例同步期间丢失了当前元素选区".into());
            }
            if !single_primitive_fixture() && witness.operations.is_empty() {
                // 第一笔后直接改另一个点，不能先撤销重建实例，否则会掩盖连续编辑时的交接失效。
                witness.operations.push(json!({"kind":"vertex","element":witness.element,
                    "affected_source_vertices":witness.affected.as_ref(),"before":witness.stage_before,
                    "after":positions,"mouse_release":true,"commit_visible_frames":witness.commit_visible_frames}));
                witness.undo_len += 1;
                witness.diagnostic_wait = None;
                witness.after = positions;
                backlog_mesh_events(world);
                *step = Step::Recheck(false);
                return Ok(None);
            }
            if witness.kind == 0 && !single_primitive_fixture() && !witness.release_waited {
                return Err("未观察到第二笔手柄移动跨越资产校验".into());
            }
            // 不退出编辑模式便等待另一引用显示草稿；主场景见证节点仍须保持原样。
            if !other_matches(world, &positions, witness) { return Ok(None); }
            witness.diagnostic_wait = None;
            witness.after = positions;
            let path = feathrise_editor_core::editor_project_paths()
                .ok_or("缺少夹具资产根")?
                .asset_root()
                .join(target().1);
            if dense_mesh_only() {
                if !witness.dense.file_verified {
                    let original = witness.original.clone();
                    let check = witness.dense.file_check.get_or_insert_with(|| CheckSource::start(path, original));
                    let Some(result) = check.poll() else { return Ok(None); };
                    if !result? { return Err("场景源网格保存前不应提前写入源文件".into()); }
                    witness.dense.file_check = None;
                    witness.dense.file_verified = true;
                }
            } else if fs::read(path).map_err(|error| error.to_string())?.as_slice() != witness.original.as_slice() {
                return Err("场景源网格保存前不应提前写入源文件".into());
            }
            chord(world, window, KeyCode::KeyZ, "z", ButtonState::Pressed);
            Step::ReleaseUndo
        }
        Step::Recheck(interrupted) => {
            if instance_positions(world, target().0).as_ref() != Some(&witness.after)
                || world.resource::<EditorAuthoringSession>().undo.len() != witness.undo_len
            {
                return Err("松手后重新核对网格期间丢失了已提交画面或更改了历史".into());
            }
            let state = world.resource::<MeshEditState>();
            let entry = state.native_scene_base().ok_or("松手后退出了网格编辑")?;
            if !world.resource::<crate::ui::scene_source_glb::SceneProjection>().ready(&entry) {
                Step::Recheck(true)
            } else if !interrupted || !state.input_ready() {
                return Ok(None);
            } else {
                if !state.selected_only(MeshElementKind::Vertex, witness.element) {
                    return Err("重新核对显示网格时丢失了松手前的选点".into());
                }
                witness.diagnostic_wait = None;
                Step::Pick(0)
            }
        }
        Step::ReleaseUndo => {
            chord(world, window, KeyCode::KeyZ, "z", ButtonState::Released);
            Step::Undone
        }
        Step::Undone => {
            // 画面可能先于工作网格恢复。等待 Enter 任务完成，再发重做键，避免命中编辑器的输入占用门。
            if !world.resource::<MeshEditState>().input_ready()
                || world.resource::<EditorAuthoringSession>().undo.len() != witness.undo_len + witness.kind
                || instance_positions(world, target().0)
                    .is_none_or(|positions| positions != witness.stage_before)
                || !other_matches(world, &witness.stage_before, witness)
                || !dense_draft_matches(world, witness.dense.before.as_ref())
            {
                return Ok(None);
            }
            chord(world, window, KeyCode::KeyY, "y", ButtonState::Pressed);
            Step::ReleaseRedo
        }
        Step::ReleaseRedo => {
            chord(world, window, KeyCode::KeyY, "y", ButtonState::Released);
            Step::Redone
        }
        Step::Redone => {
            if world.resource::<EditorAuthoringSession>().undo.len() != witness.undo_len + witness.kind + 1
                || instance_positions(world, target().0)
                    .is_none_or(|positions| positions != witness.after)
                || !other_matches(world, &witness.after, witness)
                || !dense_draft_matches(world, witness.dense.after.as_ref())
            {
                return Ok(None);
            }
            witness.diagnostic_wait = None;
            witness.operations.push(if dense_mesh_only() {
                let compared = witness.dense.compared.as_ref().ok_or("大网格操作缺少完整源对照")?;
                json!({"kind":(["vertex", "edge", "face"][witness.kind]), "element":witness.element,
                    "commit_visible_frames":witness.commit_visible_frames,
                    "affected_count":witness.affected.len(), "vertices":compared.vertices, "changed":compared.changed,
                    "before_sha256":compared.before_sha256, "after_sha256":compared.after_sha256,
                    "outside_overlay_sample":witness.kind < 2, "undo_restored":true, "redo_restored":true})
            } else {
                json!({"kind":(["vertex", "edge", "face"][witness.kind]), "element":witness.element,
                    "affected_source_vertices":witness.affected.as_ref(), "before":witness.stage_before,
                    "after":witness.after, "undo_restored":true, "redo_restored":true,
                    "commit_visible_frames":witness.commit_visible_frames,
                    "release_during_recheck":witness.kind == 0 && witness.release_waited,
                    "move_after_pending_pick":witness.kind == 1 && witness.quick_edge_move})
            });
            if witness.kind < 2 && !blender_handoff_only() {
                witness.kind += 1;
                Step::Switch
            } else {
                Step::Exit
            }
        }
        Step::Exit => {
            if !world.resource::<MeshEditState>().input_ready() { return Ok(None); }
            key(world, KeyCode::Tab, Key::Tab, None)?;
            Step::Exited
        }
        Step::Exited => {
            if world.resource::<MeshEditState>().active() { return Ok(None); }
            // 已确认画面应跨退出一直保留，不能先闪回磁盘模型再异步补上草稿。
            if instance_positions(world, target().0).as_ref() != Some(&witness.after) {
                return Err("退出网格编辑后没有保留已确认的场景源几何".into());
            }
            if blender_handoff_only() {
                return Ok(Some(json!({"before":witness.before,"after":witness.after})));
            }
            request_screenshot(world, "scene-glb-mesh-exit.png")?;
            Step::ExitCapture
        }
        Step::ExitCapture => {
            if instance_positions(world, target().0).as_ref() != Some(&witness.after) {
                return Err("退出网格编辑后的场景源几何未持续保留".into());
            }
            if !screenshot_done(world)? { return Ok(None); }
            chord(world, window, KeyCode::KeyZ, "z", ButtonState::Pressed);
            Step::ReleaseExitUndo
        }
        Step::ReleaseExitUndo => {
            chord(world, window, KeyCode::KeyZ, "z", ButtonState::Released);
            Step::ExitUndone
        }
        Step::ExitUndone => {
            if world.resource::<EditorAuthoringSession>().undo.len() != witness.undo_len + witness.kind
                || instance_positions(world, target().0).as_ref() != Some(&witness.stage_before)
                || !other_matches(world, &witness.stage_before, witness)
                || !dense_draft_matches(world, witness.dense.before.as_ref())
            { return Ok(None); }
            chord(world, window, KeyCode::KeyY, "y", ButtonState::Pressed);
            Step::ReleaseExitRedo
        }
        Step::ReleaseExitRedo => {
            chord(world, window, KeyCode::KeyY, "y", ButtonState::Released);
            Step::ExitRedone
        }
        Step::ExitRedone => {
            if world.resource::<EditorAuthoringSession>().undo.len() != witness.undo_len + witness.kind + 1
                || instance_positions(world, target().0).as_ref() != Some(&witness.after)
                || !other_matches(world, &witness.after, witness)
                || !dense_draft_matches(world, witness.dense.after.as_ref())
            { return Ok(None); }
            Step::RevealOther(0)
        }
        Step::RevealOther(frame) => {
            if !main_mesh_only() && (frame > 0 || branch_collapsed(world, GROUP)?) {
                let Some(row) = folder_row(world, GROUP) else { return Ok(None); };
                let arrow = row_arrow(world, row)?;
                click_control(world, arrow, frame)?.map_or(Step::SelectOther(0), Step::RevealOther)
            } else {
                Step::SelectOther(0)
            }
        }
        Step::SelectOther(frame) => {
            let Some(row) = scene_row(world, other_instance(), false) else { return Ok(None); };
            let Some(name) = row_name(world, row) else { return Ok(None); };
            click_control(world, name, frame)?.map_or(Step::OtherSelected(0), Step::SelectOther)
        }
        Step::OtherSelected(frames) => {
            if world.resource::<crate::ui::gltf_browser::EditorGltfBrowserState>()
                .selected_placement_id.as_deref() != Some(other_instance()) { return Ok(None); }
            if frames < 30 { Step::OtherSelected(frames + 1) } else { Step::SelectOriginal(0) }
        }
        Step::SelectOriginal(frame) => {
            let Some(row) = scene_row(world, target().0, !main_mesh_only()) else { return Ok(None); };
            let Some(name) = row_name(world, row) else { return Ok(None); };
            click_control(world, name, frame)?.map_or(Step::OriginalSelected(0), Step::SelectOriginal)
        }
        Step::OriginalSelected(frames) => {
            let browser = world.resource::<crate::ui::gltf_browser::EditorGltfBrowserState>();
            if browser.selected_placement_id.as_deref() != Some(target().0)
                || (!main_mesh_only() && browser.selection.is_none()) { return Ok(None); }
            if frames < 30 { Step::OriginalSelected(frames + 1) } else { Step::Reenter }
        }
        Step::Reenter => {
            let Some((cursor, relative)) = canvas(world) else { return Ok(None); };
            if !relative.cursor_over() {
                move_cursor(world, window, cursor);
                return Ok(None);
            }
            key(world, KeyCode::Tab, Key::Tab, None)?;
            Step::Reentered
        }
        Step::Reentered => {
            let state = world.resource::<MeshEditState>();
            let owns_target = state.native_scene_base().is_some_and(|entry| matches!(entry.object.key,
                crate::ui::scene_context_menu::SceneObjectKey::Placement { id, .. } if id == target().0));
            if !state.input_ready() || !owns_target { return Ok(None); }
            if std::env::var("FEATHRISE_SCENE_TREE_STARTUP_VALIDATION").as_deref() == Ok("mesh") {
                let session = world.resource::<EditorAuthoringSession>();
                witness.before_uv = Some((session.draft.as_ref().unwrap().source_glb_edits.clone(), session.undo.len()));
                world.resource_mut::<MeshEditState>().request = Some(MeshEditAction::Surface(MeshSurfaceAction::Toggle));
                Step::OpenSurface
            } else { Step::Reexit }
        }
        // 仍在原工作台，几何尚未保存。表面操作必须经过正常命令、实例采用和撤销。
        Step::OpenSurface => {
            let state = world.resource::<MeshEditState>();
            if !state.input_ready() || !state.surface_open() { return Ok(None); }
            world.resource_mut::<MeshEditState>().request = Some(MeshEditAction::SelectAll);
            Step::Unwrap
        }
        Step::Unwrap => {
            let state = world.resource::<MeshEditState>();
            if !state.input_ready() || state.mesh_counts().is_none_or(|counts| counts[2] == 0 || state.selected_count() != counts[2]) { return Ok(None); }
            world.resource_mut::<MeshEditState>().request = Some(MeshEditAction::Surface(MeshSurfaceAction::Unwrap));
            Step::SurfaceReady
        }
        Step::SurfaceReady => {
            let state = world.resource::<MeshEditState>();
            let session = world.resource::<EditorAuthoringSession>();
            if !state.input_ready() || session.undo.len() != witness.before_uv.as_ref().unwrap().1 + 1 { return Ok(None); }
            let Some(entry) = state.native_scene_base() else { return Ok(None); };
            if entry.edits.version(target().1).is_none_or(|v| v.mounted_surface.is_none())
                || !world.resource::<crate::ui::scene_source_glb::SceneProjection>().ready(&entry) { return Ok(None); }
            let Some(source) = world.resource::<feathrise_scene_content::SceneSourcePreviews>()
                .source(&entry.object.scene_id, target().1) else { return Ok(None); };
            if world.get::<bevy::world_serialization::WorldAssetRoot>(entry.root).is_none_or(|r| r.0.id() != source.id()) {
                return Ok(None);
            }
            request_screenshot(world, "scene-glb-mesh-uv.png")?;
            Step::SurfaceCapture
        }
        Step::SurfaceCapture => {
            if !screenshot_done(world)? { return Ok(None); }
            chord(world, window, KeyCode::KeyZ, "z", ButtonState::Pressed);
            Step::SurfaceUndo
        }
        Step::SurfaceUndo => {
            chord(world, window, KeyCode::KeyZ, "z", ButtonState::Released);
            witness.diagnostic_wait = None;
            Step::SurfaceRestored
        }
        Step::SurfaceRestored => {
            let timeout = diagnostic_timeout(witness);
            let (edits, undo) = witness.before_uv.as_ref().unwrap();
            let state = world.resource::<MeshEditState>();
            let history = world.resource::<EditorAuthoringSession>().undo.len();
            let waiting = if let Some(entry) = state.native_scene_base() {
                if !state.input_ready() { Some("等待编辑输入") }
                else if history != *undo { Some("撤销栈与展开前不同") }
                else if entry.edits.verify_current(edits).is_err() { Some("场景文档版本与展开前不同") }
                else if world.resource::<feathrise_scene_content::SceneSourcePreviews>().source(&entry.object.scene_id, target().1).is_some() {
                    Some("临时表面仍被实例引用")
                } else if !world.resource::<crate::ui::scene_source_glb::SceneProjection>().ready(&entry) { Some("投影未就绪") }
                else if instance_positions(world, target().0).as_ref() != Some(&witness.after) { Some("当前实例几何未恢复") }
                else if !other_matches(world, &witness.after, witness) { Some("同源实例几何未恢复") }
                else { None }
            } else { Some("节点尚未恢复") };
            if let Some(reason) = waiting {
                if let Some(seconds) = timeout {
                    let projection = world.resource::<crate::ui::scene_source_glb::SceneProjection>().validation_status(world);
                    return Err(format!("撤销 UV 后等待 {seconds} 秒，{reason}，历史 {history}/{undo}，{}，{projection}",
                        world.resource::<SceneEditorState>().status));
                }
                return Ok(None);
            }
            if world.resource::<MeshEditState>().surface_open() {
                world.resource_mut::<MeshEditState>().request = Some(MeshEditAction::Surface(MeshSurfaceAction::Toggle));
            }
            Step::Reexit
        }
        Step::Reexit => {
            key(world, KeyCode::Tab, Key::Tab, None)?;
            Step::Reexited(0)
        }
        Step::Reexited(frames) => {
            if world.resource::<MeshEditState>().active() { return Ok(None); }
            if frames < 30 { Step::Reexited(frames + 1) }
            else if reload_fixture() { Step::ReloadStart } else { Step::Finished }
        }
        Step::ReloadStart => {
            let Some(nodes) = instance_nodes(world, &INSTANCE_IDS, target().1) else { return Ok(None); };
            if !other_matches(world, &witness.after, witness) { return Ok(None); }
            let path = feathrise_editor_core::editor_project_paths().ok_or("缺少夹具资产根")?
                .asset_root().join(target().1);
            if fs::read(path).map_err(|error| error.to_string())?.as_slice() != witness.original.as_slice() {
                return Err("源文件重载前已提前改写磁盘 GLB".into());
            }
            let session = world.resource::<EditorAuthoringSession>();
            let edits = &session.draft.as_ref().ok_or("重载验收缺少场景草稿")?.source_glb_edits;
            if edits.version(target().1).is_none() { return Err("重载前缺少已确认的未保存源草稿".into()); }
            witness.reload_nodes = nodes;
            witness.reload_draft = Some(edits.clone());
            witness.reload_saved = session.successful_save_sequence;
            // 等长历史也可能被撤销和重做替换。沿用作者修订和两侧栈的 Arc 身份。
            witness.reload_history = Some(session.domain_history_revision());
            witness.reload_undo = session.undo.len();
            witness.reload_redo = session.redo.len();
            // 通过实际 AssetServer 重载本轮私有夹具，不直接修改 Assets 或投影结果。
            world.resource::<AssetServer>().reload(target().1);
            Step::ReloadWait
        }
        Step::ReloadWait => {
            witness.reload_frames += 1;
            let problems = reload_frame_problems(world, &witness.before, &witness.after);
            if !problems.is_empty() {
                witness.reload_changed_frames += 1; // 缺图元或闪回磁盘版都不能冒充画面持续保留。
                for (kind, detail) in problems {
                    *witness.reload_mismatches.entry(kind).or_default() += 1;
                    witness.reload_examples.entry(kind).or_insert_with(||
                        format!("第 {} 帧：{detail}", witness.reload_frames));
                }
            }
            let Some(nodes) = instance_nodes(world, &INSTANCE_IDS, target().1) else { return Ok(None); };
            if nodes.iter().zip(&witness.reload_nodes).any(|(current, old)| current == old) { return Ok(None); }
            if witness.reload_changed_frames != 0 {
                return Err(format!("来源重载期间有 {} 帧未持续显示草稿；实例帧分类 {:?}；首次样本 {:?}",
                    witness.reload_changed_frames, witness.reload_mismatches, witness.reload_examples));
            }
            let Some(instances) = all_instances(world) else { return Ok(None); };
            if instances.iter().any(|(_, positions)| positions != &witness.after) { return Ok(None); }
            // recover 在外层逐帧记录追赶过程。两种重载都要等新节点交回正式图元。
            if witness.reload_nodes.iter().any(|&old| world.get_entity(old).is_ok()) { return Ok(None); }
            if !world.resource::<crate::ui::scene_source_glb::SceneProjection>()
                .validation_reload_ready(world, &nodes, target().1)
            {
                witness.reload_waiting_for_proof += 1;
                return Ok(None);
            }
            witness.reload_verified_nodes = nodes;
            let path = feathrise_editor_core::editor_project_paths().ok_or("缺少夹具资产根")?
                .asset_root().join(target().1);
            if fs::read(path).map_err(|error| error.to_string())?.as_slice() != witness.original.as_slice() {
                return Err("源文件重载提前改写了磁盘 GLB".into());
            }
            request_screenshot(world, "scene-glb-mesh-reload.png")?;
            Step::ReloadCapture
        }
        Step::ReloadCapture => {
            if !screenshot_done(world)? { return Ok(None); }
            Step::Finished
        }
        Step::Finished => {
            let Some(instances) = all_instances(world) else {
                return Ok(None);
            };
            // 所有同源节点均需显示当前草稿；主场景不同节点仍按写时复制保持独立。
            if instances.iter().any(|(id, positions)| {
                positions != if !main_mesh_only() || id == target().0 { &witness.after } else { &witness.before }
            }) {
                return Ok(None);
            }
            let deferred = world.resource::<EditorAuthoringSession>().draft.as_ref()
                .and_then(|draft| draft.source_glb_edits.version(target().1))
                .is_some_and(|version| version.has_deferred_geometry());
            if witness.check_deferred && !deferred { return Err("保存前丢失了场景 GLB 的内存网格草稿".into()); }
            return Ok(Some(json!({"startup":{"native_mesh":{
                "path":target().1,"selection_counts":witness.counts,"before":witness.before,
                "after":witness.after,"cancel_restored":true,"undo_redo_restored":true,
                "exit_preserved":true,"exit_undo_redo_restored":true,"instance_switch_preserved":true,"reentry_preserved":true,
                "surface_undo_preserved_geometry":witness.before_uv.is_some(),
                "instance_sync_in_edit":true,"source_untouched_before_save":true,"deferred_geometry":deferred,
                "rendered_instances":instances.len(),"operations":witness.operations,
                "drag":(!dense_mesh_only()).then(|| json!({"frames":DRAG_SAMPLES,
                    "samples":witness.drag.each_ref().map(|s| s.samples),"updates":witness.drag.each_ref().map(|s| s.updates),
                    "peak_motion_us":witness.drag.iter().map(|s| s.peak_motion.as_micros()).max()})),
                "dense":dense_mesh_only().then(|| json!({
                    "vertices":world.resource::<DenseSampling>().count,
                    "sample_affected":world.resource::<DenseSampling>().affected,
                    "input_frames":witness.dense.input_frames,
                })),
                "source_reload":reload_fixture().then(|| json!({"instance_nodes_replaced":true,
                    "draft_and_history_preserved":true,"source_untouched":true,
                    "frames":witness.reload_frames,"waiting_for_proof":witness.reload_waiting_for_proof,
                    "instance_ids":INSTANCE_IDS,"before_nodes":witness.reload_nodes.iter().map(|n| n.to_bits()).collect::<Vec<_>>(),
                    "verified_nodes":witness.reload_verified_nodes.iter().map(|n| n.to_bits()).collect::<Vec<_>>(),
                    "undo":witness.reload_undo,"redo":witness.reload_redo,"save_sequence":witness.reload_saved,
                    "changed_frames":witness.reload_changed_frames})),
            }}})));
        }
        Step::Switch => {
            let state = world.resource::<MeshEditState>();
            if !state.input_ready() { return Ok(None); }
            if state.kind == element_kind(witness.kind) {
                witness.diagnostic_wait = None;
                Step::Pick(0)
            } else {
                let (code, character) = if witness.kind == 1 { (KeyCode::Digit2, "2") } else { (KeyCode::Digit3, "3") };
                key(world, code, Key::Character(character.into()), None)?;
                Step::Switch // 草稿重建后才接受按键；未完成切换时继续通过同一输入入口重试。
            }
        }
    };
    Ok(None)
}

/// 只认当前可见的完整图元，允许松手后从上次有效位置继续到最终落点。
fn moved_positions(world: &mut World, witness: &Witness) -> Option<Vec<[f32; 3]>> {
    instance_positions(world, target().0)
        .filter(|positions| positions.len() == witness.stage_before.len() && positions != &witness.stage_before)
}

/// 超出 MeshAssetVersions 每帧 256 条的收口预算。只动无关资源，由真实系统判定是否失效。
fn backlog_mesh_events(world: &mut World) {
    let unrelated = world.resource_mut::<Assets<Mesh>>().add(Cuboid::default());
    for _ in 0..257 { world.write_message(AssetEvent::Modified { id: unrelated.id() }); }
}

/// 同源引用必须跟随草稿，不同源节点即使最初共享 Mesh 也不得被一起改写。
fn other_matches(world: &mut World, positions: &[[f32; 3]], witness: &Witness) -> bool {
    let expected = if main_mesh_only() { witness.before.as_slice() } else { positions };
    // 两个同源摆放都要跟上撤销和重做，避免下一次测量恰好还在异步载入另一份网格。
    instance_positions(world, other_instance()).as_deref() == Some(expected)
        && (main_mesh_only() || dense_mesh_only() || blender_handoff_only()
            || instance_positions(world, "scene-tree-group-1").as_deref() == Some(expected))
}

fn pick_target(world: &mut World, witness: &mut Witness) -> Result<Option<(usize, DVec2, Vec<usize>)>, String> {
    let (layout, node) = world.query_filtered::<(&UiGlobalTransform, &ComputedNode), With<SceneEditorViewport>>()
        .single(world).map_err(|_| "场景网格验收缺少唯一画布")?;
    let (center, size, inverse_scale) = (layout.translation, node.size(), node.inverse_scale_factor());
    let camera = scene_move_camera(world.resource::<SceneEditorState>(),
        world.resource::<SceneEditorViewportState>(), inverse_scale).ok_or("场景网格验收相机尚未就绪")?;
    let state = world.resource::<MeshEditState>();
    if witness.pick_scan.is_none() {
        // 第二图元独有点仍由公共拾取器验证；大索引及受影响源角都在后台生成。
        let range = (!single_primitive_fixture() && !super::multi_mesh_source() && witness.kind == 0).then_some(4..8);
        let unsampled = dense_mesh_only() && witness.kind < 2;
        witness.pick_scan = Some(ValidationPickScan::new(
            world.resource::<feathrise_editor_mesh_model::MeshOperations>().input.pick, state, camera, center, size, range, unsampled)
            .ok_or("场景源网格缺少可验收的原生拓扑")?);
    }
    let progress = witness.pick_scan.as_mut().expect("已启动验收目标扫描").advance(state, camera, center, size);
    match progress {
        Ok(PickProgress::Waiting) => Ok(None),
        result => {
            witness.pick_scan.take().expect("已启动验收目标扫描")
                .retire(&mut world.resource_mut::<crate::authoring::AuthoringRetirement>());
            match result? {
                PickProgress::Found { index, cursor, affected } =>
                    Ok(Some((index, (center + cursor * size).as_dvec2(), affected))),
                PickProgress::Waiting => unreachable!(),
            }
        }
    }
}

pub(super) fn chord(world: &mut World, window: Entity, code: KeyCode, character: &str, state: ButtonState) {
    if state == ButtonState::Pressed {
        key_state(world, window, KeyCode::ControlLeft, Key::Control, state);
    }
    key_state(world, window, code, Key::Character(character.into()), state);
    if state == ButtonState::Released {
        key_state(world, window, KeyCode::ControlLeft, Key::Control, state);
    }
}

pub(super) fn screenshot_done(world: &mut World) -> Result<bool, String> {
    let Some(result) = world
        .get_resource_mut::<StartupScreenshot>()
        .and_then(|mut capture| check_ready(&mut capture.0))
    else {
        return Ok(false);
    };
    result?;
    world.remove_resource::<StartupScreenshot>();
    Ok(true)
}

pub(super) fn canvas(world: &mut World) -> Option<(DVec2, RelativeCursorPosition)> {
    let (layout, cursor) = world
        .query_filtered::<(&UiGlobalTransform, &RelativeCursorPosition), With<SceneEditorViewport>>(
        )
        .single(world)
        .ok()?;
    Some((layout.translation.as_dvec2(), *cursor))
}

/// 仅显式诊断模式缩短等待；默认验收仍使用完整时限与原成功条件。
fn diagnostic_timeout(witness: &mut Witness) -> Option<u64> {
    let seconds = std::env::var("FEATHRISE_SCENE_MESH_DIAGNOSTIC_SECONDS").ok()?
        .parse::<u64>().ok().filter(|value| *value > 0)?;
    let started = *witness.diagnostic_wait.get_or_insert_with(std::time::Instant::now);
    (started.elapsed() >= std::time::Duration::from_secs(seconds)).then_some(seconds)
}

/// 失败诊断只读取真实状态和输入；手势票据被取消后仍保留上一帧的对照。
fn motion_diagnostic(world: &mut World, window: Entity, witness: &Witness) -> String {
    let state = world.resource::<MeshEditState>();
    let (active, ready, moving) = (state.active(), state.input_ready(), state.moving());
    let current = state.validation_motion_status();
    let status = world.resource::<SceneEditorState>().status.clone();
    let projection = world.get_resource::<crate::ui::scene_source_glb::SceneProjection>()
        .map_or_else(|| "无场景投影".into(), |projection| projection.validation_status(world));
    let window_state = world.get::<Window>(window).map(|window| (window.physical_cursor_position(), window.focused));
    let (start, moved_cursor) = witness.handle_drag.filter(|_| witness.kind == 0)
        .map_or((witness.cursor, witness.cursor + DRAG_OFFSET), |(_, start, end)| (start, end));
    let sampled = canvas_sampled_cursor::<SceneEditorViewport>(world, window, moved_cursor);
    let canvas = canvas(world);
    let over_ui = world.run_system_once(|input: MoveInputContext| input.pointer_over_ui()).ok();
    format!("状态 {status:?}，编辑 {active}，输入就绪 {ready}，手势 {moving}，起点 {:?}，目标 {moved_cursor:?}，窗口(光标,焦点) {window_state:?}，画布 {canvas:?}，落点已取样 {sampled}，界面遮挡 {over_ui:?}；上一帧 [{}]；当前 [{current}]；{projection}",
        start, witness.last_motion_diagnostic)
}

pub(super) fn instance_positions(world: &mut World, id: &str) -> Option<Vec<[f32; 3]>> {
    instance_positions_at(world, id, target().1)
}

/// 撤销换源后，作者预览和被遮蔽的正式根可同 ID 同路径且都处于活动批次。
/// 先核对唯一显示根，再核对来源，不能用路径过滤掩盖另一份仍在显示的模型。
pub(super) fn instance_root(world: &World, id: &str, source: &str) -> Option<Entity> {
    use crate::ui::placement_instances::{PlacementInstanceIndex, outer_activity_revision};
    let scene = feathrise_scene_content::SceneId::parse("M1-SAMPLE").ok()?;
    let index = world.resource::<PlacementInstanceIndex>();
    let mut roots = index.roots_for(&scene, id).iter().filter_map(|&root| {
        let item = world.get::<ScenePlacementInstance>(root)?;
        (item.is_active() && item.scene_id() == &scene && item.id() == id
            && outer_activity_revision(index, world, root).is_some()
            && world.get::<Visibility>(root) != Some(&Visibility::Hidden)).then_some((root, item))
    });
    let (root, item) = roots.next()?;
    (roots.next().is_none() && item.asset_path() == source).then_some(root)
}

#[test]
fn mesh_probe_requires_one_visible_root_after_source_undo() {
    use feathrise_scene_content::{SceneId, ScenePlacementRecord};
    let scene = SceneId::parse("M1-SAMPLE").unwrap();
    let mut record: ScenePlacementRecord = serde_json::from_value(json!({
        "id": MODEL, "asset_path": "scene/gate.glb",
        "translation": [0,0,0], "yaw_degrees": 0, "scale": [1,1,1],
    })).unwrap();
    let mut world = World::new();
    let mut index = crate::ui::placement_instances::PlacementInstanceIndex::default();
    let [old, preview] = [Visibility::Hidden, Visibility::Inherited].map(|visibility| {
        let root = world.spawn((ScenePlacementInstance::new(&scene, &record), visibility)).id();
        index.add_root(root, &scene, MODEL, &record.asset_path);
        root
    });
    world.insert_resource(index);
    assert_eq!(instance_root(&world, MODEL, &record.asset_path), Some(preview));
    assert_eq!(instance_root(&world, MODEL, "scene/copy.glb"), None);
    world.entity_mut(old).insert(Visibility::Inherited);
    assert_eq!(instance_root(&world, MODEL, &record.asset_path), None);
    record.asset_path = "scene/copy.glb".into();
    world.entity_mut(old).insert(ScenePlacementInstance::new(&scene, &record));
    assert_eq!(instance_root(&world, MODEL, "scene/gate.glb"), None);
}

pub(super) fn instance_positions_at(world: &mut World, id: &str, source: &str) -> Option<Vec<[f32; 3]>> {
    let root = instance_root(world, id, source)?;
    let node = if main_mesh_only() {
        root // 主场景原生节点由直接图元的活动摆放根承载。
    } else if source != target().1 {
        root // Blender 重新导出后节点顺序可变。此夹具仍须只有一个可见图元。
    } else {
        world.query::<&Children>().query(world).iter_descendants(root)
            .find(|&entity| world.get::<EmbeddedNodeIndex>(entity).is_some_and(|node| node.0 == super::probe_mesh_node()))?
    };
    visible_positions(world, node)
}

/// 从真实可见图元按来源索引读取，禁止用手势数据或控制点代替已提交的 Mesh3d 画面。
pub(super) fn visible_positions(world: &World, node: Entity) -> Option<Vec<[f32; 3]>> {
    let sampling = world.get_resource::<DenseSampling>();
    let mut pending = vec![node];
    let mut result = BTreeMap::new();
    while let Some(entity) = pending.pop() {
        if let Some(children) = world.get::<Children>(entity) {
            pending.extend(children.iter());
        }
        if !world
            .get::<InheritedVisibility>(entity)
            .is_some_and(|visible| visible.get())
        {
            continue;
        }
        let Some(mesh) = world
            .get::<Mesh3d>(entity)
            .and_then(|handle| world.resource::<Assets<Mesh>>().get(&handle.0))
        else {
            continue;
        };
        let bevy::mesh::VertexAttributeValues::Float32x3(positions) =
            mesh.attribute(Mesh::ATTRIBUTE_POSITION)?
        else {
            return None;
        };
        // 候选实体沿用原图元身份；排序后与工作台拼接的源顶点顺序一致。
        let primitive = world.get::<EmbeddedPrimitive>(entity)
            .or_else(|| world.get::<CandidateSource>(entity)
                .and_then(|source| world.get::<EmbeddedPrimitive>(source.original)))
            .map(|marker| marker.index)
            .or_else(|| main_mesh_only().then_some(0))?;
        let positions = if let Some(sampling) = sampling {
            let sample = FrameSample::capture(positions, &sampling.affected).ok()?;
            if sample.count() != sampling.count { return None; }
            sample.positions().collect()
        } else { positions.clone() };
        if result.insert(primitive, positions).is_some() {
            return None;
        }
    }
    // 外部多图元夹具的完整图元数及每个源顶点由宿主读原始 GLB 独立核对。
    let complete = if super::multi_mesh_source() { result.len() >= 2 }
        else { result.len() == if single_primitive_fixture() { 1 } else { 2 } };
    (complete && result.keys().copied().eq(0..result.len()))
        .then(|| result.into_values().flatten().collect())
}

/// 只为热重载专项取证：成功条件仍由同一套实例网格读取结果决定。
fn reload_frame_problems(
    world: &mut World,
    before: &[[f32; 3]],
    after: &[[f32; 3]],
) -> Vec<(&'static str, String)> {
    let ids: &[&str] = if main_mesh_only() { &[MAIN_MODEL] } else { &[MODEL, "scene-tree-group-0", "scene-tree-group-1"] };
    ids.iter().filter_map(|&id| {
        match instance_positions(world, id) {
            Some(positions) if positions.as_slice() == after => None,
            Some(positions) => {
                let kind = if positions.as_slice() == before { "磁盘原版" } else { "其他网格" };
                let first = positions.iter().zip(after).position(|(actual, expected)| actual != expected);
                Some((kind, format!("实例 {id}：顶点数 {}，首个不同顶点 {:?}", positions.len(), first)))
            }
            None => Some(reload_missing_surface(world, id)),
        }
    }).collect()
}

/// 记录源和候选的实体、句柄及继承显隐，以区分缺树、缺资产和重复绘制。
fn reload_missing_surface(world: &mut World, id: &str) -> (&'static str, String) {
    let roots: Vec<_> = world.query::<(Entity, &ScenePlacementInstance)>().iter(world)
        .filter(|(_, instance)| instance.scene_id().as_str() == "M1-SAMPLE" && instance.id() == id)
        .map(|(entity, instance)| (entity, instance.asset_path().to_owned(), instance.is_active()))
        .collect();
    let Some(root) = instance_root(world, id, target().1) else {
        return ("缺唯一显示根", format!("实例 {id}：同名根 {roots:?}"));
    };
    let node = if main_mesh_only() { Some(root) } else {
        world.query::<&Children>().query(world).iter_descendants(root)
            .find(|&entity| world.get::<EmbeddedNodeIndex>(entity).is_some_and(|node| node.0 == super::probe_mesh_node()))
    };
    let Some(node) = node else {
        return ("缺源节点", format!("实例 {id}：活动根 {root:?}"));
    };
    let descendants: Vec<_> = world.query::<&Children>().query(world).iter_descendants(node).collect();
    let mut meshes = Vec::new();
    let mut shown = 0;
    let mut unavailable = false;
    let mut duplicate = false;
    let mut seen = BTreeMap::new();
    for entity in std::iter::once(node).chain(descendants) {
        let Some(mesh) = world.get::<Mesh3d>(entity) else { continue; };
        let visible = world.get::<InheritedVisibility>(entity).is_some_and(|value| value.get());
        let available = world.resource::<Assets<Mesh>>().get(&mesh.0).is_some();
        let source = world.get::<CandidateSource>(entity).map(|value| value.original);
        let primitive = world.get::<EmbeddedPrimitive>(entity)
            .or_else(|| source.and_then(|original| world.get::<EmbeddedPrimitive>(original)))
            .map(|marker| marker.index)
            .or_else(|| main_mesh_only().then_some(0));
        if visible {
            shown += 1;
            unavailable |= !available;
            if let Some(index) = primitive { duplicate |= seen.insert(index, entity).is_some(); }
        }
        meshes.push((entity, mesh.0.id(), visible, available, primitive, source));
    }
    let kind = if shown == 0 { "缺可见图元" } else if unavailable { "图元资产未就绪" }
        else if duplicate { "图元重复" } else { "图元身份或顶点数据异常" };
    (kind, format!("实例 {id}：根 {root:?}，节点 {node:?}，(实体,网格,可见,资产存在,图元,候选来源) {meshes:?}"))
}

/// 核对重载前后的原始节点，三门和同源压力验收共用同一组实例身份检查。
pub(super) fn instance_nodes(world: &mut World, ids: &[impl AsRef<str>], source: &str) -> Option<Vec<Entity>> {
    let mut children = world.query::<&Children>();
    ids.iter().map(|id| {
        let root = instance_root(world, id.as_ref(), source)?;
        children.query(world).iter_descendants(root)
            .find(|&node| world.get::<EmbeddedNodeIndex>(node).is_some_and(|index| index.0 == super::probe_mesh_node()))
    }).collect()
}

const INSTANCE_IDS: [&str; 3] = [MODEL, "scene-tree-group-0", "scene-tree-group-1"];

fn all_instances(world: &mut World) -> Option<Vec<(String, Vec<[f32; 3]>)>> {
    let ids: &[&str] = if main_mesh_only() { &[MAIN_MODEL] } else { &INSTANCE_IDS };
    ids.iter().copied()
        .map(|id| Some((id.to_owned(), instance_positions(world, id)?)))
        .collect()
}

pub(super) fn reopened(world: &mut World) -> Option<Value> {
    prepare_dense_sampling(world).ok()?;
    let instances = all_instances(world)?;
    let positions = &instances.first()?.1;
    instances.iter().all(|(_, value)| value == positions).then(
        || json!({"path":target().1,"positions":positions,"rendered_instances":instances.len()}),
    )
}
