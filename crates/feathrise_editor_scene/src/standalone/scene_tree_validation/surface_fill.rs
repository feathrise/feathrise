//! 从真实作者行打开植被预设子菜单，验收取消、选择、公共历史、保存和重开。

use crate::ui::scene_context_menu::SceneObjectAccess;
use super::{PRIVATE_TERRAIN, key, open_scene_tree, reveal_tree_entity, right_click_tree, ui_visible};
use crate::{
    authoring::{EditorAuthoringSession, EditorCommand, WaterFileHandoff, terrain_documents::TerrainDocumentTask},
    components::SceneEditorActionButton,
    resources::{SceneEditorState, SceneEditorViewportState},
    standalone::{author_workflow_validation::blade_output_ready, preview_ready_for, request_open_scene},
    types::EditorAction,
    ui::{
        file_manager_validation::{click, fixture_focus, visible},
        scene_context_menu::{SceneContextMenuState, SceneMenuAction, SceneObjectKey, SceneObjectRow,
            visible_action_for_validation, visible_fill_preset_for_validation},
        scene_motion::validation::{request_screenshot, screenshot_result},
    },
};
use bevy::{app::AppExit, input::keyboard::Key, prelude::*, window::PrimaryWindow};
use feathrise_environment::vegetation::blade::GpuBladeGpuReadbackStats;
use feathrise_scene_content::TerrainId;
use serde_json::{Value, json};
use std::{fs, path::PathBuf, time::{Duration, Instant}};

const SCENE: &str = "M1-SAMPLE";
const SOURCE: &str = "fill-bank";
const FIRST_PRESET: &str = "hn01_ordinary_grass";
const SELECTED_PRESET: &str = "validation-autumn-grass";
const RECEIPT: &str = "material-fill-preset.json";

#[derive(Clone, Copy, Debug)]
enum Step { Open, Tree, Right(u8), Menu, Submenu, Cancel, Canceled, Choose, Undo, Redo, Save, Saved, Render, Screenshot, Failure }

#[derive(Resource)]
struct Run {
    output: PathBuf,
    reopen: bool,
    expected: Result<Vec<u8>, String>,
    started: Instant,
    step: Step,
    held: Option<(Entity, bool)>,
    revision_before: u64,
    undo_before: usize,
    redo_before: usize,
    save_before: u64,
    canceled: bool,
    cold_row: bool,
    author_id: String,
    output_id: String,
    sample: u64,
    failure: String,
}

pub fn install(app: &mut App, output: PathBuf, reopen: bool) {
    let expected = fs::read(output.with_file_name("expected-surface-fill.r8")).map_err(|e| e.to_string());
    app.insert_resource(Run {
        output, reopen, expected, started: Instant::now(), step: Step::Open, held: None,
        revision_before: 0, undo_before: 0, redo_before: 0, save_before: 0, canceled: false,
        cold_row: false, author_id: String::new(),
        output_id: String::new(), sample: 0, failure: String::new(),
    }).add_systems(Last, drive);
}

fn drive(world: &mut World) {
    world.resource_scope(|world, mut run: Mut<Run>| {
        fixture_focus(world);
        let Ok(window) = world.query_filtered::<Entity, With<PrimaryWindow>>().single(world) else { return; };
        let result = if run.started.elapsed() > Duration::from_secs(105) {
            Err(format!("等待 {:?} 超时：{}", run.step, world.resource::<SceneEditorState>().status))
        } else {
            advance(world, &mut run, window)
        };
        let report = match result {
            Ok(false) => return,
            Ok(true) => json!({"passed":true,"reopen":run.reopen,"author_id":run.author_id,
                "cold_source_row":run.cold_row,"pid":std::process::id(),
                "submenu_cancel_preserved_history":run.canceled,"preset_id":SELECTED_PRESET,
                "window":world.get::<Window>(window).map(|window| &window.title),
                "save_sequence":world.resource::<EditorAuthoringSession>().successful_save_sequence}),
            Err(error) if !matches!(run.step, Step::Failure) => {
                run.failure = error;
                run.step = Step::Failure;
                run.started = Instant::now();
                request_screenshot(world, run.output.join("failure.png"));
                return;
            }
            Err(_) => json!({"passed":false,"reopen":run.reopen,"error":run.failure}),
        };
        let written = fs::write(run.output.join(RECEIPT), report.to_string()).is_ok();
        world.write_message(if report["passed"] == true && written { AppExit::Success } else { AppExit::error() });
    });
}

fn advance(world: &mut World, run: &mut Run, window: Entity) -> Result<bool, String> {
    match run.step {
        Step::Open => {
            run.expected.as_ref().map_err(|error| format!("缺少期望作者 R8：{error}"))?;
            if preview_ready_for(world, SCENE) {
                frame_scene(world);
                run.step = Step::Tree;
            } else {
                let editor = world.resource::<SceneEditorState>();
                if editor.open && editor.selected_scene_id.is_none() && editor.pending_scene_transition.is_none() {
                    let _ = request_open_scene(world, SCENE);
                }
            }
        }
        Step::Tree => {
            if !open_scene_tree(world)? { return Ok(false); }
            let session = world.resource::<EditorAuthoringSession>();
            run.revision_before = session.revision;
            run.undo_before = session.undo.len();
            run.redo_before = session.redo.len();
            run.save_before = session.successful_save_sequence;
            // 重开走原树直选，读回刚保存的网格。首次建层必须直接从右键菜单发起。
            run.step = Step::Right(0);
        }
        Step::Right(frame) => {
            let (row, cold) = match source_row(world) { Some(row) => row, None => return Ok(false) };
            if reveal_tree_entity(world, row).is_none() { return Ok(false); }
            if run.reopen {
                if click(world, &mut run.held, window, Some(row)) { run.step = Step::Saved; }
            } else if let Some(next) = right_click_tree(world, Some(row), row, frame)? {
                run.cold_row = cold;
                run.step = Step::Right(next);
            } else {
                if !run.canceled { request_screenshot(world, run.output.join("menu.png")); }
                run.step = Step::Menu;
            }
        }
        Step::Menu => {
            check_pristine(world, run)?;
            if visible_fill_preset_for_validation(world, FIRST_PRESET).is_some() {
                return Err("植被预设子菜单在点击前已经展开".into());
            }
            if let Some(result) = screenshot_result(world) { result?; }
            let button = visible_action_for_validation(world, SceneMenuAction::FillVegetation);
            if run.output.join("menu.png").is_file() && click(world, &mut run.held, window, button) {
                run.step = Step::Submenu;
            }
        }
        Step::Submenu => {
            check_pristine(world, run)?;
            if visible_fill_preset_for_validation(world, FIRST_PRESET).is_none()
                || visible_fill_preset_for_validation(world, SELECTED_PRESET).is_none() { return Ok(false); }
            if run.canceled {
                run.step = Step::Choose;
            } else {
                request_screenshot(world, run.output.join("preset-submenu.png"));
                run.step = Step::Cancel;
            }
        }
        Step::Cancel => {
            check_pristine(world, run)?;
            let Some(result) = screenshot_result(world) else { return Ok(false); };
            result?;
            key(world, KeyCode::Escape, Key::Escape, None)?;
            run.step = Step::Canceled;
        }
        Step::Canceled => {
            check_pristine(world, run)?;
            if world.resource::<SceneContextMenuState>().has_pending_interaction() { return Ok(false); }
            run.canceled = true;
            run.step = Step::Right(0);
        }
        Step::Choose => {
            check_pristine(world, run)?;
            let preset = visible_fill_preset_for_validation(world, SELECTED_PRESET);
            if click(world, &mut run.held, window, preset) {
                run.step = Step::Undo;
            }
        }
        Step::Undo => {
            if world.resource::<EditorAuthoringSession>().undo.len() != run.undo_before + 1 { return Ok(false); }
            if run.author_id.is_empty() {
                check_canvas(world, run)?;
                let session = world.resource::<EditorAuthoringSession>();
                if !matches!(session.undo.last().map(EditorCommand::unscoped), Some(EditorCommand::VegetationAuthoringChanged(_))) {
                    return Err("右键新建没有进入公共植被图层历史".into());
                }
            }
            if !has_author_row(world, &run.author_id) { return Ok(false); }
            if editor_button(world, run, window, EditorAction::Undo) { run.step = Step::Redo; }
        }
        Step::Redo => {
            let session = world.resource::<EditorAuthoringSession>();
            if session.undo.len() != run.undo_before || session.redo.len() != 1 { return Ok(false); }
            let draft = session.draft.as_ref().ok_or("撤销后缺少草稿")?;
            let vegetation = draft.vegetation.as_ref().ok_or("撤销后缺少植被画布")?;
            if !vegetation.layers.is_empty() || !draft.vegetation_author_densities.is_empty()
                || vegetation.authoring.as_ref().is_none_or(|authoring| !authoring.layers.is_empty())
            {
                return Err("一次撤销后仍残留新建的植被画布或输出".into());
            }
            if editor_button(world, run, window, EditorAction::Redo) { run.step = Step::Save; }
        }
        Step::Save => {
            if world.resource::<EditorAuthoringSession>().undo.len() != run.undo_before + 1 { return Ok(false); }
            check_canvas(world, run)?;
            // 先验证重做后的正式草窗，再触发公共保存。
            if run.held.is_none() && !blade_output_ready(world, &TerrainId::parse(PRIVATE_TERRAIN)?, &run.output_id) {
                return Ok(false);
            }
            if editor_button(world, run, window, EditorAction::Save) { run.step = Step::Saved; }
        }
        Step::Saved => {
            let session = world.resource::<EditorAuthoringSession>();
            let editor = world.resource::<SceneEditorState>();
            if !run.reopen && editor.status.starts_with("场景保存已停止") {
                return Err(editor.status.clone());
            }
            if (!run.reopen && (session.successful_save_sequence != run.save_before + 1 || editor.dirty
                || session.saving || session.has_scene_data_changes())) || !preview_ready_for(world, SCENE) {
                return Ok(false);
            }
            let terrain = TerrainId::parse(PRIVATE_TERRAIN)?;
            if session.draft.as_ref().and_then(|draft| draft.terrain_documents.active.as_ref())
                .is_none_or(|active| active.definition.id != terrain) { return Ok(false); }
            if let Some(scene) = &editor.selected_scene_id
                && let Some(handoff) = world.get_resource::<WaterFileHandoff>()
            {
                if let Some(reason) = handoff.unresolved_reason_for(scene) { return Err(reason.into()); }
                if handoff.pending_for(scene, session.water_revision, session.terrain_revision) { return Ok(false); }
            }
            if run.reopen {
                let receipt: Value = serde_json::from_slice(&fs::read(run.output.with_file_name("window").join(RECEIPT))
                    .map_err(|e| e.to_string())?).map_err(|e| e.to_string())?;
                run.author_id = receipt["author_id"].as_str().ok_or("首窗缺少作者层 ID")?.into();
            }
            check_canvas(world, run)?;
            // 等正式草窗在新取景位置产生下一代可见回读后再截图。
            frame_scene(world);
            run.sample = world.resource::<GpuBladeGpuReadbackStats>().sample_sequence;
            run.step = Step::Render;
        }
        Step::Render => {
            if world.resource::<GpuBladeGpuReadbackStats>().sample_sequence > run.sample
                && blade_output_ready(world, &TerrainId::parse(PRIVATE_TERRAIN)?, &run.output_id)
            {
                request_screenshot(world, run.output.join(if run.reopen { "reopen.png" } else { "saved.png" }));
                run.step = Step::Screenshot;
            }
        }
        Step::Screenshot => if let Some(result) = screenshot_result(world) { result?; return Ok(true); },
        Step::Failure => if screenshot_result(world).is_some() || run.started.elapsed() > Duration::from_secs(3) {
            return Err(run.failure.clone());
        },
    }
    Ok(false)
}

fn frame_scene(world: &mut World) {
    let mut view = world.resource_mut::<SceneEditorViewportState>();
    (view.center, view.extent, view.yaw, view.pitch) = (Vec3::ZERO, 55., 0., 1.4);
}

fn source_row(world: &mut World) -> Option<(Entity, bool)> {
    let mut rows = world.query::<(Entity, &SceneObjectRow)>();
    let (editor, session) = (world.resource::<SceneEditorState>(), world.resource::<EditorAuthoringSession>());
    rows.iter(world).find_map(|(entity, row)| {
        let target = row.0.as_ref()?;
        let SceneObjectKey::Surface { id, terrain: Some(terrain), cold, .. } = &target.key else { return None; };
        (terrain.as_str() == PRIVATE_TERRAIN && id == SOURCE && target.current(editor, session))
            .then_some((entity, cold.is_some()))
    })
}

fn has_author_row(world: &mut World, author_id: &str) -> bool {
    world.query::<(Entity, &SceneObjectRow)>().iter(world).any(|(entity, row)| row.0.as_ref().is_some_and(|target|
        matches!(&target.key, SceneObjectKey::Vegetation { id, output: false, .. } if id == author_id)
            && ui_visible(world, entity)))
}

fn editor_button(world: &mut World, run: &mut Run, window: Entity, action: EditorAction) -> bool {
    let button = visible(world, |button: &SceneEditorActionButton| button.0 == action);
    click(world, &mut run.held, window, button)
}

fn check_pristine(world: &World, run: &Run) -> Result<(), String> {
    let session = world.resource::<EditorAuthoringSession>();
    let documents = world.resource::<TerrainDocumentTask>();
    if session.revision != run.revision_before || session.undo.len() != run.undo_before
        || session.redo.len() != run.redo_before || documents.tree_layer.is_some() || documents.tree_layer_ready.is_some()
        || world.resource::<SceneContextMenuState>().vegetation_fill_ready.is_some()
    {
        return Err("展开或取消植被预设菜单时已经发起建层或修改历史".into());
    }
    Ok(())
}

fn check_canvas(world: &World, run: &mut Run) -> Result<(), String> {
    let session = world.resource::<EditorAuthoringSession>();
    let draft = session.draft.as_ref().ok_or("缺少植被草稿")?;
    let vegetation = draft.vegetation.as_ref().ok_or("缺少植被画布")?;
    let authoring = vegetation.authoring.as_ref().ok_or("缺少植被作者层列表")?;
    let [author] = authoring.layers.as_slice() else { return Err("预期只有一张新植被作者层".into()); };
    let [output] = vegetation.layers.as_slice() else { return Err("预期只有被选预设的正式输出".into()); };
    if draft.terrain_documents.active.as_ref().is_none_or(|active| active.definition.id.as_str() != PRIVATE_TERRAIN)
        || draft.surface.as_ref().is_none_or(|surface| surface.resolution != author.resolution)
        || author.label != "河岸泥土 · 秋草" || author.output_layer_id != output.id
        || output.runtime_profile.as_deref() != Some(SELECTED_PRESET)
        || (!run.author_id.is_empty() && author.id != run.author_id)
        || draft.vegetation_author_densities.get(&author.id).map(|pixels| pixels.as_slice())
            != Some(run.expected.as_ref().map_err(Clone::clone)?.as_slice())
    {
        return Err("新建、重做或重开后的植被作者层身份与完整形状不符".into());
    }
    run.author_id.clone_from(&author.id);
    run.output_id.clone_from(&author.output_layer_id);
    Ok(())
}
