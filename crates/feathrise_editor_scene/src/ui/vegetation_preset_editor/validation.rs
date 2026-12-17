//! 在本轮夹具窗口用正式预设按钮和数值输入验证逐档预览、保存与重开。

use feathrise_editor_core::PresetWorkspaceState;
use bevy::{
    app::AppExit,
    input::{ButtonState, keyboard::{Key, KeyboardInput}},
    prelude::*,
    window::PrimaryWindow,
};
use feathrise_editor_ui::ActiveNumericInput;
use feathrise_scene_content::{BladePresetMotion, VegetationPresetRegistry, VegetationPresetRuntime};
use serde_json::{Value, json};
use std::{path::PathBuf, time::{Duration, Instant}};

use super::{VegetationPresetEditorState, types::{AssetReferenceAction, BladeLodField, BladeLodPreview, BladeMotionField, PresetEditorAction as Action, PresetEditorButton, PresetEditorSection, PresetField, PresetNumericField}};
use crate::{
    components::{AssetRowBinding, SceneEditorActionButton},
    resources::{EditorAssetCatalog, SceneEditorState},
    standalone::validation_fixture::{key_state, window_event},
    types::EditorAction,
    ui::{
        asset_preview::{AssetPreviewState, EmbeddedPreviewHost, types::{AssetPreviewContent, AssetPreviewPanel, AssetPreviewPhase, AssetPreviewPrimitiveId}},
        file_manager::FixedFileSelection,
        file_manager_validation::{click, fixture_focus, visible},
        scene_motion::validation::{request_screenshot, screenshot_result},
        sidebars::{EditorLeftSidebarTab, EditorSidebarTab, SceneEditorSidebarTabButton},
    },
};

#[path = "validation_model.rs"]
mod model;

const PRESET: &str = "hn01_ordinary_grass";
pub const COPY_PRESET_VALIDATION: &str = "FEATHRISE_VEGETATION_PRESET_COPY_VALIDATION";
const NEAR: &str = "scene/验收/Blade叶片.glb";
const MID: &str = "scene/验收/Blade中档.glb";
const RADIUS: PresetField = PresetField::BladeLod { lod: 1, field: BladeLodField::OuterRadius };
const MESH_PATH: PresetField = PresetField::BladeLod { lod: 1, field: BladeLodField::MeshPath };
const WIND_SPEED: PresetField = PresetField::BladeMotion(BladeMotionField::SwingSpeed);
const WIND_TIP: PresetField = PresetField::BladeMotion(BladeMotionField::MaxTipDisplacementCm);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Step {
    Tool, Preset, Open, Opened, Lod, NearPreview, Mid, MidPreview, ModelImage, Locate(u8), Located(u8), LocatedImage, Coverage,
    Edit, CheckCoverage, CoverageImage, Wind, WindSpeed, WindTip, CheckWind, WindImage,
    Save, Adopted, FailureImage, Mesh(model::Step),
}

#[derive(Resource)]
struct Run {
    started: Instant,
    output: PathBuf,
    reopen: bool,
    mesh: bool,
    duplicate: bool,
    target_id: String,
    step: Step,
    click: Option<(Entity, bool)>,
    panel: Option<Entity>,
    registry_revision: u64,
    reveal_revision: u64,
    evidence: serde_json::Map<String, Value>,
    error: String,
}

pub fn install(app: &mut App, output: PathBuf, reopen: bool, mesh: bool) {
    app.insert_resource(Run {
        started: Instant::now(), output, reopen, mesh, step: Step::Tool, click: None,
        duplicate: std::env::var(COPY_PRESET_VALIDATION).as_deref() == Ok("1"), target_id: String::new(),
        panel: None, registry_revision: 0, reveal_revision: 0, evidence: Default::default(), error: String::new(),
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
    let source_id = if run.mesh { "hn01_tree" } else { PRESET };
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
            // 副本专项首窗从源行复制，重开时从只有源项和副本的夹具目录重新选择副本。
            let Some((index, preset)) = registry.presets().iter().enumerate().find(|(_, preset)| {
                if run.duplicate && run.reopen { preset.id != source_id } else { preset.id == source_id }
            }) else { return Ok(false); };
            run.target_id.clone_from(&preset.id);
            run.registry_revision = registry.revision;
            if press(world, run, window, Action::SelectCatalogPreset(index)) { run.step = Open; }
        }
        Open => {
            let action = if run.duplicate && !run.reopen { Action::DuplicateSelected } else { Action::EditSelected };
            if world.resource::<SceneEditorState>().vegetation_selected_preset_id.as_deref() == Some(&run.target_id)
                && press(world, run, window, action)
            { run.step = Opened; }
        }
        Opened => {
            let state = world.resource::<VegetationPresetEditorState>();
            let Some(draft) = state.active_draft(world.resource::<PresetWorkspaceState>().active_tab) else { return Ok(false); };
            if run.duplicate {
                let registry = world.resource::<VegetationPresetRegistry>();
                if draft.descriptor.id == source_id
                    || draft.needs_save() == run.reopen
                    || registry.resolve(&draft.descriptor.id).is_some() != run.reopen
                { return Err("副本草稿身份、保存状态或目录登记时机错误".into()); }
                run.evidence.insert("copy_id".into(), json!(draft.descriptor.id));
                if !run.reopen { run.target_id.clone_from(&draft.descriptor.id); }
            }
            if draft.descriptor.id != run.target_id { return Err("预设标签与目标目录项不匹配".into()); }
            run.step = if run.mesh { Mesh(model::Step::Near) } else { Lod };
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
            if let Some(result) = screenshot_result(world) { result?; run.step = Locate(1); }
        }
        Locate(attempt) => {
            if press(world, run, window, Action::AssetReference(AssetReferenceAction::Locate(MESH_PATH))) {
                run.step = Located(attempt);
            }
        }
        Located(attempt) => {
            if let Some(revision) = located_file(world, MID, run.reveal_revision) {
                run.reveal_revision = revision;
                run.evidence.insert("locate".into(), json!({"selected_file": MID, "successful_attempts": attempt, "revision": revision}));
                if attempt == 1 {
                    run.step = Locate(2); // 同目录同文件的二次定位也必须使用新回执选中实体行。
                } else {
                    request_screenshot(world, run.output.join("grass-asset-located.png"));
                    run.step = LocatedImage;
                }
            }
        }
        LocatedImage => {
            if let Some(result) = screenshot_result(world) { result?; run.step = Coverage; }
        }
        Coverage => {
            if press(world, run, window, Action::SelectBladePreview(BladeLodPreview::Coverage)) {
                run.step = if run.reopen { CheckCoverage } else { Edit };
            }
        }
        Edit => {
            if enter_numeric_value(world, run, window, RADIUS, &[(KeyCode::Digit7, "7")]) {
                run.step = CheckCoverage;
            }
        }
        CheckCoverage => {
            let state = world.resource::<VegetationPresetEditorState>();
            let Some(draft) = state.active_draft(world.resource::<PresetWorkspaceState>().active_tab) else { return Ok(false); };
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
                run.step = Wind;
            }
        }
        Wind => {
            if press(world, run, window, Action::SelectSection(PresetEditorSection::BladeMotion)) {
                run.step = if run.reopen { CheckWind } else { WindSpeed };
            }
        }
        WindSpeed => {
            if enter_numeric_value(world, run, window, WIND_SPEED, &[
                (KeyCode::Digit1, "1"), (KeyCode::Period, "."), (KeyCode::Digit2, "2"), (KeyCode::Digit5, "5"),
            ]) {
                run.step = WindTip;
            }
        }
        WindTip => {
            if enter_numeric_value(world, run, window, WIND_TIP, &[(KeyCode::Digit2, "2"), (KeyCode::Digit4, "4")]) {
                run.step = CheckWind;
            }
        }
        CheckWind => {
            let state = world.resource::<VegetationPresetEditorState>();
            let Some(draft) = state.active_draft(world.resource::<PresetWorkspaceState>().active_tab) else { return Ok(false); };
            let VegetationPresetRuntime::Blade { motion, .. } = &draft.descriptor.runtime else {
                return Err("草本预设失去正式运动配置".into());
            };
            // 用正式草稿核对厘米输入和米制数据的边界，重开后走同一表单回读。
            let expected = BladePresetMotion::Wind { swing_speed: 1.25, max_tip_displacement: 0.24 };
            if *motion != expected || draft.dirty() == run.reopen { return Ok(false); }
            run.evidence.insert("wind".into(), json!({"swing_speed":1.25, "max_tip_cm":24}));
            request_screenshot(world, run.output.join("grass-wind-parameters.png"));
            run.step = WindImage;
        }
        WindImage => {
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
                && state.active_draft(world.resource::<PresetWorkspaceState>().active_tab).is_some_and(|draft| !draft.needs_save() && registry.resolve(&run.target_id) == Some(&draft.descriptor))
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
    if run.click.is_none() && let Some(entity) = button && scroll_to(world, window, entity) {
        return false;
    }
    click(world, &mut run.click, window, button)
}

/// 点击真实的公共数值框，再按该控件的首键替换和 Enter 提交流程输入。
fn enter_numeric_value(world: &mut World, run: &mut Run, window: Entity, field: PresetField, digits: &[(KeyCode, &'static str)]) -> bool {
    let target = visible(world, |input: &PresetNumericField| input.0 == field);
    if run.click.is_some() || target.is_none() || world.resource::<ActiveNumericInput>().entity != target {
        if run.click.is_none() && let Some(target) = target && scroll_to(world, window, target) {
            return false;
        }
        click(world, &mut run.click, window, target);
        return false;
    }
    for &(code, digit) in digits {
        let key = Key::Character(digit.into());
        window_event(world, KeyboardInput { window, key_code: code, logical_key: key.clone(),
            state: ButtonState::Pressed, repeat: false, text: Some(digit.into()) });
        key_state(world, window, code, key, ButtonState::Released);
    }
    key_state(world, window, KeyCode::Enter, Key::Enter, ButtonState::Pressed);
    key_state(world, window, KeyCode::Enter, Key::Enter, ButtonState::Released);
    true
}

/// 同时核对文件选择服务与屏幕上使用这一选择的资产行。
fn located_file(world: &mut World, path: &str, previous: u64) -> Option<u64> {
    let catalog = world.resource::<EditorAssetCatalog>();
    let (revision, index) = catalog.revealed_entry?;
    if revision <= previous || revision != catalog.applied_revision
        || catalog.entries.get(index)?.asset_path != path
        || world.resource::<FixedFileSelection>().asset_row_selected(path) != Some(true)
    {
        return None;
    }
    world.query::<(&AssetRowBinding, &ComputedNode, &InheritedVisibility, &Children)>().iter(world)
        .any(|(binding, node, visible, children)| {
            binding.revision == revision && binding.index == Some(index) && visible.get() && !node.is_empty()
                && children.iter().any(|child| world.get::<TextColor>(child)
                    .is_some_and(|color| color.0 == crate::ui::theme::TEXT_ACCENT))
        }).then_some(revision)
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
