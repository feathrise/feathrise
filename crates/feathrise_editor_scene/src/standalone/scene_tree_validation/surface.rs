//! 地表作者层实窗验收。冷树行和右侧属性通过原选择验证，叶行控制通过实际窗口按钮验证。

use crate::ui::scene_context_menu::SceneObjectAccess;
#[path = "surface_preset.rs"]
mod preset;

use super::{PRIVATE_TERRAIN, StartupScreenshot, click_control, open_scene_tree, request_screenshot,
    reveal_tree_entity, row_has_icon, ui_visible};
use crate::{
    authoring::{EditorAuthoringSession, layer_categories},
    game_authoring::scene_api::validation::{check_surface_startup_before_open, require_clean_surface_startup},
    resources::SceneEditorState,
    standalone::scene_format_validation::action_button,
    types::EditorAction,
    ui::{
        scene_context_menu::{SceneObjectKey, SceneObjectRow, SceneObjectTarget},
        scene_inspector::{SelectedToolProperties, SelectedToolPropertiesKind},
        scene_layers::{LayerCategoryVisibility, SurfaceRowToggle},
        scene_sidebar::TreeRowToggle,
        surface_layers::visible_layer_text,
        file_manager_validation::click as click_window_control,
    },
    viewport::{LayerCandidateState, LayerTarget, modes::{ViewportMode, ViewportModeState}},
};
use bevy::{prelude::*, tasks::futures::check_ready, ui::InteractionDisabled, window::PrimaryWindow};
use feathrise_editor_ui::{EditorButtonClick, UiInteraction};
use serde_json::{Value, json};
use std::{mem, sync::Arc};

#[derive(Default)]
pub struct SurfaceTreeStartup {
    click: Option<TreeRowClick>,
    preset: Option<preset::PresetValidation>,
    mode: StartupMode,
    measure_preset_open: bool,
    waiting_for: &'static str,
}

#[derive(Default, PartialEq, Eq)]
enum StartupMode { #[default] Select, Buttons, Reopen, Preset }

struct TreeRowClick {
    entity: Entity,
    target: SceneObjectTarget,
    label: String,
    pointer: Option<(Entity, bool)>,
    released: bool,
    toggles: Option<ToggleValidation>,
}

impl SurfaceTreeStartup {
    pub fn with_toggles() -> Self {
        Self { mode: StartupMode::Buttons, ..default() }
    }

    pub fn reopen() -> Self {
        Self { mode: StartupMode::Reopen, ..default() }
    }

    pub fn with_preset(measure_preset_open: bool) -> Self {
        Self { mode: StartupMode::Preset, measure_preset_open, ..default() }
    }

    /// 读活动样面实际材质层表，供鼠标释放前核对数值拖动。
    pub fn live_preset_tile_meters(&self, world: &World, tab: u64) -> Option<f32> {
        (self.mode == StartupMode::Preset).then(|| preset::live_sample_meters(world, tab)).flatten()
    }

    pub fn capture_preset_brush_reference(&mut self, world: &mut World, tab: u64) -> Result<Option<Value>, String> {
        self.preset.as_mut().ok_or("实刷对照前尚未确认打开预设")?.brush_reference(world, tab)
    }

    pub fn diagnostic(&self, world: &World) -> String {
        if let Some(preset) = &self.preset {
            return format!("预设直达 {}。{}", preset.stage(), world.resource::<SceneEditorState>().status);
        }
        let stage = match &self.click {
            Some(click) => click.toggles.as_ref().map_or_else(
                || format!("{}，地表树行光标 {:?}、控件 {:?}、释放 {}、右侧表单",
                    self.waiting_for, click.pointer, world.get::<UiInteraction>(click.entity), click.released),
                |toggles| format!("行尾按钮 {:?}", toggles.step)),
            None => self.waiting_for.into(),
        };
        format!("{stage}。{}", world.resource::<SceneEditorState>().status)
    }

    pub fn advance(&mut self, world: &mut World) -> Result<Option<Value>, String> {
        if let Some(preset) = self.preset.as_mut() {
            return preset.advance(world);
        }
        if let Some(click) = self.click.as_mut() {
            if !click.released {
                let (window, focused) = world.query_filtered::<(Entity, &Window), With<PrimaryWindow>>()
                    .single(world).map(|(entity, state)| (entity, state.focused))
                    .map_err(|_| "没有地表树行验收窗口")?;
                self.waiting_for = if focused { "等待实际树行命中" } else { "等待验收窗口焦点" };
                let current = world.get::<SceneObjectRow>(click.entity).and_then(|row| row.0.as_ref());
                if current != Some(&click.target) {
                    click_window_control(world, &mut click.pointer, window, None);
                    self.click = None; // 树行复用可能更换身份，重新定位原冷态作者层。
                    return Ok(None);
                }
                // 冷态行完成真实拾取和按压后再释放，不能按固定帧数跳过未命中的点击。
                click.released = click_window_control(world, &mut click.pointer, window, focused.then_some(click.entity));
                return Ok(None);
            }
            if let Some(toggles) = click.toggles.as_mut() {
                return toggles.advance(world, &click.target);
            }
            let proof = observe_selection(world, click)?;
            if self.mode == StartupMode::Select { return Ok(proof); }
            if let Some(mut proof) = proof {
                if self.mode == StartupMode::Preset {
                    proof["tree_input"] = json!("editor_button_click");
                    self.preset = Some(preset::PresetValidation::new(proof, self.measure_preset_open));
                } else {
                    click.toggles = Some(ToggleValidation::begin(world, proof)?);
                }
            }
            return Ok(None);
        }
        self.waiting_for = "打开场景树";
        if !open_scene_tree(world)? {
            return Ok(None);
        }
        // 展开场景树后再次确认仍未载入，避免把打开导航自动选中误当成冷态树直选。
        check_surface_startup_before_open(world)?;
        self.waiting_for = "读取冷态地表树行";
        let mut rows = world.query::<(Entity, &SceneObjectRow)>();
        let session = require_clean_surface_startup(world)?;
        let editor = world.resource::<SceneEditorState>();
        let found = rows.iter(world).find_map(|(entity, row)| {
            let target = row.0.as_ref()?;
            (matches!(&target.key, SceneObjectKey::Surface { index: 0, terrain: Some(terrain), cold: Some(_), .. }
                if terrain.as_str() == PRIVATE_TERRAIN) && target.current(editor, session))
                .then(|| (entity, target.clone()))
        });
        let Some((entity, target)) = found else { return Ok(None); };
        self.waiting_for = "等待湿泥树行及标签布局";
        if reveal_tree_entity(world, entity).is_none() {
            return Ok(None);
        }
        let Some(label) = world.query::<&Children>().query(world).iter_descendants(entity)
            .filter(|&child| ui_visible(world, child))
            .find_map(|child| world.get::<Text>(child).filter(|text| text.as_str().contains("湿泥")))
        else { return Ok(None); };
        let label = label.0.clone();
        if self.mode == StartupMode::Reopen {
            self.waiting_for = "读取重开后的冷态图标和保存值";
            return observe_reopen(world, &target, label);
        }
        let released = self.mode == StartupMode::Preset;
        if released {
            // 本专项用真实行的公共点击回执验证路由，避免相邻工作树取得桌面焦点时丢失内部释放。
            world.entity_mut(entity).insert(EditorButtonClick::triggered());
        }
        self.click = Some(TreeRowClick { entity, target, label, pointer: None, released, toggles: None });
        Ok(None)
    }

    /// 由宿主完成原数字编辑、公共保存和关闭后，复查原场景工具上下文及实际视口。
    pub fn observe_preset_return(&self, world: &mut World) -> Result<Option<Value>, String> {
        let preset = self.preset.as_ref().ok_or("预设直达尚未确认打开")?;
        if !preset.returned(world)? {
            return Ok(None);
        }
        let click = self.click.as_ref().ok_or("预设直达缺少原选中树行")?;
        observe_selection(world, click).map(|proof| proof.map(|mut proof| {
            proof["same_scene_camera_and_brush"] = json!(true);
            proof
        }))
    }
}

const TOGGLE_SCREENSHOT: &str = "scene-tree-surface-layer-toggles.png";
type ToggleState = (bool, bool, bool); // 参与、编辑器隐藏、锁定。
type HistoryState = (u64, usize, usize); // 作者修订增量、撤销数、重做数。

#[derive(Clone, Copy)]
enum Trigger { Row(TreeRowToggle), Toolbar(EditorAction, TreeRowToggle) }

use TreeRowToggle::{Lock, Participation, Visibility};
const CHECKS: [(Trigger, ToggleState, HistoryState, &str, &str); 9] = [
    (Trigger::Row(Visibility), (true, true, false), (0, 0, 0), "hidden", "hide"),
    (Trigger::Row(Participation), (false, true, false), (1, 1, 0), "disabled", "disable"),
    (Trigger::Row(Lock), (false, true, true), (2, 2, 0), "locked", "lock"),
    (Trigger::Toolbar(EditorAction::Undo, Lock), (false, true, false), (3, 1, 1), "unlocked", "undo_lock"),
    (Trigger::Toolbar(EditorAction::Undo, Participation), (true, true, false), (4, 0, 2), "enabled", "undo_disable"),
    (Trigger::Row(Visibility), (true, false, false), (4, 0, 2), "visible", "show"),
    (Trigger::Row(Visibility), (true, true, false), (4, 0, 2), "hidden", "hide_again"),
    (Trigger::Toolbar(EditorAction::Redo, Participation), (false, true, false), (5, 1, 1), "disabled", "redo_disable"),
    (Trigger::Toolbar(EditorAction::Redo, Lock), (false, true, true), (6, 2, 0), "locked", "redo_lock"),
];

#[derive(Clone, Copy, Debug)]
enum ToggleStep { Click(usize, u8), Verify(usize), Screenshot, Save(u8), Saved }

struct ToggleValidation {
    step: ToggleStep,
    revision: u64,
    surface_revision: u64,
    save_sequence: u64,
    indices: Arc<Vec<u8>>,
    weights: Arc<Vec<u8>>,
    proof: Value,
    events: Vec<Value>,
}

impl ToggleValidation {
    fn begin(world: &World, proof: Value) -> Result<Self, String> {
        let session = require_clean_surface_startup(world)?;
        let draft = session.draft.as_ref().ok_or("地表树行按钮验收缺少草稿")?;
        if !layer_categories::surface_layer_supported(draft) {
            return Err("地表树行按钮验收需要支持地表状态的 SDK".into());
        }
        Ok(Self {
            step: ToggleStep::Click(0, 0), revision: session.revision, surface_revision: session.surface_revision,
            save_sequence: session.successful_save_sequence,
            indices: draft.surface_indices.clone().ok_or("地表树行按钮验收缺少索引源")?,
            weights: draft.surface_weights.clone().ok_or("地表树行按钮验收缺少权重源")?,
            proof, events: Vec::with_capacity(CHECKS.len()),
        })
    }

    fn advance(&mut self, world: &mut World, target: &SceneObjectTarget) -> Result<Option<Value>, String> {
        self.step = match self.step {
            ToggleStep::Click(index, frame) => {
                if index == 0 && frame == 0 && !initial_layout(world, target) { return Ok(None); }
                let control = match CHECKS[index].0 {
                    Trigger::Row(toggle) => toggle_button(world, target, toggle),
                    Trigger::Toolbar(action, _) => action_button(world, action),
                };
                let Some(control) = control.filter(|entity| ui_visible(world, *entity)
                    && world.get::<InteractionDisabled>(*entity).is_none()) else { return Ok(None); };
                // 释放后立即等待回执，撤销或重做栈清空时原按钮会被禁用。
                click_control(world, control, frame)?.filter(|frame| *frame < 3)
                    .map_or(ToggleStep::Verify(index), |frame| ToggleStep::Click(index, frame))
            }
            ToggleStep::Verify(index) => {
                if !self.verify(world, target, index)? { return Ok(None); }
                if index == 2 {
                    request_screenshot(world, TOGGLE_SCREENSHOT)?;
                    ToggleStep::Screenshot
                } else if index + 1 == CHECKS.len() {
                    // 保存后的热交接会刷新历史基线。先用原按钮验证历史，再留出落盘状态供独立进程回读。
                    ToggleStep::Save(0)
                } else {
                    ToggleStep::Click(index + 1, 0)
                }
            }
            ToggleStep::Screenshot => {
                let Some(result) = world.get_resource_mut::<StartupScreenshot>()
                    .and_then(|mut capture| check_ready(&mut capture.0)) else { return Ok(None); };
                result?;
                world.remove_resource::<StartupScreenshot>();
                ToggleStep::Click(3, 0)
            }
            ToggleStep::Save(frame) => {
                let Some(control) = action_button(world, EditorAction::Save).filter(|&entity| ui_visible(world, entity))
                else { return Ok(None); };
                click_control(world, control, frame)?.filter(|frame| *frame < 3)
                    .map_or(ToggleStep::Saved, ToggleStep::Save)
            }
            ToggleStep::Saved => {
                let session = world.resource::<EditorAuthoringSession>();
                if session.saving || session.successful_save_sequence == self.save_sequence { return Ok(None); }
                let (_, _, (final_revision, ..), _, _) = CHECKS[CHECKS.len() - 1];
                if session.successful_save_sequence != self.save_sequence.wrapping_add(1)
                    || session.revision != self.revision.wrapping_add(final_revision)
                    || world.resource::<SceneEditorState>().dirty
                { return Err("地表按钮公共保存回执未对应验收的最后一次重做".into()); }
                self.proof["scene_save"] = json!({"sequence": session.successful_save_sequence, "revision": session.revision});
                self.proof["row_toggles"] = json!({
                    "events": self.events, "original_author_pixels_preserved": true,
                    "original_selection_preserved": true, "screenshot": TOGGLE_SCREENSHOT,
                });
                return Ok(Some(mem::take(&mut self.proof)));
            }
        };
        Ok(None)
    }

    fn verify(&mut self, world: &mut World, target: &SceneObjectTarget, step: usize) -> Result<bool, String> {
        let (trigger, expected, (revision, undo, redo), icon, label) = CHECKS[step];
        let SceneObjectKey::Surface { index, id, terrain: Some(terrain), .. } = &target.key else {
            return Err("地表按钮没有稳定网格与图层身份".into());
        };
        let session = world.resource::<EditorAuthoringSession>();
        let draft = session.draft.as_ref().ok_or("地表按钮操作后缺少草稿")?;
        let (enabled, locked) = layer_categories::surface_layer_state(draft, Some(terrain), id);
        let hidden = world.resource::<LayerCategoryVisibility>().surface_hidden(&draft.scene_id, Some(terrain), id);
        if (enabled, hidden, locked) != expected { return Ok(false); }
        let selection = world.resource::<LayerCandidateState>();
        if draft.scene_id != target.scene_id || !selection.author_canvas_matches(draft)
            || !matches!(selection.selected.as_ref(), Some(LayerTarget::Surface(selected)) if selected == id)
            || world.resource::<SceneEditorState>().selected_surface_layer != *index
            || world.resource::<ViewportModeState>().mode != ViewportMode::Select
        { return Err(format!("地表按钮 {label} 改动了原画布或选择")); }
        if session.revision != self.revision.wrapping_add(revision) || session.undo.len() != undo || session.redo.len() != redo {
            return Err(format!("地表按钮 {label} 的作者修订或历史不符合预期"));
        }
        // 同一份索引与权重缓冲始终保留，元数据修改及撤销无需重建或覆盖作者像素。
        if session.surface_revision != self.surface_revision
            || !draft.surface_indices.as_ref().is_some_and(|value| Arc::ptr_eq(value, &self.indices))
            || !draft.surface_weights.as_ref().is_some_and(|value| Arc::ptr_eq(value, &self.weights))
        { return Err(format!("地表按钮 {label} 改动了作者像素")); }
        let toggle = match trigger { Trigger::Row(toggle) | Trigger::Toolbar(_, toggle) => toggle };
        let Some(control) = toggle_button(world, target, toggle) else { return Ok(false); };
        let Some(participation) = toggle_button(world, target, Participation) else { return Ok(false); };
        if !row_has_icon(world, control, &format!("icons/editor/mesh_{icon}.png"))
            || world.get::<InteractionDisabled>(participation).is_some() != locked
        { return Ok(false); }
        self.events.push(json!({"action": label, "enabled": enabled, "hidden": hidden, "locked": locked,
            "revision_delta": revision, "undo": undo, "redo": redo}));
        Ok(true)
    }
}

fn toggle_button(world: &mut World, target: &SceneObjectTarget, action: TreeRowToggle) -> Option<Entity> {
    let SceneObjectKey::Surface { id, terrain, .. } = &target.key else { return None; };
    world.query::<(Entity, &SurfaceRowToggle, &ChildOf)>().iter(world).find_map(|(entity, toggle, parent)| {
        let row = world.get::<SceneObjectRow>(parent.parent())?.0.as_ref()?;
        (toggle.0 == action && row.scene_id == target.scene_id && ui_visible(world, entity)
            && matches!(&row.key, SceneObjectKey::Surface { id: current, terrain: owner, .. } if current == id && owner == terrain))
            .then_some(entity)
    })
}

fn observe_reopen(world: &mut World, target: &SceneObjectTarget, label: String) -> Result<Option<Value>, String> {
    let SceneObjectKey::Surface { id, terrain: Some(terrain), .. } = &target.key else {
        return Err("重开后的地表树行缺少原来源".into());
    };
    let draft = require_clean_surface_startup(world)?.draft.as_ref().ok_or("地表按钮重开缺少场景草稿")?;
    let (enabled, locked) = layer_categories::surface_layer_state(draft, Some(terrain), id);
    let hidden = world.resource::<LayerCategoryVisibility>().surface_hidden(&draft.scene_id, Some(terrain), id);
    if (enabled, hidden, locked) != (false, false, true) {
        return Err(format!("重开状态应为停用、显示、锁定，实际为 {enabled}/{hidden}/{locked}"));
    }
    for (toggle, icon, disabled) in [(Participation, "disabled", true), (Visibility, "visible", false), (Lock, "locked", false)] {
        let Some(control) = toggle_button(world, target, toggle) else { return Ok(None); };
        if !row_has_icon(world, control, &format!("icons/editor/mesh_{icon}.png"))
            || world.get::<InteractionDisabled>(control).is_some() != disabled
        { return Ok(None); }
    }
    Ok(Some(json!({"scene_id": target.scene_id.as_str(), "terrain_id": terrain.as_str(), "layer_id": id,
        "cold_tree_row": label, "enabled": enabled, "hidden": hidden, "locked": locked,
        "tree_icons_verified": true, "initial_canvas_unfocused": true})))
}

fn initial_layout(world: &mut World, target: &SceneObjectTarget) -> bool {
    let controls = TreeRowToggle::ALL.map(|action| toggle_button(world, target, action));
    let [Some(participation), Some(eye), Some(lock)] = controls else { return false; };
    let centers = [participation, eye, lock].map(|entity| world.get::<UiGlobalTransform>(entity).map(|transform| transform.translation));
    let [Some(left), Some(middle), Some(right)] = centers else { return false; };
    left.x < middle.x && middle.x < right.x && (left.y - right.y).abs() < 1.0
        && [participation, eye, lock].into_iter().all(|entity| world.get::<InteractionDisabled>(entity).is_none())
}

fn observe_selection(world: &mut World, click: &TreeRowClick) -> Result<Option<Value>, String> {
    let session = require_clean_surface_startup(world)?;
    let Some(draft) = session.draft.as_ref() else { return Ok(None); };
    let selection = world.resource::<LayerCandidateState>();
    let Some(selected) = selection.selected.as_ref() else { return Ok(None); };
    let SceneObjectKey::Surface { index, id, terrain: Some(terrain), .. } = &click.target.key else {
        return Err("场景树湿泥行的作者来源无效".into());
    };
    let Some(canvas) = draft.terrain_documents.active.as_ref() else { return Ok(None); };
    let layer = draft.surface.as_ref().and_then(|surface| surface.layers.get(*index));
    if selected != &LayerTarget::Surface(id.clone()) || draft.scene_id != click.target.scene_id
        || &canvas.definition.id != terrain || !selection.author_canvas_matches(draft)
        || !selection.selected_matches_session(session)
        || world.resource::<SceneEditorState>().selected_surface_layer != *index
        || !layer.is_some_and(|layer| layer.id == *id && layer.preset_id == "wet_soil")
        || draft.surface_indices.is_none() || draft.surface_weights.is_none()
    {
        return Err(format!("树直选未绑定实际湿泥作者画布：{selected:?}"));
    }
    let (scene, revision) = (draft.scene_id.clone(), session.surface_revision);
    // 核对被移挂到右侧的原 Surface 表单及当前真实作者行。
    if !world.query::<&SelectedToolProperties>().iter(world)
        .any(|form| form.shown_in_inspector(SelectedToolPropertiesKind::Surface))
    {
        return Ok(None);
    }
    let label = visible_layer_text(world, &scene, revision, id);
    Ok(label.map(|label| json!({
        "initial_canvas_unfocused": true,
        "scene_id": scene.as_str(),
        "terrain_id": terrain.as_str(),
        "layer_id": id,
        "preset_id": "wet_soil",
        "cold_tree_row": click.label,
        "visible_row": label,
        "inspector": "surface",
        "viewport_mode": "select",
    })))
}
