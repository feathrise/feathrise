//! 独占工程的实窗验收：原工具开页、样品播放与折叠、合法输入预览、公共保存及重开。
use bevy::{
    app::AppExit,
    input::{
        ButtonState,
        keyboard::{Key, KeyboardInput},
    },
    prelude::*,
    ui::widget::ViewportNode,
    window::PrimaryWindow,
};
use crate::viewport::components::{ViewportCamera, ViewportHost, ViewportSurface};
use feathrise_editor_ui::NumericInputScrubConfig;
use feathrise_scene::DynamicWaterMaterial;
use feathrise_scene_content::WaterPresetRegistry;
use std::{
    path::PathBuf,
    time::{Duration, Instant},
};

use super::{
    live_preview::{WaterPresetLivePreviewSurface, WaterPresetLivePreviewViewport},
    types::*,
};
use feathrise_editor_core::PresetWorkspaceState;
use crate::{
    components::SceneEditorActionButton,
    resources::SceneEditorState,
    standalone::validation_fixture::{key_state, window_event},
    types::EditorAction,
    ui::{
        file_manager_validation::{click, fixture_focus, move_cursor, pointer_drag, visible},
        scene_motion::validation::{request_screenshot, screenshot_result},
        sidebars::{
            EditorLeftSidebarTab, EditorRightSidebarTab, EditorSidebarTab,
            SceneEditorSidebarTabButton,
        },
    },
};

pub const WATER_PRESET_VALIDATION: &str = "FEATHRISE_WATER_PRESET_VALIDATION";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Step {
    Tool,
    Select,
    Open,
    Properties,
    Pause,
    Fold,
    Unfold,
    HoverView,
    Zoom,
    BaselineImage,
    SetGreen,
    ClosePicker,
    SetAlpha,
    DragAlpha,
    Focus,
    Type,
    Draft,
    Save,
    Adopted,
    FailureImage,
}

type WaterProbes = Vec<[u8; 3]>;

struct Run {
    step: Step,
    started: Instant,
    output: PathBuf,
    reopen: bool,
    click: Option<(Entity, bool)>,
    camera: Option<Entity>,
    extent: f32,
    drag_frame: u8,
    dragged_alpha: f32,
    phase: f32,
    green: f32,
    viewport: [u32; 4],
    capturing: bool,
    readback: Option<bevy::tasks::Task<Result<Option<WaterProbes>, String>>>,
    baseline: WaterProbes,
    changed_probes: usize,
    error: String,
}

pub fn install(app: &mut App, output: PathBuf, reopen: bool) {
    let mut run = Run {
        step: Step::Tool,
        started: Instant::now(),
        output,
        reopen,
        click: None,
        camera: None,
        extent: 0.0,
        drag_frame: 0,
        dragged_alpha: 0.0,
        phase: 0.0,
        green: 0.22,
        viewport: [0; 4],
        capturing: false,
        readback: None,
        baseline: Vec::new(),
        changed_probes: 0,
        error: String::new(),
    };
    app.add_systems(Last, move |world: &mut World| {
        fixture_focus(world);
        let result = if run.step == Step::FailureImage {
            if screenshot_result(world).is_none() && run.started.elapsed().as_secs() < 5 {
                return;
            }
            Err(run.error.clone())
        } else if run.started.elapsed() > Duration::from_secs(80) {
            Err(format!(
                "等待 {:?} 超时：{}",
                run.step,
                world.resource::<WaterPresetEditorState>().status
            ))
        } else {
            advance(world, &mut run)
        };
        let error = match result {
            Ok(false) => return,
            Ok(true) => None,
            Err(error) if run.step != Step::FailureImage => {
                run.step = Step::FailureImage;
                run.error = error;
                run.started = Instant::now();
                request_screenshot(world, run.output.join("water-failure.png"));
                return;
            }
            Err(error) => Some(error),
        };
        let report = serde_json::json!({"passed":error.is_none(),"error":error,"reopen":run.reopen,
            "green":run.green,"dragged_alpha":run.dragged_alpha,"zoom_extent":run.extent,"sample_rect":run.viewport,"changed_probes":run.changed_probes});
        let written =
            std::fs::write(run.output.join("water-preset.json"), report.to_string()).is_ok();
        world.write_message(if written && error.is_none() {
            AppExit::Success
        } else {
            AppExit::error()
        });
    });
}

fn press(world: &mut World, run: &mut Run, window: Entity, action: WaterPresetAction) -> bool {
    let target = visible(world, |button: &WaterPresetButton| button.0 == action);
    click(world, &mut run.click, window, target)
}

/// 验收实际挂进水体正文的公共窗口，工具栏、表面和相机都必须属于同一资产视口。
fn shared_surface(world: &mut World) -> Option<Entity> {
    let mount = visible(world, |_: &WaterPresetLivePreviewViewport| true)?;
    let surface = visible(world, |s: &ViewportSurface| s.0 == ViewportHost::Asset)?;
    let toolbar = visible(world, |t: &crate::ui::viewport_toolbar::ViewportToolbarShell| t.0 == ViewportHost::Asset)?;
    for node in [surface, toolbar] {
        let mut current = node;
        while current != mount { current = world.get::<ChildOf>(current)?.parent(); }
    }
    Some(surface)
}

/// 从实际挂在中央画布的相机与样品网格取证，读回正式材质的透明度及最后应用到该材质的波浪相位。
fn sample(world: &mut World) -> Option<(Entity, Srgba, f32)> {
    let viewport = shared_surface(world)?;
    let camera = world.get::<ViewportNode>(viewport)?.camera?;
    if world.get::<ViewportCamera>(camera)?.0 != ViewportHost::Asset || !world.get::<Camera>(camera)?.is_active {
        return None;
    }
    let (handle, visibility) = world.query_filtered::<(&MeshMaterial3d<DynamicWaterMaterial>, &Visibility),
        With<WaterPresetLivePreviewSurface>>().single(world).ok()?;
    if *visibility == Visibility::Hidden {
        return None;
    }
    let material = world
        .resource::<Assets<DynamicWaterMaterial>>()
        .get(&handle.0)?;
    Some((
        camera,
        material.base.base_color.to_srgba(),
        world
            .resource::<super::live_preview::WaterPresetLivePreviewRuntime>()
            .phase,
    ))
}

fn water_visible(pixels: &[[u8; 3]], background_green: u8) -> bool {
    // 夹具的中央采样区由水面覆盖。多数点应比背景亮并偏绿，且水纹明暗差应超过 8 位抖动。
    let green = pixels.iter().map(|p| p[1]);
    let contrast = green.clone().max().unwrap_or(0) - green.min().unwrap_or(0);
    contrast > 3 && pixels.iter().filter(|p| p[1] > background_green.max(p[0]).saturating_add(3)).count() > pixels.len() / 2
}

#[test]
fn grid_and_axis_contrast_cannot_stand_in_for_a_water_frame() {
    // 取自同一实窗重开时的背景、灰绿网格、红轴以及草稿水面。
    assert!(!water_visible(&[[43, 48, 46], [43, 48, 46], [51, 58, 56], [147, 55, 53]], 48));
    assert!(water_visible(&[[136, 171, 115], [131, 169, 109], [124, 175, 126]], 48));
}

/// CPU 材质已采用时，离屏相机仍可能显示清屏色。只接收窗口中实际绘出水纹的一帧。
fn water_frame(
    world: &mut World,
    run: &mut Run,
    filename: &str,
) -> Result<Option<WaterProbes>, String> {
    let path = run.output.join(filename);
    if let Some(task) = run.readback.as_mut() {
        let Some(result) = bevy::tasks::futures::check_ready(task) else {
            return Ok(None);
        };
        run.readback = None;
        return result;
    }
    if run.capturing {
        let Some(result) = screenshot_result(world) else {
            return Ok(None);
        };
        result?;
        run.capturing = false;
        let [left, top, right, bottom] = run.viewport;
        run.readback = Some(bevy::tasks::IoTaskPool::get().spawn(async move {
            use image::GenericImageView;
            let image = image::open(path).map_err(|error| error.to_string())?;
            if right > image.width() || bottom > image.height() {
                return Err("水面超出实际截图".into());
            }
            let mut pixels = Vec::new();
            for row in 5..=9 {
                for column in 4..=8 {
                    let color = image.get_pixel(
                        left + (right - left) * column / 12,
                        top + (bottom - top) * row / 12,
                    );
                    pixels.push([color[0], color[1], color[2]]);
                }
            }
            // 相机先画出灰绿网格和坐标轴。用同帧画布左上角作背景，避免把网格线的反差当成水纹。
            let background = image.get_pixel(left + (right - left) / 64, top + (bottom - top) / 16);
            Ok(water_visible(&pixels, background[1]).then_some(pixels))
        }));
    } else if let Some(view) = shared_surface(world) {
        let center = world.get::<UiGlobalTransform>(view).unwrap().translation;
        let rect = Rect::from_center_size(center, world.get::<ComputedNode>(view).unwrap().size());
        run.viewport = [
            rect.min.x as u32,
            rect.min.y as u32,
            rect.max.x as u32,
            rect.max.y as u32,
        ];
        request_screenshot(world, path);
        run.capturing = true;
    }
    Ok(None)
}

fn advance(world: &mut World, run: &mut Run) -> Result<bool, String> {
    use Step::*;
    let Ok(window) = world
        .query_filtered::<Entity, With<PrimaryWindow>>()
        .single(world)
    else {
        return Ok(false);
    };
    let active = world.resource::<PresetWorkspaceState>().active_tab;
    let alpha = WaterPresetField::BaseColor(3);
    match run.step {
        Tool => {
            if !world.resource::<SceneEditorState>().open {
                return Ok(false);
            }
            let target = visible(world, |b: &SceneEditorSidebarTabButton| {
                b.0 == EditorSidebarTab::Left(EditorLeftSidebarTab::Water)
            });
            if click(world, &mut run.click, window, target) {
                run.step = Select;
            }
        }
        Select => {
            if world
                .get_resource::<WaterPresetRegistry>()
                .is_some_and(|r| r.resolve("fixture-water").is_some())
                && press(world, run, window, WaterPresetAction::SelectPreset(0))
            {
                run.step = Open;
            }
        }
        Open => {
            if world
                .resource::<SceneEditorState>()
                .water_selected_preset_id
                .as_deref()
                == Some("fixture-water")
                && press(world, run, window, WaterPresetAction::EditSelected)
            {
                run.step = Properties;
            }
        }
        Properties => {
            let Some((camera, actual, phase)) = sample(world) else {
                return Ok(false);
            };
            if actual.alpha != if run.reopen { 0.42 } else { 0.76 } {
                return Err(format!("打开后样品透明度为 {}", actual.alpha));
            }
            if run.reopen && !(0.49..0.51).contains(&actual.green) {
                return Err("重开未读回取色器选中的绿色分量".into());
            }
            run.green = actual.green;
            run.camera = Some(camera);
            run.phase = phase;
            let target = visible(world, |b: &SceneEditorSidebarTabButton| {
                b.0 == EditorSidebarTab::Right(EditorRightSidebarTab::Scene)
            });
            if click(world, &mut run.click, window, target) {
                run.step = if run.reopen { Adopted } else { Pause };
            }
        }
        Pause => {
            if sample(world).is_some_and(|(_, _, time)| time > run.phase)
                && press(world, run, window, WaterPresetAction::TogglePlayback)
            {
                run.step = Fold;
            }
        }
        Fold => {
            let tab = world
                .resource::<WaterPresetEditorState>()
                .active_water_tab(active)
                .ok_or("水体文档已关闭")?;
            if let Some(phase) = tab.paused_at {
                run.phase = phase;
                if press(world, run, window, WaterPresetAction::TogglePreview) {
                    run.step = Unfold;
                }
            }
        }
        Unfold => {
            if world
                .get::<Camera>(run.camera.unwrap())
                .is_some_and(|camera| !camera.is_active)
                && press(world, run, window, WaterPresetAction::TogglePreview)
            {
                run.step = HoverView;
            }
        }
        HoverView => {
            if let Some(view) = shared_surface(world) && sample(world).is_some() {
                let cursor = world.get::<UiGlobalTransform>(view).unwrap().translation.as_dvec2();
                move_cursor(world, window, cursor);
                run.extent = world.resource::<crate::ui::asset_preview::AssetPreviewNavigation>().view.extent;
                run.step = Zoom;
            }
        }
        Zoom => {
            window_event(world, bevy::input::mouse::MouseWheel { window, x: 0.0, y: 1.0,
                unit: bevy::input::mouse::MouseScrollUnit::Line, phase: bevy::input::touch::TouchPhase::Moved });
            run.step = BaselineImage;
        }
        BaselineImage => {
            if world.resource::<crate::ui::asset_preview::AssetPreviewNavigation>().view.extent >= run.extent
                || sample(world).is_none_or(|(_, _, t)| t != run.phase) {
                return Ok(false);
            }
            if let Some(pixels) = water_frame(world, run, "water-before.png")? {
                run.baseline = pixels;
                run.step = SetGreen;
            }
        }
        SetGreen => {
            if !world
                .resource::<WaterPresetEditorState>()
                .active_water_tab(active)
                .unwrap()
                .color_picker_open
            {
                press(world, run, window, WaterPresetAction::ToggleColorPicker);
            } else {
                let target = visible(world, |c: &crate::ui::color_picker::ColorSlider| {
                    matches!(c.target, crate::ui::color_picker::Picker::Water(_)) && c.channel == 1
                });
                if click(world, &mut run.click, window, target) {
                    run.step = ClosePicker;
                }
            }
        }
        ClosePicker => {
            let Some((_, color, _)) = sample(world) else {
                return Ok(false);
            };
            if !(0.49..0.51).contains(&color.green) {
                return Ok(false);
            }
            run.green = color.green;
            if press(world, run, window, WaterPresetAction::ToggleColorPicker) {
                run.step = SetAlpha;
            }
        }
        SetAlpha => {
            let target = visible(world, |c: &crate::ui::color_picker::ColorSlider| {
                matches!(c.target, crate::ui::color_picker::Picker::Water(_)) && c.channel == 3
            });
            if click(world, &mut run.click, window, target) {
                run.step = DragAlpha;
            }
        }
        DragAlpha | Focus => {
            let Some(target) = visible(world, |field: &super::WaterNumericField| field.field == alpha) else { return Ok(false); };
            if world.get::<NumericInputScrubConfig>(target).is_none() { return Err("透明度未使用公共多功能输入框".into()); }
            if run.step == DragAlpha {
                if run.drag_frame == 0 && !sample(world).is_some_and(|(_, color, _)| (0.49..0.51).contains(&color.alpha)) { return Ok(false); }
                let origin = world.get::<UiGlobalTransform>(target).unwrap().translation.as_dvec2();
                if pointer_drag(world, window, origin, origin + bevy::math::DVec2::new(18.0, 0.0), &mut run.drag_frame) {
                    run.step = Focus;
                }
            } else if let Some((_, color, _)) = sample(world) && color.alpha > 0.51 {
                run.dragged_alpha = color.alpha;
                if click(world, &mut run.click, window, Some(target)) { run.step = Type; }
            }
        }
        Type => {
            let state = world.resource::<WaterPresetEditorState>();
            if state.active_field != Some(alpha) {
                return Ok(false);
            }
            // 公共控件的首字符覆盖原值，整个输入过程中不按回车。
            for (code, digit) in [
                (KeyCode::Digit0, "0"),
                (KeyCode::Period, "."),
                (KeyCode::Digit4, "4"),
                (KeyCode::Digit2, "2"),
            ] {
                let key = Key::Character(digit.into());
                window_event(
                    world,
                    KeyboardInput {
                        window,
                        key_code: code,
                        logical_key: key.clone(),
                        state: ButtonState::Pressed,
                        repeat: false,
                        text: Some(digit.into()),
                    },
                );
                key_state(world, window, code, key, ButtonState::Released);
            }
            run.step = Draft;
        }
        Draft => {
            let Some((camera, actual, phase)) = sample(world) else {
                return Ok(false);
            };
            if actual.alpha != 0.42 || actual.green != run.green {
                return Ok(false);
            }
            if Some(camera) != run.camera
                || phase != run.phase
                || world
                    .resource::<WaterPresetRegistry>()
                    .resolve("fixture-water")
                    .unwrap()
                    .base_color_srgba[3]
                    != 0.76
            {
                return Err("预览换了相机、暂停相位发生变化，或未保存值提前进入目录".into());
            }
            let dirty = world
                .query_filtered::<&Text, With<super::components::WaterDocumentBadge>>()
                .single(world)
                .ok();
            if !dirty.is_some_and(|label| label.as_str() == "未保存") {
                return Err("未提交数值的文档应显示未保存".into());
            }
            if let Some(pixels) = water_frame(world, run, "water-draft.png")? {
                run.changed_probes = run
                    .baseline
                    .iter()
                    .zip(&pixels)
                    .filter(|(a, b)| a.iter().zip(b.iter()).any(|(x, y)| x.abs_diff(*y) > 3))
                    .count();
                if run.changed_probes > pixels.len() / 2 {
                    run.step = Save;
                }
            }
        }
        Save => {
            let button = visible(world, |b: &SceneEditorActionButton| {
                b.0 == EditorAction::Save
            });
            if click(world, &mut run.click, window, button) {
                run.step = Adopted;
            }
        }
        Adopted => {
            let state = world.resource::<WaterPresetEditorState>();
            if state.busy()
                || !state
                    .active_draft(active)
                    .is_some_and(|d| !d.dirty() && d.descriptor.base_color_srgba[3] == 0.42)
                || !world
                    .resource::<WaterPresetRegistry>()
                    .resolve("fixture-water")
                    .is_some_and(|p| p.base_color_srgba[3] == 0.42)
            {
                return Ok(false);
            }
            let file = if run.reopen {
                "water-reopen.png"
            } else {
                "water-saved.png"
            };
            return Ok(water_frame(world, run, file)?.is_some());
        }
        FailureImage => unreachable!(),
    }
    Ok(false)
}
