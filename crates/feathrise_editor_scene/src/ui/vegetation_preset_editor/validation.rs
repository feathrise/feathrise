//! 在本轮夹具窗口用正式预设按钮和数值输入验证逐档预览、保存与重开。

use bevy::{
    app::AppExit,
    input::{ButtonState, keyboard::{Key, KeyboardInput}},
    prelude::*,
    window::PrimaryWindow,
};
use feathrise_scene_content::VegetationPresetRegistry;
use serde_json::{Value, json};
use std::{path::PathBuf, time::{Duration, Instant}};

use super::{VegetationPresetEditorState, types::{BladeLodField, BladeLodPreview, PresetEditorAction as Action, PresetEditorButton, PresetEditorSection, PresetField}};
use crate::{
    components::SceneEditorActionButton,
    resources::SceneEditorState,
    standalone::validation_fixture::{key_state, window_event},
    types::EditorAction,
    ui::{
        asset_preview::{AssetPreviewState, EmbeddedPreviewHost, types::{AssetPreviewContent, AssetPreviewPanel, AssetPreviewPhase, AssetPreviewPrimitiveId}},
        file_manager_validation::{click, fixture_focus, visible},
        scene_motion::validation::{request_screenshot, screenshot_result},
        sidebars::{EditorLeftSidebarTab, EditorSidebarTab, SceneEditorSidebarTabButton},
    },
};

#[path = "validation_model.rs"]
mod model;

const PRESET: &str = "hn01_ordinary_grass";
const NEAR: &str = "scene/验收/Blade叶片.glb";
const MID: &str = "scene/验收/Blade中档.glb";
const RADIUS: PresetField = PresetField::BladeLod { lod: 1, field: BladeLodField::OuterRadius };

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Step {
    Tool, Preset, Open, Lod, NearPreview, Mid, MidPreview, ModelImage, Coverage,
    Edit, CheckCoverage, CoverageImage, Save, Adopted, FailureImage, Mesh(model::Step),
}

#[derive(Resource)]
struct Run {
    started: Instant,
    output: PathBuf,
    reopen: bool,
    mesh: bool,
    step: Step,
    click: Option<(Entity, bool)>,
    panel: Option<Entity>,
    registry_revision: u64,
    evidence: serde_json::Map<String, Value>,
    error: String,
}

pub fn install(app: &mut App, output: PathBuf, reopen: bool, mesh: bool) {
    app.insert_resource(Run {
        started: Instant::now(), output, reopen, mesh, step: Step::Tool, click: None,
        panel: None, registry_revision: 0, evidence: Default::default(), error: String::new(),
    }).add_systems(Last, drive);
}

fn drive(world: &mut World) {
    world.resource_scope(|world, mut run: Mut<Run>| {
        fixture_focus(world);
        let result = match run.step {
            Step::FailureImage => {
                if screenshot_result(world).is_none() && run.started.elapsed() < Duration::from_secs(6) { return; }
                Err(run.error.clone())
            }
            step if run.started.elapsed() > Duration::from_secs(80) => {
                let preview = world.resource::<AssetPreviewState>();
                Err(format!("等待 {step:?} 超时：预设={}，预览={}，渲染={}",
                    world.resource::<VegetationPresetEditorState>().status, preview.status, preview.render_visible))
            }
            _ => advance(world, &mut run),
        };
        let report = match result {
            Ok(false) => return,
            Ok(true) => json!({"passed": true, "reopen": run.reopen, "checks": run.evidence}),
            Err(error) if run.step != Step::FailureImage => {
                run.error = error;
                run.started = Instant::now();
                run.step = Step::FailureImage;
                request_screenshot(world, run.output.join(if run.mesh { "mesh-preset-failure.png" } else { "grass-preset-failure.png" }));
                return;
            }
            Err(error) => json!({"passed": false, "error": error, "reopen": run.reopen, "checks": run.evidence}),
        };
        let written = std::fs::write(run.output.join(if run.mesh { "mesh-preset.json" } else { "grass-preset.json" }), report.to_string()).is_ok();
        world.write_message(if report["passed"] == true && written { AppExit::Success } else { AppExit::error() });
    });
}

fn advance(world: &mut World, run: &mut Run) -> Result<bool, String> {
    let Ok(window) = world.query_filtered::<Entity, With<PrimaryWindow>>().single(world) else { return Ok(false); };
    use Step::*;
    let preset = if run.mesh { "hn01_tree" } else { PRESET };
    match run.step {
        Tool => {
            if !world.resource::<SceneEditorState>().open { return Ok(false); }
            let tool = visible(world, |button: &SceneEditorSidebarTabButton| {
                button.0 == EditorSidebarTab::Left(EditorLeftSidebarTab::Vegetation)
            });
            if click(world, &mut run.click, window, tool) { run.step = Preset; }
        }
        Preset => {
            let Some(registry) = world.get_resource::<VegetationPresetRegistry>() else { return Ok(false); };
            let Some(index) = registry.presets().iter().position(|preset| preset.id == if run.mesh { "hn01_tree" } else { PRESET }) else { return Ok(false); };
            run.registry_revision = registry.revision;
            if press(world, run, window, Action::SelectCatalogPreset(index)) { run.step = Open; }
        }
        Open => {
            if world.resource::<SceneEditorState>().vegetation_selected_preset_id.as_deref() == Some(preset)
                && press(world, run, window, Action::EditSelected)
            { run.step = if run.mesh { Mesh(model::Step::Near) } else { Lod }; }
        }
        Lod => {
            if press(world, run, window, Action::SelectSection(PresetEditorSection::BladeLod)) {
                run.step = if run.reopen { Mid } else { NearPreview };
            }
        }
        NearPreview => {
            if let Some(panel) = preview_panel(world, NEAR)? {
                run.panel = Some(panel);
                run.evidence.insert("near_primitive".into(), json!(format!("{NEAR}#Mesh0/Primitive0")));
                run.step = Mid;
            }
        }
        Mid => {
            if press(world, run, window, Action::SelectLod(1)) { run.step = MidPreview; }
        }
        MidPreview => {
            if let Some(panel) = preview_panel(world, MID)? {
                if run.panel.is_some_and(|near| near != panel) { return Err("切档重建了公共资产画布".into()); }
                run.panel = Some(panel);
                run.evidence.insert("mid_primitive".into(), json!(format!("{MID}#Mesh0/Primitive0")));
                if run.reopen {
                    run.step = Coverage;
                } else {
                    request_screenshot(world, run.output.join("grass-model.png"));
                    run.step = ModelImage;
                }
            }
        }
        ModelImage => {
            if let Some(result) = screenshot_result(world) { result?; run.step = Coverage; }
        }
        Coverage => {
            if press(world, run, window, Action::SelectBladePreview(BladeLodPreview::Coverage)) {
                run.step = if run.reopen { CheckCoverage } else { Edit };
            }
        }
        Edit => {
            if run.click.is_some() || world.resource::<VegetationPresetEditorState>().active_field != Some(RADIUS) {
                press(world, run, window, Action::Focus(RADIUS));
                return Ok(false);
            }
            // 通过原键盘路径从 8 改成 7，Enter 只提交草稿，后续仍需点保存。
            key_state(world, window, KeyCode::Backspace, Key::Backspace, ButtonState::Pressed);
            key_state(world, window, KeyCode::Backspace, Key::Backspace, ButtonState::Released);
            window_event(world, KeyboardInput { window, key_code: KeyCode::Digit7,
                logical_key: Key::Character("7".into()), state: ButtonState::Pressed, repeat: false, text: Some("7".into()) });
            key_state(world, window, KeyCode::Digit7, Key::Character("7".into()), ButtonState::Released);
            key_state(world, window, KeyCode::Enter, Key::Enter, ButtonState::Pressed);
            key_state(world, window, KeyCode::Enter, Key::Enter, ButtonState::Released);
            run.step = CheckCoverage;
        }
        CheckCoverage => {
            let state = world.resource::<VegetationPresetEditorState>();
            let Some(draft) = state.active_draft() else { return Ok(false); };
            if !draft.blade_lod().is_some_and(|(index, lod)| index == 1 && lod.outer_radius == 7.0)
                || draft.dirty() == run.reopen
            { return Ok(false); }
            let covered = visible(world, |text: &Text| text.as_str() == "覆盖半径 0 – 7 m").is_some();
            let window_size = visible(world, |text: &Text| text.as_str() == "方窗边长 16 m").is_some();
            if !covered || !window_size || world.resource::<AssetPreviewState>().embedded_primitive.is_some() { return Ok(false); }
            let Some(panel) = run.panel else { return Err("覆盖图缺少上一页的公共画布身份".into()); };
            if world.get::<AssetPreviewPanel>(panel).is_none() { return Err("覆盖图切换时回收了公共画布".into()); }
            run.evidence.insert("coverage".into(), json!({"outer_radius_m":7, "candidate_window_m":16, "same_panel_retained":true}));
            request_screenshot(world, run.output.join("grass-coverage.png"));
            run.step = CoverageImage;
        }
        CoverageImage => {
            if let Some(result) = screenshot_result(world) {
                result?;
                if run.reopen { return Ok(true); }
                run.step = Save;
            }
        }
        Save => {
            let save = visible(world, |button: &SceneEditorActionButton| button.0 == EditorAction::Save);
            if click(world, &mut run.click, window, save) { run.step = Adopted; }
        }
        Adopted => {
            let registry = world.resource::<VegetationPresetRegistry>();
            let state = world.resource::<VegetationPresetEditorState>();
            if registry.revision > run.registry_revision && !state.busy()
                && state.active_draft().is_some_and(|draft| !draft.dirty() && registry.resolve(preset) == Some(&draft.descriptor))
            {
                run.evidence.insert("save_receipt".into(), json!({"status":state.status, "registry_revision":registry.revision}));
                return Ok(true);
            }
        }
        Mesh(step) => return model::advance(world, run, window, step),
        FailureImage => unreachable!("失败截图由驱动系统收口"),
    }
    Ok(false)
}

fn press(world: &mut World, run: &mut Run, window: Entity, action: Action) -> bool {
    let button = visible(world, |button: &PresetEditorButton| button.0 == action);
    if run.mesh && run.click.is_none() && let Some(entity) = button && scroll_to(world, window, entity) {
        return false;
    }
    click(world, &mut run.click, window, button)
}

/// 矮窗口按真实滚轮路由把目标带入正文裁剪区，点击仍由原命中和松手确认。
fn scroll_to(world: &mut World, window: Entity, target: Entity) -> bool {
    let Some(at) = world.get::<UiGlobalTransform>(target).map(|t| t.translation) else { return false; };
    let Ok((page, node, transform)) = world.query_filtered::<(Entity, &ComputedNode, &UiGlobalTransform),
        With<super::PresetWorkspaceEditorPage>>().single(world) else { return false; };
    let rect = Rect::from_center_size(transform.translation, node.size());
    let mut parent = target;
    while parent != page {
        let Some(child) = world.get::<ChildOf>(parent) else { return false; };
        parent = child.parent();
    }
    if at.y >= rect.min.y + 6.0 && at.y <= rect.max.y - 6.0 { return false; }
    crate::ui::file_manager_validation::move_cursor(world, window, Vec2::new(rect.max.x - 12.0, rect.center().y).as_dvec2());
    window_event(world, bevy::input::mouse::MouseWheel { unit: bevy::input::mouse::MouseScrollUnit::Pixel,
        x: 0.0, y: (rect.center().y - at.y).clamp(-240.0, 240.0), window, phase: bevy::input::touch::TouchPhase::Moved });
    true
}

fn preview_panel(world: &mut World, path: &str) -> Result<Option<Entity>, String> {
    let state = world.resource::<AssetPreviewState>();
    if state.selected_path.as_deref() != Some(path) { return Ok(None); }
    if matches!(state.content, AssetPreviewContent::Model { phase: AssetPreviewPhase::Failed, .. }) {
        return Err(format!("{path} 预览失败：{}", state.status));
    }
    if !state.render_visible || !matches!(state.content, AssetPreviewContent::Model { phase: AssetPreviewPhase::Ready, .. })
        || !state.model.as_ref().is_some_and(|model| model.primitive_root.is_some()
            && model.selected_primitive.as_ref().is_some_and(|primitive| primitive.id == AssetPreviewPrimitiveId { mesh: 0, primitive: 0 }))
    { return Ok(None); }
    Ok(mounted_panel(world))
}

fn mounted_panel(world: &mut World) -> Option<Entity> {
    let Ok((panel, parent)) = world.query_filtered::<(Entity, &ChildOf), With<AssetPreviewPanel>>().single(world) else { return None; };
    world.get::<EmbeddedPreviewHost>(parent.parent()).is_some().then_some(panel)
}
