//! 在本轮独占工程验证已绘制作者层换预设，交互及保存使用真实控件。

use std::{path::PathBuf, time::{Duration, Instant}};

use bevy::{app::AppExit, ecs::system::RunSystemOnce, prelude::*, window::PrimaryWindow};
use feathrise_environment::vegetation::blade::{GpuBladeClipmapHeight, GpuBladeGpuReadbackStats, GpuBladePatch, GpuBladeRenderStats};
use feathrise_scene::DynamicBladeDraft;
use feathrise_scene_content::{TerrainId, VegetationPresetRegistry};
use serde_json::json;

use crate::{
    authoring::{EditorAuthoringSession, WaterFileHandoff, terrain_documents::{self, TerrainDocumentTask}},
    components::{SceneEditorActionButton, SceneEditorVegetationStatusText},
    resources::{SceneEditorState, SceneEditorViewportState},
    standalone::{author_workflow_validation::blade_output_ready, preview_ready_for, request_open_scene},
    types::EditorAction,
    ui::{
        file_manager_validation::{click, fixture_focus, visible},
        scene_context_menu::{SceneObjectKey, SceneObjectTarget},
        scene_layers::{self, LayerSelectionContext},
        scene_motion::validation::{request_screenshot, screenshot_result},
        terrain_objects::TerrainObjectsEditorState,
        vegetation_preset_editor::{PresetEditorAction, PresetEditorButton},
    },
    viewport::LayerCandidateState,
};

#[path = "validation_usage.rs"]
mod usage;

pub const LAYER_PRESET_CHANGE_VALIDATION: &str = "FEATHRISE_VEGETATION_LAYER_PRESET_VALIDATION";
pub use usage::EMPTY_SCENE;
const ORDINARY: &str = "hn01_ordinary_grass";
const AUTUMN: &str = "validation-autumn-grass";
const TARGET: &str = "layer-west";
const NEIGHBOR: &str = "layer-east";
const SCENE: &str = "M1-SAMPLE";

#[derive(Debug, Clone, Copy)]
enum Step {
    Open, Focus, Select, Begin, Choose, PickerImage, Apply, CaptureApplied, AppliedImage,
    Undo, Redo, Save, WaitPreview, FinalImage, FailureImage,
    Usage(usage::Step),
}

#[derive(Resource)]
struct Run {
    output: PathBuf,
    reopen: bool,
    batch: bool,
    started: Instant,
    terrain: TerrainId,
    step: Step,
    pending: Option<(Entity, bool)>,
    undo_before: usize,
    save_before: u64,
    preview_sample_baseline: u64,
    failure: String,
    usages: serde_json::Map<String, serde_json::Value>,
}

pub fn install(app: &mut App, output: PathBuf, reopen: bool, batch: bool) {
    app.insert_resource(Run { output, reopen, batch, started: Instant::now(), terrain: TerrainId::parse("starter-ground").unwrap(),
        step: Step::Open, pending: None, undo_before: 0, save_before: 0, preview_sample_baseline: 0,
        failure: String::new(), usages: Default::default() }).add_systems(Last, drive);
}

fn drive(world: &mut World) {
    world.resource_scope(|world, mut run: Mut<Run>| {
        fixture_focus(world);
        let Ok(window) = world.query_filtered::<Entity, With<PrimaryWindow>>().single(world) else { return; };
        let result = if run.started.elapsed() > Duration::from_secs(110) {
            Err(format!("等待 {:?} 超时：{}", run.step, world.resource::<SceneEditorState>().status))
        } else {
            advance(world, &mut run, window)
        };
        let report = match result {
            Ok(false) => return,
            Ok(true) => json!({"passed":true, "reopen":run.reopen, "batch":run.batch, "pid":std::process::id(),
                "window":world.get::<Window>(window).map(|window| &window.title),
                "save_sequence":world.resource::<EditorAuthoringSession>().successful_save_sequence,
                "original_blade_windows_bound":!run.batch, "autumn_blade_windows_bound":true,
                "usage_locations":run.usages,
                "gpu":gpu_diagnostic(world)}),
            Err(error) if !matches!(run.step, Step::FailureImage) => {
                run.failure = error;
                run.started = Instant::now();
                run.step = Step::FailureImage;
                request_screenshot(world, run.output.join("failure.png"));
                return;
            }
            Err(_) => json!({"passed":false, "reopen":run.reopen, "error":run.failure, "gpu":gpu_diagnostic(world)}),
        };
        let written = std::fs::write(run.output.join("layer-preset.json"), report.to_string()).is_ok();
        world.write_message(if report["passed"] == true && written { AppExit::Success } else { AppExit::error() });
    });
}

fn advance(world: &mut World, run: &mut Run, window: Entity) -> Result<bool, String> {
    if !matches!(run.step, Step::Open | Step::Focus | Step::Select | Step::FailureImage)
        && world.resource::<SceneEditorState>().selected_scene_id.as_ref().is_some_and(|id| id.as_str() == SCENE)
        && let Some(mut view) = world.get_resource_mut::<SceneEditorViewportState>()
    {
        // 初次自动取景可晚于画布采用。固定夹具取景持续到截图，仍由正式相机同步应用。
        let center = Vec3::new(0.0, 0.5, 6.0);
        if (view.center, view.extent, view.yaw, view.pitch) != (center, 6.0, 0.0, 0.48) {
            view.center = center;
            view.extent = 6.0;
            view.yaw = 0.0;
            view.pitch = 0.48;
        }
    }
    match run.step {
        Step::Usage(step) => usage::advance(world, run, window, step)?,
        Step::Open => {
            let editor = world.resource::<SceneEditorState>();
            if !editor.open { return Ok(false); }
            if preview_ready_for(world, SCENE) {
                run.step = Step::Focus;
            } else if editor.pending_scene_transition.is_none() && editor.selected_scene_id.is_none() {
                // 验收启动的是空工作台，通过原导航打开夹具场景并等待正式预览。
                let _ = request_open_scene(world, SCENE);
            }
        }
        Step::Focus => {
            if !world.resource::<SceneEditorState>().open || world.resource::<EditorAuthoringSession>().draft.is_none() {
                return Ok(false);
            }
            let terrain = run.terrain.clone();
            world.run_system_once(move |mut editor: ResMut<SceneEditorState>, session: Res<EditorAuthoringSession>,
                mut task: ResMut<TerrainDocumentTask>, mut selection: ResMut<TerrainObjectsEditorState>| {
                let draft = session.draft.as_ref().unwrap();
                let accepted = terrain_documents::request_focus(&mut task, &mut selection, draft, &terrain);
                if accepted { editor.terrain_canvas_target = Some(terrain.clone()); }
                accepted
            }).map_err(|error| error.to_string())?.then_some(()).ok_or("无法打开验收地形的真实画布")?;
            run.step = Step::Select;
        }
        Step::Select => {
            let session = world.resource::<EditorAuthoringSession>();
            if !terrain_documents::canvas_writable(session, world.resource::<SceneEditorState>()) { return Ok(false); }
            run.undo_before = session.undo.len();
            run.save_before = session.successful_save_sequence;
            if run.reopen || run.batch { select_layer(world, &run.terrain)?; }
            if run.reopen {
                run.step = Step::Begin;
            } else {
                run.step = Step::Usage(usage::Step::Tool(usage::Phase::Before));
            }
        }
        Step::Begin => {
            if !bindings_ready(world, run, run.reopen)? || !gpu_preview_ready(world, run, run.reopen)
                || !property_shows(world, if run.reopen { "秋草" } else { "普通草" }) {
                return Ok(false);
            }
            if run.reopen {
                run.preview_sample_baseline = world.resource::<GpuBladeGpuReadbackStats>().sample_sequence;
                run.step = Step::WaitPreview;
            } else if press(world, run, window, EditorAction::VegetationBeginPresetChange) {
                run.step = Step::Choose;
            }
        }
        Step::Choose => {
            let Some(index) = world.resource::<VegetationPresetRegistry>().presets().iter().position(|preset| preset.id == AUTUMN) else {
                return Err("验收目录缺少秋草预设".into());
            };
            let button = visible(world, |button: &PresetEditorButton| button.0 == PresetEditorAction::SelectCatalogPreset(index));
            if click(world, &mut run.pending, window, button) { run.step = Step::PickerImage; }
        }
        Step::PickerImage => {
            let editor = world.resource::<SceneEditorState>();
            let registry = world.resource::<VegetationPresetRegistry>();
            if editor.vegetation_preset_change.as_ref().and_then(|request| request.candidate(Some(registry))).is_none() { return Ok(false); }
            if editor.selected_vegetation_layer != 0 || world.resource::<EditorAuthoringSession>().undo.len() != run.undo_before
                || !bindings_ready(world, run, false)? {
                return Err("仅选择候选时改变了图层或历史".into());
            }
            if !gpu_preview_ready(world, run, false) { return Ok(false); }
            request_screenshot(world, run.output.join("picker.png"));
            run.step = Step::Apply;
        }
        Step::Apply => {
            if let Some(result) = screenshot_result(world) { result?; }
            if run.output.join("picker.png").is_file()
                && press(world, run, window, EditorAction::VegetationConfirmPresetChange) { run.step = Step::CaptureApplied; }
        }
        Step::CaptureApplied => {
            if bindings_ready(world, run, true)? && gpu_preview_ready(world, run, true)
                && (run.batch || property_shows(world, "秋草")) && world.resource::<SceneEditorState>().dirty
                && world.resource::<EditorAuthoringSession>().undo.len() == run.undo_before + 1
            {
                // 在撤销和保存前记录实时画面，防止把磁盘重载带来的变化当成实时采用。
                request_screenshot(world, run.output.join("applied.png"));
                run.step = Step::AppliedImage;
            }
        }
        Step::AppliedImage => if let Some(result) = screenshot_result(world) {
            result?;
            run.step = Step::Usage(usage::Step::Tool(usage::Phase::Ordinary));
        },
        Step::Undo => {
            if press(world, run, window, EditorAction::Undo) {
                run.step = Step::Usage(usage::Step::Tool(usage::Phase::Undone));
            }
        }
        Step::Redo => {
            if bindings_ready(world, run, false)? && gpu_preview_ready(world, run, false) && property_shows(world, "普通草")
                && world.resource::<EditorAuthoringSession>().undo.len() == run.undo_before
                && press(world, run, window, EditorAction::Redo) { run.step = Step::Save; }
        }
        Step::Save => {
            let session = world.resource::<EditorAuthoringSession>();
            if session.successful_save_sequence > run.save_before {
                let editor = world.resource::<SceneEditorState>();
                let Some(scene_id) = editor.selected_scene_id.as_ref() else { return Ok(false); };
                if let Some(handoff) = world.get_resource::<WaterFileHandoff>() {
                    if let Some(reason) = handoff.unresolved_reason_for(scene_id) {
                        return Err(format!("原保存正式交接失败：{reason}"));
                    }
                    if handoff.pending_for(scene_id, session.water_revision, session.terrain_revision) {
                        return Ok(false);
                    }
                }
                if !editor.dirty && !editor.save_requested && !session.saving && !session.has_scene_data_changes() {
                    // 正式水域和摆放交接释放旧预览后，仍需等待新的草窗读回来证明画面。
                    run.preview_sample_baseline = world.resource::<GpuBladeGpuReadbackStats>().sample_sequence;
                    run.step = Step::WaitPreview;
                }
            } else if !session.saving && bindings_ready(world, run, true)?
                && gpu_preview_ready(world, run, true) && property_shows(world, "秋草")
            {
                // 保存后的场景重载可以重建历史基线。只在发出保存前证明重做归还了这条记录。
                if world.resource::<EditorAuthoringSession>().undo.len() != run.undo_before + 1 {
                    return Err("重做没有恢复唯一一条更换记录".into());
                }
                press(world, run, window, EditorAction::Save);
            }
        }
        Step::WaitPreview => {
            if world.resource::<GpuBladeGpuReadbackStats>().sample_sequence > run.preview_sample_baseline
                && bindings_ready(world, run, true)? && gpu_preview_ready(world, run, true) && property_shows(world, "秋草")
            {
                let name = if run.reopen { "reopen.png" } else { "swapped.png" };
                request_screenshot(world, run.output.join(name));
                run.step = Step::FinalImage;
            }
        }
        Step::FinalImage => if let Some(result) = screenshot_result(world) {
            result?;
            if gpu_preview_ready(world, run, true) { return Ok(true); }
            run.step = Step::WaitPreview;
        },
        Step::FailureImage => {
            if screenshot_result(world).is_some() || run.started.elapsed() > Duration::from_secs(3) {
                return Err(run.failure.clone());
            }
        }
    }
    Ok(false)
}

/// 本夹具只含这两块草地。对照当前密度修订和两套草窗，避免上一帧的读回替新预设记账。
fn gpu_preview_ready(world: &World, run: &Run, replaced: bool) -> bool {
    let Some(draft) = world.resource::<EditorAuthoringSession>().draft.as_ref() else { return false; };
    let gpu = world.resource::<GpuBladeGpuReadbackStats>();
    let revision = world.resource::<DynamicBladeDraft>().revision_for_scene(&draft.scene_id);
    let profiles = if replaced && !run.batch { 2 } else { 1 };
    // 应用后普通草仍保留正式输出。批量把它的密度清零，草窗可读回但生成零实例。
    let windows = if replaced { 8 } else { 4 };
    gpu.source_revision > 0 && revision == Some(gpu.source_revision)
        && gpu.sampled_windows as usize == windows && gpu.sampled_output_valid_mask == (1 << windows) - 1
        && gpu.by_profile.iter().filter(|profile| profile.rendered_instances > 0).count() == profiles
        && world.resource::<GpuBladeRenderStats>().drawn_draws > 0
}

/// 同时记录实际视图、渲染准备和 GPU 存活数，区分未绘制与纯像素取景问题。
fn gpu_diagnostic(world: &mut World) -> serde_json::Value {
    let camera = world.get_resource::<SceneEditorViewportState>()
        .and_then(|view| world.get::<Transform>(view.camera)).map(|pose| pose.translation.to_array());
    let render = world.get_resource::<GpuBladeRenderStats>().copied();
    let gpu = world.get_resource::<GpuBladeGpuReadbackStats>().copied().filter(|stats| stats.sample_sequence > 0);
    let windows = world.query::<(&GpuBladeClipmapHeight, &GpuBladePatch, Option<&ViewVisibility>)>()
        .iter(world).map(|(height, patch, visibility)| json!({"height_ready":height.ready, "height_revision":height.revision,
            "visible":visibility.is_some_and(|value| value.get()), "origin":patch.origin().to_array(),
            "focus":patch.focus().to_array(), "lod":patch.lod_level()})).collect::<Vec<_>>();
    json!({"camera":camera, "windows":windows, "render":render.map(|stats| format!("{stats:?}")),
        "sample":gpu.map(|stats| json!({"sequence":stats.sample_sequence, "source_revision":stats.source_revision,
            "windows":stats.sampled_windows, "valid":stats.sampled_output_valid_mask, "candidates":stats.candidate_count,
            "distance_survivors":stats.distance_survivors, "density_survivors":stats.density_survivors,
            "surface_survivors":stats.surface_survivors, "instances":stats.rendered_instances,
            "instances_by_profile":stats.by_profile.map(|profile| profile.rendered_instances)}))})
}

fn press(world: &mut World, run: &mut Run, window: Entity, action: EditorAction) -> bool {
    let button = visible(world, |button: &SceneEditorActionButton| button.0 == action);
    click(world, &mut run.pending, window, button)
}

fn property_shows(world: &mut World, label: &str) -> bool {
    let Some(entity) = visible(world, |_: &SceneEditorVegetationStatusText| true) else { return false; };
    world.get::<Text>(entity).is_some_and(|text| text.lines().any(|line| line.strip_prefix("当前预设：") == Some(label)))
}

/// 复用场景树的真实作者选择桥，侧栏可见性仍由生产检查器决定。
fn select_layer(world: &mut World, terrain: &TerrainId) -> Result<(), String> {
    let terrain = terrain.clone();
    let accepted = world.run_system_once(move |mut editor: ResMut<SceneEditorState>, mut session: ResMut<EditorAuthoringSession>,
        mut terrains: ResMut<TerrainObjectsEditorState>, mut candidates: ResMut<LayerCandidateState>, mut context: LayerSelectionContext| {
        let draft = session.draft.as_ref().unwrap();
        let target = SceneObjectTarget { scene_id: draft.scene_id.clone(), revision: session.revision,
            key: SceneObjectKey::Vegetation { index: 0, id: TARGET.into(), output: false, terrain: Some(terrain.clone()), cold: None },
            name: "西侧草地".into(), hidden: false, locked: false, copyable: false };
        let selected = scene_layers::select(&target, &mut editor, &mut session, Some(&mut terrains), Some(&mut candidates), None, &mut context);
        if selected { context.finish_selection(&target.key); }
        selected
    }).map_err(|error| error.to_string())?;
    accepted.then_some(()).ok_or_else(|| "验收作者层未被正式选择".into())
}

fn bindings_ready(world: &mut World, run: &Run, replaced: bool) -> Result<bool, String> {
    let session = world.resource::<EditorAuthoringSession>();
    let draft = session.draft.as_ref().ok_or("验收场景已卸载")?;
    let vegetation = draft.vegetation.as_ref().ok_or("验收植被画布已卸载")?;
    let layers = &vegetation.authoring.as_ref().ok_or("缺少验收植被作者层")?.layers;
    let [target, neighbor] = layers.as_slice() else { return Err("应保留两张原作者层".into()); };
    if target.id != TARGET || neighbor.id != NEIGHBOR { return Err("原作者层身份已变化".into()); }
    let profile = |id: &str| vegetation.layers.iter().find(|layer| layer.id == id).and_then(|layer| layer.runtime_profile.as_deref());
    if target.group_id != "base" || neighbor.group_id != if run.batch { "east-bank" } else { "base" } {
        return Err("原作者层的分组已变化".into());
    }
    if profile(&neighbor.output_layer_id) != Some(if replaced && run.batch { AUTUMN } else { ORDINARY }) {
        return Ok(false);
    }
    if profile(&target.output_layer_id) != Some(if replaced { AUTUMN } else { ORDINARY }) { return Ok(false); }
    let first = target.output_layer_id.clone();
    let second = neighbor.output_layer_id.clone();
    Ok(blade_output_ready(world, &run.terrain, &first)
        && (first == second || blade_output_ready(world, &run.terrain, &second)))
}
