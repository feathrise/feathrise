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

const PRESET_ID: &str = "wet_soil";
const OPEN_SCREENSHOT: &str = "scene-tree-surface-preset.png";
const BRUSH_REFERENCE: &str = "surface-preset-brush-reference.png";

pub(super) fn live_sample_meters(world: &World, tab: u64) -> Option<f32> {
    Some(sample::live_layer(world, tab)?.tile_meters)
}

#[derive(Clone, Copy, Debug)]
enum Stage {
    Click(u8),
    Open,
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
}

impl PresetValidation {
    pub(super) fn new(selection: Value) -> Self {
        Self { selection, view: None, step: Stage::Click(0), controls: None,
            reference_capture: sample::Capture::default() }
    }

    pub(super) fn stage(&self) -> String {
        self.controls.as_ref().map_or_else(|| format!("{:?}", self.step), |controls| controls.stage())
    }

    pub(super) fn advance(&mut self, world: &mut World) -> Result<Option<Value>, String> {
        self.step = match self.step {
            Stage::Click(frame) => {
                let Some(button) = layer_edit_button(world) else { return Ok(None); };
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
                    .map_or(Stage::Open, Stage::Click)
            }
            Stage::Open => {
                let PresetWorkspaceTab::Surface(id) = world.resource::<VegetationPresetEditorState>().workspace.active_tab
                else { return Ok(None); };
                let tabs = &world.resource::<SurfacePresetEditorState>().tabs;
                if !matches!(tabs.as_slice(), [tab] if tab.id == id && tab.draft.descriptor.id == PRESET_ID) {
                    return Err("地表作者层打开的标签与实际引用预设不符".into());
                }
                self.controls = Some(controls::Validation::new(&tabs[0])?);
                Stage::Controls(id)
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
        Ok(self.reference_capture.drive(world, id, layer, &sources, BRUSH_REFERENCE, None)?
            .map(|readback| json!({"preset": recipe, "capture": readback.proof()})))
    }
}

fn layer_edit_button(world: &mut World) -> Option<Entity> {
    world.query_filtered::<(Entity, &SurfacePresetButton), Without<InteractionDisabled>>()
        .iter(world).find_map(|(entity, button)| (button.0 == SurfacePresetAction::EditLayerPreset).then_some(entity))
}

fn shows_catalog_label(world: &World, button: Entity) -> bool {
    let Some(parent) = world.get::<ChildOf>(button) else { return false; };
    let Some(preset) = world.resource::<SurfacePresetRegistry>().resolve(PRESET_ID) else { return false; };
    world.get::<Children>(parent.parent()).is_some_and(|children| children.iter().any(|entity| {
        world.get::<Text>(entity).is_some_and(|text| text.as_str() == preset.label)
            && ui_visible(world, entity)
    }))
}
