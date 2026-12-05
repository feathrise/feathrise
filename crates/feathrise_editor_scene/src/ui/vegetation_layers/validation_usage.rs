//! 用真实预设按钮和结果行核对未保存更换、跨场景定位、树行高亮与撤销。

use super::{AUTUMN, NEIGHBOR, ORDINARY, Run, SCENE, TARGET, bindings_ready, select_layer};
use crate::{
    authoring::EditorAuthoringSession,
    components::SceneEditorLeftPanelScroll,
    resources::SceneEditorState,
    standalone::{preview_ready_for, request_open_scene},
    ui::{file_manager_validation::{click, visible}, list_layout::{physical_rect, visible_delta},
        scene_context_menu::{SceneObjectKey, SceneObjectRow},
        scene_motion::validation::{request_screenshot, screenshot_result}, scene_sidebar::tree_row_colors,
        sidebars::{EditorLeftSidebarTab, EditorSidebarTab, SceneEditorSidebarState, SceneEditorSidebarTabButton},
        vegetation_preset_editor::{PresetEditorAction, PresetEditorButton, usage_checked_count, usage_list_open, usage_probe}},
    viewport::{LayerCandidateState, LayerTarget},
};
use bevy::prelude::*;
use feathrise_editor_ui::UiInteraction;
use feathrise_scene_content::VegetationPresetRegistry;
use serde_json::json;

pub const EMPTY_SCENE: &str = "M1-VEGETATION-EMPTY";

#[derive(Clone, Copy, Debug)]
pub(super) enum Phase { Before, Ordinary, Autumn, Undone }

impl Phase {
    fn preset(self) -> &'static str { if matches!(self, Self::Autumn) { AUTUMN } else { ORDINARY } }
    fn layer(self) -> &'static str { match self { Self::Before | Self::Ordinary => NEIGHBOR, _ => TARGET } }
}

#[derive(Clone, Copy, Debug)]
pub(super) enum Step {
    Tool(Phase), Preset(Phase), Open(Phase), Results(Phase), Listed, Check(usize), Checked, Batch,
    Locate(Phase), Located(Phase), Park, Away, Returned,
}

pub(super) fn advance(world: &mut World, run: &mut Run, window: Entity, step: Step) -> Result<(), String> {
    let next = match step {
        Step::Tool(phase) => {
            let tab = EditorLeftSidebarTab::Vegetation;
            let ready = world.resource::<SceneEditorSidebarState>().tool_page_visible(tab);
            if !ready {
                let target = visible(world, |button: &SceneEditorSidebarTabButton| button.0 == EditorSidebarTab::Left(tab));
                if !click(world, &mut run.pending, window, target) { return Ok(()); }
            }
            Step::Preset(phase)
        }
        Step::Preset(phase) => {
            if world.resource::<SceneEditorState>().vegetation_selected_preset_id.as_deref() != Some(phase.preset()) {
                let index = world.resource::<VegetationPresetRegistry>().presets().iter().position(|preset| preset.id == phase.preset())
                    .ok_or("夹具缺少用于查看位置的预设")?;
                let target = visible(world, |button: &PresetEditorButton| button.0 == PresetEditorAction::SelectCatalogPreset(index));
                if !click(world, &mut run.pending, window, target) { return Ok(()); }
            }
            Step::Open(phase)
        }
        Step::Open(phase) => {
            if matches!(phase, Phase::Undone) && !bindings_ready(world, run, false)? { return Ok(()); }
            if !usage_list_open(world) {
                let target = visible(world, |button: &PresetEditorButton| button.0 == PresetEditorAction::ViewUsages);
                if !click(world, &mut run.pending, window, target) { return Ok(()); }
            }
            Step::Results(phase)
        }
        Step::Results(phase) => {
            let Some((actual, _)) = usage_probe(world, phase.preset(), None)? else { return Ok(()); };
            let layers: &[&str] = match (phase, run.batch) {
                (Phase::Ordinary, true) => &[],
                (Phase::Ordinary, false) => &[NEIGHBOR],
                (Phase::Autumn, false) => &[TARGET],
                _ => &[TARGET, NEIGHBOR],
            };
            let expected: Vec<_> = layers.iter().map(|layer| format!("{SCENE}/{}/{layer}", run.terrain.as_str())).collect();
            if actual != expected { return Err(format!("{phase:?} 使用位置应为 {expected:?}，实际 {actual:?}")); }
            run.usages.insert(format!("{phase:?}"), json!(actual));
            if run.batch && matches!(phase, Phase::Ordinary) {
                Step::Preset(Phase::Autumn)
            } else if run.batch && matches!(phase, Phase::Before) {
                Step::Check(0)
            } else if matches!(phase, Phase::Before) {
                request_screenshot(world, run.output.join("usage-list.png"));
                Step::Listed
            } else { Step::Locate(phase) }
        }
        Step::Listed => {
            let Some(result) = screenshot_result(world) else { return Ok(()); };
            result?;
            Step::Locate(Phase::Before)
        }
        Step::Check(index) => {
            let layer = [TARGET, NEIGHBOR][index];
            let button = usage_probe(world, ORDINARY, Some((layer, true)))?.and_then(|(_, button)| button);
            if !click(world, &mut run.pending, window, button) { return Ok(()); }
            if index == 0 {
                Step::Check(1)
            } else {
                Step::Checked
            }
        }
        Step::Checked => {
            if usage_checked_count(world) != 2 || !super::gpu_preview_ready(world, run, false) { return Ok(()); }
            request_screenshot(world, run.output.join("usage-checked.png"));
            Step::Batch
        }
        Step::Batch => {
            if let Some(result) = screenshot_result(world) { result?; }
            if !run.output.join("usage-checked.png").is_file() { return Ok(()); }
            let button = visible(world, |button: &PresetEditorButton| button.0 == PresetEditorAction::BatchChangeUsages);
            if !click(world, &mut run.pending, window, button) { return Ok(()); }
            run.step = super::Step::Choose;
            return Ok(());
        }
        Step::Locate(phase) => {
            let target = usage_probe(world, phase.preset(), Some((phase.layer(), false)))?.and_then(|(_, target)| target);
            if !click(world, &mut run.pending, window, target) { return Ok(()); }
            Step::Located(phase)
        }
        Step::Located(phase) => {
            if !highlighted(world, run, phase.layer()) { return Ok(()); }
            run.usages.insert(format!("{phase:?}_highlight"), json!(phase.layer()));
            match phase {
                Phase::Before => {
                    select_layer(world, &run.terrain)?;
                    run.step = super::Step::Begin;
                    return Ok(());
                }
                Phase::Ordinary => Step::Park,
                Phase::Autumn => {
                    if !world.resource::<SceneEditorState>().dirty || !bindings_ready(world, run, true)? { return Ok(()); }
                    request_screenshot(world, run.output.join("usage-selected.png"));
                    Step::Returned
                }
                Phase::Undone => {
                    run.step = super::Step::Redo;
                    return Ok(());
                }
            }
        }
        Step::Park => {
            request_open_scene(world, EMPTY_SCENE)?;
            Step::Away
        }
        Step::Away => {
            if !preview_ready_for(world, EMPTY_SCENE) { return Ok(()); }
            run.usages.insert("parked_at".into(), json!(EMPTY_SCENE));
            Step::Tool(Phase::Autumn)
        }
        Step::Returned => {
            let Some(result) = screenshot_result(world) else { return Ok(()); };
            result?;
            run.step = super::Step::Undo;
            return Ok(());
        }
    };
    run.step = super::Step::Usage(next);
    Ok(())
}

/// 同时核对实际作者选择、生产行高亮和布局裁切；只打开正确场景不能通过验收。
fn highlighted(world: &mut World, run: &Run, id: &str) -> bool {
    let Some(draft) = world.resource::<EditorAuthoringSession>().draft.as_ref() else { return false; };
    let candidates = world.resource::<LayerCandidateState>();
    if draft.scene_id.as_str() != SCENE || !candidates.author_canvas_matches(draft)
        || !matches!(&candidates.selected, Some(LayerTarget::Vegetation(layer)) if layer == id) { return false; }
    let Some(entity) = visible(world, |row: &SceneObjectRow| row.0.as_ref().is_some_and(|row|
        row.scene_id.as_str() == SCENE && matches!(&row.key, SceneObjectKey::Vegetation { id: layer, terrain: Some(terrain), output: false, .. }
            if layer == id && terrain == &run.terrain))) else { return false; };
    let (fill, outline) = tree_row_colors(true, false, UiInteraction::None);
    if world.get::<BackgroundColor>(entity) != Some(&BackgroundColor(fill)) || world.get::<BorderColor>(entity) != Some(&outline) {
        return false;
    }
    let scroll = std::iter::successors(Some(entity), |entity| world.get::<ChildOf>(*entity).map(ChildOf::parent))
        .find(|entity| world.get::<SceneEditorLeftPanelScroll>(*entity).is_some());
    let rect = |entity| Some(physical_rect(world.get::<ComputedNode>(entity)?, world.get::<UiGlobalTransform>(entity)?));
    scroll.and_then(rect).zip(rect(entity)).is_some_and(|(scroll, row)| visible_delta(scroll, row).abs() < 1.)
}
