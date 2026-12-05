//! 地表作者层的预设直达窗口验收，复用场景树点击、属性滚动和主窗口截图。

#[path = "surface_preset_controls.rs"]
mod controls;
#[path = "surface_preset_sample.rs"]
mod sample;

use super::super::{StartupScreenshot, click_control, request_screenshot, ui_visible};
use crate::{
    resources::{SceneEditorState, SceneEditorViewportState},
    standalone::validation_fixture::reveal_property_control,
    types::EditorTool,
    ui::vegetation_preset_editor::VegetationPresetEditorState,
};
use bevy::{prelude::*, tasks::futures::check_ready, ui::InteractionDisabled};
use feathrise_editor_core::PresetWorkspaceTab;
use feathrise_editor_surface_model::{
    SurfacePresetEditorState, components::SurfacePresetButton, types::SurfacePresetAction,
};
use feathrise_scene_content::SurfacePresetRegistry;
use serde_json::{Value, json};
use std::time::Instant;

const PRESET_ID: &str = "wet_soil";
const OPEN_SCREENSHOT: &str = "scene-tree-surface-preset.png";
const FIRST_SAMPLE: &str = "surface-preset-first-textured-frame.png";
const CONFIRMED_SAMPLE: &str = "surface-preset-confirmed-frame.png";
const BRUSH_REFERENCE: &str = "surface-preset-brush-reference.png";

pub(super) fn live_sample_meters(world: &World, tab: u64) -> Option<f32> {
    Some(sample::live_layer(world, tab)?.tile_meters)
}

#[derive(Clone, Copy, Debug)]
enum Stage {
    Click(u8),
    Open(Option<Instant>),
    InitialSample(u64),
    CloseInitial(u64, u8),
    ReturnInitial,
    Controls(u64),
    Screenshot(u64),
    Done,
}

#[derive(PartialEq)]
struct SceneView {
    camera: Entity,
    transform: Transform,
    orbit: [f32; 6],
    orthographic: bool,
    tool: EditorTool,
    brush_radius: f32,
    brush_strength: f32,
}

impl SceneView {
    fn active(world: &World) -> Option<Self> {
        let view = world.resource::<SceneEditorViewportState>();
        let editor = world.resource::<SceneEditorState>();
        let [x, y, z] = view.center.to_array();
        world.get::<Camera>(view.camera)?.is_active.then_some(Self {
            camera: view.camera,
            transform: *world.get::<Transform>(view.camera)?,
            orbit: [x, y, z, view.extent, view.yaw, view.pitch],
            orthographic: editor.orthographic,
            tool: editor.tool,
            brush_radius: editor.brush_radius,
            brush_strength: editor.brush_strength,
        })
    }
}

pub(super) struct PresetValidation {
    selection: Value,
    view: Option<SceneView>,
    step: Stage,
    controls: Option<controls::Validation>,
    reference_capture: sample::Capture,
    measure_open: bool,
    initial_sample: Option<OpenTiming>,
}

struct OpenTiming {
    clicked: Instant,
    opened: Instant,
    bound: Option<Instant>,
    first_sample: Option<sample::Readback>,
    layer: sample::LayerValues,
    sources: [Option<String>; 3],
}

impl PresetValidation {
    pub(super) fn new(selection: Value, measure_open: bool) -> Self {
        Self { selection, view: None, step: Stage::Click(0), controls: None,
            reference_capture: sample::Capture::default(), measure_open, initial_sample: None }
    }

    pub(super) fn stage(&self) -> String {
        self.controls.as_ref().map_or_else(|| format!("{:?}", self.step), |controls| controls.stage())
    }

    pub(super) fn advance(&mut self, world: &mut World) -> Result<Option<Value>, String> {
        self.step = match self.step {
            Stage::Click(frame) => {
                let Some(button) = preset_button(world, SurfacePresetAction::EditLayerPreset) else { return Ok(None); };
                if !ui_visible(world, button) {
                    reveal_property_control(world, button)?;
                    return Ok(None);
                }
                if frame == 0 {
                    let Some(view) = SceneView::active(world) else { return Ok(None); };
                    if !shows_catalog_label(world, button) { return Ok(None); }
                    self.view = Some(view);
                }
                click_control(world, button, frame)?.filter(|frame| *frame < 3)
                    .map_or_else(|| Stage::Open(self.measure_open.then(Instant::now)), Stage::Click)
            }
            Stage::Open(clicked) => {
                let PresetWorkspaceTab::Surface(id) = world.resource::<VegetationPresetEditorState>().workspace.active_tab
                else { return Ok(None); };
                let tabs = &world.resource::<SurfacePresetEditorState>().tabs;
                if !matches!(tabs.as_slice(), [tab] if tab.id == id && tab.draft.descriptor.id == PRESET_ID) {
                    return Err("地表作者层打开的标签与实际引用预设不符".into());
                }
                if let Some(clicked) = clicked {
                    let descriptor = &tabs[0].draft.descriptor;
                    self.initial_sample = Some(OpenTiming {
                        clicked, opened: Instant::now(), bound: None, first_sample: None,
                        layer: sample::LayerValues {
                            tile_meters: descriptor.tile_meters,
                            projection: descriptor.projection.code() as f32,
                        },
                        sources: [descriptor.base_color_texture_path.clone(),
                            descriptor.normal_texture_path.clone(), descriptor.arm_height_texture_path.clone()],
                    });
                    Stage::InitialSample(id)
                } else {
                    self.controls = Some(controls::Validation::new(&tabs[0])?);
                    Stage::Controls(id)
                }
            }
            Stage::InitialSample(id) => {
                let timing = self.initial_sample.as_mut().expect("已记录预设打开时点");
                if timing.bound.is_none() && sample::sources_current(world, id, &timing.sources)
                    && sample::live_layer(world, id) == Some(timing.layer)
                {
                    timing.bound = Some(Instant::now());
                }
                // 首帧可来自已保存数组。平地和陡坡必须先通过实际像素验证，再核对源图签名已完成后的画面。
                let Some(first) = timing.first_sample.as_ref() else {
                    timing.first_sample = self.reference_capture.drive(
                        world, id, timing.layer, sample::Candidate::WetSoil(None, None), FIRST_SAMPLE,
                    )?;
                    return Ok(None);
                };
                let Some(bound) = timing.bound else { return Ok(None); };
                let Some(confirmed) = self.reference_capture.drive(
                    world, id, timing.layer, sample::Candidate::WetSoil(Some(&timing.sources), None), CONFIRMED_SAMPLE,
                )?
                else { return Ok(None); };
                let ms = |later: Instant, earlier: Instant| (later - earlier).as_secs_f64() * 1000.0;
                self.selection["preset_open_timing"] = json!({
                    "tab_id": id, "sources": timing.sources, "tile_meters": timing.layer.tile_meters,
                    "projection": timing.layer.projection,
                    "click_to_open_ms": ms(timing.opened, timing.clicked),
                    "open_to_bound_ms": ms(bound, timing.opened),
                    "open_to_gpu_readback_ms": ms(first.observed_at, timing.opened),
                    "click_to_gpu_readback_ms": ms(first.observed_at, timing.clicked),
                    "open_to_confirmed_gpu_readback_ms": ms(confirmed.observed_at, timing.opened),
                    "textured_before_source_confirmation": first.observed_at < bound,
                    "capture": first.proof(),
                    "confirmed_capture": confirmed.proof(),
                });
                Stage::CloseInitial(id, 0)
            }
            Stage::CloseInitial(id, frame) => {
                // 宿主通用退出回执需要场景相机恢复。截图已完成，此处只关闭未修改的标签。
                if world.resource::<VegetationPresetEditorState>().workspace.active_tab == PresetWorkspaceTab::Scene {
                    Stage::ReturnInitial
                } else {
                    let Some(button) = preset_button(world, SurfacePresetAction::CloseTab(id)) else { return Ok(None); };
                    click_control(world, button, frame)?.filter(|frame| *frame < 3)
                        .map_or(Stage::ReturnInitial, |next| Stage::CloseInitial(id, next))
                }
            }
            Stage::ReturnInitial => {
                if !self.returned(world)? { return Ok(None); }
                self.step = Stage::Done;
                return Ok(Some(self.selection.clone()));
            }
            Stage::Controls(id) => {
                let controls = self.controls.as_mut().expect("已绑定当前地表标签");
                if !controls.advance(world, id)? { return Ok(None); }
                self.selection["preset_controls"] = controls.proof();
                self.controls = None;
                request_screenshot(world, OPEN_SCREENSHOT)?;
                Stage::Screenshot(id)
            }
            Stage::Screenshot(tab_id) => {
                let Some(result) = world.get_resource_mut::<StartupScreenshot>()
                    .and_then(|mut capture| check_ready(&mut capture.0)) else { return Ok(None); };
                result?;
                world.remove_resource::<StartupScreenshot>();
                self.step = Stage::Done;
                self.selection["preset_link"] = json!({"tab_id": tab_id, "screenshot": OPEN_SCREENSHOT});
                return Ok(Some(self.selection.clone()));
            }
            Stage::Done => return Ok(None),
        };
        Ok(None)
    }

    pub(super) fn returned(&self, world: &World) -> Result<bool, String> {
        if world.resource::<VegetationPresetEditorState>().workspace.active_tab != PresetWorkspaceTab::Scene {
            return Ok(false);
        }
        let Some(view) = SceneView::active(world) else { return Ok(false); };
        if self.view.as_ref() != Some(&view) {
            return Err("关闭地表预设后没有保留原场景相机和笔刷上下文".into());
        }
        Ok(true)
    }

    pub(super) fn brush_reference(&mut self, world: &mut World, id: u64) -> Result<Option<Value>, String> {
        let state = world.resource::<SurfacePresetEditorState>();
        let descriptor = &state.tabs.iter().find(|tab| tab.id == id)
            .ok_or("实刷对照前预设标签已关闭")?.draft.descriptor;
        let sources = [descriptor.base_color_texture_path.clone(), descriptor.normal_texture_path.clone(),
            descriptor.arm_height_texture_path.clone()];
        let layer = sample::LayerValues {
            tile_meters: descriptor.tile_meters, projection: descriptor.projection.code() as f32,
        };
        let recipe = json!({"preset_id": descriptor.id, "projection": descriptor.projection,
            "tile_meters": descriptor.tile_meters, "sources": sources});
        // 等真正画出最终米数，后续场景必须消费与这张样面相同的已保存配方。
        Ok(self.reference_capture.drive(world, id, layer, sample::Candidate::Bound(&sources, None), BRUSH_REFERENCE)?
            .map(|readback| json!({"preset": recipe, "capture": readback.proof()})))
    }
}

fn preset_button(world: &mut World, action: SurfacePresetAction) -> Option<Entity> {
    world.query_filtered::<(Entity, &SurfacePresetButton), Without<InteractionDisabled>>()
        .iter(world).find_map(|(entity, button)| (button.0 == action).then_some(entity))
}

fn shows_catalog_label(world: &World, button: Entity) -> bool {
    let Some(parent) = world.get::<ChildOf>(button) else { return false; };
    let Some(preset) = world.resource::<SurfacePresetRegistry>().resolve(PRESET_ID) else { return false; };
    world.get::<Children>(parent.parent()).is_some_and(|children| children.iter().any(|entity| {
        world.get::<Text>(entity).is_some_and(|text| text.as_str() == preset.label)
            && ui_visible(world, entity)
    }))
}
