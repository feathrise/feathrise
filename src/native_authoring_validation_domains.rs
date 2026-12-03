//! 普通地表作者的有限验收适配；投递真实动作、操作官方文本控件，不维护另一套草稿或保存逻辑。

use feathrise_editor_ui::UiInteraction;
pub(super) use super::types::{CatalogFact, TabFact};
use super::{Domain, Pulse};
use bevy::{
    input::keyboard::{Key, KeyboardInput},
    prelude::*,
    window::PrimaryWindow,
};
use feathrise_scene_content::{SurfacePresetDescriptor, SurfacePresetRegistry};
use feathrise_editor_scene::workbench::WorkbenchHeaderItem;
use feathrise_editor_surface_model::{
    SurfacePresetEditorState,
    components::SurfacePresetButton,
    types::{SurfacePresetAction, SurfacePresetField, SurfaceSection},
};
use sha2::{Digest, Sha256};

#[cfg(feature = "validation")]
use crate::native_editor::numeric_validation as numeric;
#[cfg(feature = "validation")]
use feathrise_editor_ui::{
    ActiveNumericInput, ActiveNumericInputScrub, NumericInputScrubConfig, NumericInputValue,
};
#[cfg(feature = "validation")]
use feathrise_editor_surface_model::components::SurfaceNumericInput;

/// 只对自有夹具的一个有限描述符取内容摘要；不扫描目录或克隆贴图/场景像素。
pub(super) fn descriptor_hash(descriptor: &SurfacePresetDescriptor) -> String {
    Sha256::digest(serde_json::to_vec(descriptor).expect("地表描述符必须能序列化"))
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect()
}

pub(super) fn catalog(world: &World, _: Domain, id: Option<&str>) -> Result<Option<CatalogFact>, String> {
    let Some(registry) = world.get_resource::<SurfacePresetRegistry>() else {
        return Ok(None);
    };
    if let Some(error) = &registry.last_error {
        return Err(error.clone());
    }
    if registry.revision == 0 {
        return Ok(None);
    }
    let preset = match id {
        Some(id) => registry.resolve(id).ok_or("待验收的地表预设已不存在")?,
        None => registry.presets().first().ok_or("普通地表目录为空，无法验收已有预设编辑")?,
    };
    Ok(Some(CatalogFact {
        id: preset.id.clone(),
        name: preset.label.clone(),
        tile_meters: preset.tile_meters,
        hash: descriptor_hash(preset),
    }))
}

pub(super) fn tab(world: &World, _: Domain, id: &str) -> Option<TabFact> {
    let state = world.get_resource::<SurfacePresetEditorState>()?;
    let tab = state
        .tabs
        .iter()
        .find(|tab| tab.draft.descriptor.id == id)?;
    Some(TabFact {
        id: tab.id,
        name: tab.draft.descriptor.label.clone(),
        tile_meters: tab.draft.descriptor.tile_meters,
        hash: descriptor_hash(&tab.draft.baseline),
        revision: state.ui_revision,
        dirty: tab.draft.dirty(),
        writing: state.busy(),
    })
}

pub(super) fn status(world: &World, _: Domain) -> String {
    world
        .get_resource::<SurfacePresetEditorState>()
        .map(|state| state.status.clone())
        .unwrap_or_else(|| "普通地表作者未安装".into())
}

pub(super) fn input_blocked(world: &World) -> bool {
    world
        .get_resource::<feathrise_editor_core::EditorTextInputGuard>()
        .is_some_and(|guard| guard.block_shortcuts)
        || world
            .get_resource::<feathrise_editor_ui::ActiveNumericInput>()
            .is_some_and(|input| input.entity.is_some())
}

fn pulse(world: &mut World, action: SurfacePresetAction) -> Pulse {
    Pulse {
        entity: world
            .spawn((
                SurfacePresetButton(action),
                feathrise_editor_ui::EditorButtonClick::triggered(),
            ))
            .id(),
        synthetic: true,
    }
}

/// 选择只定位原作者层，现有生产入口不会隐式新增图层或改场景脏位。
pub(super) fn select(world: &mut World, _: Domain, id: &str) -> Result<Pulse, String> {
    let index = world
        .get_resource::<SurfacePresetRegistry>()
        .ok_or("地表目录未安装")?
        .presets()
        .iter()
        .position(|preset| preset.id == id)
        .ok_or("待选地表身份已变化")?;
    Ok(pulse(world, SurfacePresetAction::SelectPreset(index)))
}

pub(super) fn open(world: &mut World, _: Domain, id: &str) -> Result<Option<Pulse>, String> {
    if world
        .get_resource::<SurfacePresetRegistry>()
        .and_then(|registry| registry.resolve(id))
        .is_none()
    {
        return Err("待编辑地表预设已不存在".into());
    }
    Ok(actual_button(world, SurfacePresetAction::EditTextureScale))
}

pub(super) fn close(world: &mut World, domain: Domain, id: &str) -> Option<Pulse> {
    actual_button(world, SurfacePresetAction::CloseTab(tab(world, domain, id)?.id))
}

fn actual_button(world: &mut World, action: SurfacePresetAction) -> Option<Pulse> {
    let entity = world
        .query::<(
            Entity,
            &SurfacePresetButton,
            Has<bevy::ui::InteractionDisabled>,
        )>()
        .iter(world)
        .find_map(|(entity, button, disabled)| {
            (button.0 == action && !disabled).then_some(entity)
        })?;
    world.entity_mut(entity).insert((
        UiInteraction::Pressed,
        feathrise_editor_ui::EditorButtonClick::triggered(),
    ));
    Some(Pulse {
        entity,
        synthetic: false,
    })
}

fn save_button(world: &mut World) -> Option<(Entity, bool)> {
    world
        .query_filtered::<(Entity, &ChildOf, &Node, Has<bevy::ui::InteractionDisabled>),
            With<feathrise_editor_ui::EditorButtonClick>>()
        .iter(world)
        .find_map(|(entity, parent, node, disabled)| {
            (node.display != Display::None
                && world.get::<WorkbenchHeaderItem>(parent.parent()) == Some(&WorkbenchHeaderItem::Save))
                .then_some((entity, disabled))
        })
}

pub(super) fn save(world: &mut World, _: Domain) -> Option<Pulse> {
    let (entity, false) = save_button(world)? else { return None; };
    world.entity_mut(entity).insert((
        UiInteraction::Pressed,
        feathrise_editor_ui::EditorButtonClick::triggered(),
    ));
    Some(Pulse { entity, synthetic: false })
}

/// 记录共享保存控件的实际颜色和禁用状态，区分后台任务、正式采用和完成后的空闲样式。
#[cfg(feature = "validation")]
pub(super) fn save_visual(world: &mut World, id: &str) -> Option<(&'static str, f32, bool)> {
    let state = world.resource::<SurfacePresetEditorState>();
    let phase = if !state.saving_preset(id) { "idle" } else if state.write_task.is_some() {
        "writing"
    } else { "adoption" };
    let (entity, disabled) = save_button(world)?;
    let color = world.get::<BackgroundColor>(entity)?.0.to_srgba();
    Some((phase, (color.red - color.green) * color.alpha, disabled))
}

#[cfg(feature = "validation")]
fn tile_field(world: &mut World, tab_id: u64) -> Option<Entity> {
    world
        .query_filtered::<(Entity, &SurfaceNumericInput), Without<feathrise_editor_ui::NumericInputDisabled>>()
        .iter(world)
        .find_map(|(entity, target)| {
            (target.0 == tab_id && target.1 == SurfacePresetField::TileMeters).then_some(entity)
        })
}

#[cfg(feature = "validation")]
pub(super) struct TileGesture {
    field: Entity,
    window: Entity,
    start: Vec2,
    button: MouseButton,
    delta: f32,
    meters: f32,
    sensitivity: f32,
    step: GestureStep,
}

#[cfg(feature = "validation")]
#[derive(Clone, Copy)]
enum GestureStep {
    Position,
    Press,
    Drag,
    Release,
}

#[cfg(feature = "validation")]
impl TileGesture {
    pub(super) fn new(
        world: &mut World,
        tab_id: u64,
        button: MouseButton,
        delta: f32,
    ) -> Option<Self> {
        let field = tile_field(world, tab_id)?;
        Self::for_field(world, field, button, delta)
    }

    pub(super) fn for_field(
        world: &mut World,
        field: Entity,
        button: MouseButton,
        delta: f32,
    ) -> Option<Self> {
        let window = world.query_filtered::<Entity, With<PrimaryWindow>>().single(world).ok()?;
        if !numeric::expose_field(world, field) {
            return None;
        }
        Some(Self {
            field,
            window,
            start: numeric::center(world, window, field).ok()?,
            button,
            delta,
            meters: world.get::<NumericInputValue>(field)?.0.as_f32()?,
            sensitivity: world.get::<NumericInputScrubConfig>(field)?.sensitivity,
            step: GestureStep::Position,
        })
    }

    pub(super) fn sensitivity(&self) -> f32 {
        self.sensitivity
    }

    pub(super) fn release_pending(&self) -> bool {
        matches!(self.step, GestureStep::Release)
    }

    pub(super) fn advance(&mut self, world: &mut World) -> Result<bool, String> {
        use bevy::input::ButtonState::{Pressed, Released};
        self.step = match self.step {
            GestureStep::Position => {
                numeric::pointer(world, self.window, self.start);
                GestureStep::Press
            }
            GestureStep::Press => {
                numeric::mouse(world, self.window, self.button, Pressed);
                GestureStep::Drag
            }
            GestureStep::Drag => {
                if world.resource::<ActiveNumericInputScrub>().entity != Some(self.field) {
                    numeric::mouse(world, self.window, self.button, Released);
                    return Err(self.describe_missed_capture(world));
                }
                if self.delta != 0.0 {
                    let end = numeric::offset(world, self.window, self.start, self.delta);
                    numeric::pointer(world, self.window, end);
                }
                GestureStep::Release
            }
            GestureStep::Release => {
                // 松手前先独立核对实际控件；右拖只能改变灵敏度，不能改变显示米数。
                let meters = world.get::<NumericInputValue>(self.field)
                    .and_then(|value| value.0.as_f32());
                let sensitivity = world.get::<NumericInputScrubConfig>(self.field)
                    .map(|config| config.sensitivity);
                let moved = self.delta == 0.0
                    || match self.button {
                        MouseButton::Left => meters.is_some_and(|value| value != self.meters),
                        MouseButton::Right => meters == Some(self.meters)
                            && sensitivity.is_some_and(|value| value != self.sensitivity),
                        _ => false,
                    };
                numeric::mouse(world, self.window, self.button, Released);
                if !moved {
                    return Err(format!(
                        "滑块已捕获 {:?}，但拖动回显不正确（米数 {} → {meters:?}，灵敏度 {} → {sensitivity:?}）",
                        self.button, self.meters, self.sensitivity
                    ));
                }
                return Ok(true);
            }
        };
        Ok(false)
    }

    fn describe_missed_capture(&self, world: &World) -> String {
        use bevy::picking::{
            hover::HoverMap,
            pointer::{PointerAction, PointerId, PointerInput},
        };
        use bevy::ui::{ComputedUiTargetCamera, UiStack, UiTargetCamera};
        let window = world.get::<Window>(self.window);
        let camera = world
            .get::<ComputedUiTargetCamera>(self.field)
            .and_then(ComputedUiTargetCamera::get)
            .or_else(|| world.get::<UiTargetCamera>(self.field).map(|target| target.0));
        let camera_state = camera.and_then(|entity| world.get::<Camera>(entity))
            .map(|camera| (camera.is_active, camera.order, camera.physical_viewport_rect()));
        let target = camera.and_then(|entity| world.get::<bevy::camera::RenderTarget>(entity));
        let nearby = world.get_resource::<HoverMap>()
            .and_then(|hover| hover.get(&PointerId::Mouse));
        let official_hit = nearby.is_some_and(|hits| hits.contains_key(&self.field));
        let hits = nearby.into_iter().flat_map(|hits| hits.keys()).take(6)
            .map(|&entity| (entity, world.get::<Name>(entity).map(Name::as_str)))
            .collect::<Vec<_>>();
        let press = world.get_resource::<Messages<PointerInput>>().and_then(|events| {
            events.get_cursor().read(events)
                .filter(|event| event.pointer_id == PointerId::Mouse
                    && matches!(event.action, PointerAction::Press(_)))
                .last().cloned()
        });
        let interaction = world.get::<UiInteraction>(self.field);
        let capture = world.resource::<ActiveNumericInputScrub>();
        let focused = window.map(|window| window.focused);
        let cursor = window.and_then(Window::cursor_position);
        let mouse = world.resource::<ButtonInput<MouseButton>>();
        let pressed: Vec<_> = mouse.get_pressed().collect();
        let released: Vec<_> = mouse.get_just_released().collect();
        let stack = world.get_resource::<UiStack>();
        let stack_size = stack.map(|stack| stack.uinodes.len());
        let stack_rank = stack.and_then(|stack| stack.uinodes.iter().rev().position(|&node| node == self.field));
        let ancestry: Vec<_> = std::iter::successors(Some(self.field), |&entity| {
            world.get::<ChildOf>(entity).map(ChildOf::parent)
        }).take(128).map(|entity| (
            entity,
            world.get::<Name>(entity).map(Name::as_str),
            world.get::<Node>(entity).map(|node| node.display),
            world.get::<Visibility>(entity),
            world.get::<InheritedVisibility>(entity).map(|visibility| visibility.get()),
        )).collect();
        format!(
            "多功能滑块 {:?} 未捕获 {:?}（坐标 {:?}，实际光标 {cursor:?}，窗口焦点 {focused:?}，按住 {pressed:?}，\
             本帧松开 {released:?}，有序按下事件 {press:?}，相机 {camera:?}/{camera_state:?}/{target:?}，\
             UI栈 {stack_rank:?}/{stack_size:?}，原控件命中 {official_hit}，\
             三态 {interaction:?}，公共捕获 {capture:?}，拾取 {hits:?}，祖先 {ancestry:?}）",
            self.field, self.button, self.start
        )
    }

}

#[cfg(feature = "validation")]
pub(super) fn submit_tile_meters(world: &mut World, tab_id: u64, number: f32) -> Result<(), String> {
    let field = tile_field(world, tab_id).ok_or("平铺滑块在单击后失效")?;
    if world.resource::<ActiveNumericInput>().entity != Some(field) {
        return Err("平铺滑块单击后未进入精确输入".into());
    }
    let window = world.query_filtered::<Entity, With<PrimaryWindow>>().single(world)
        .map_err(|_| "精确输入需要唯一窗口")?;
    let text = number.to_string();
    numeric::key(world, window, KeyCode::Digit6, Key::Character(text.as_str().into()), Some(&text));
    numeric::key(world, window, KeyCode::Enter, Key::Enter, None);
    Ok(())
}

pub(super) fn open_textures(world: &mut World) -> Option<Pulse> {
    actual_button(world, SurfacePresetAction::Section(SurfaceSection::Textures))
}

pub(super) fn name_active(world: &World) -> bool {
    world
        .get_resource::<SurfacePresetEditorState>()
        .is_some_and(|state| state.active_field == Some(SurfacePresetField::Label))
}

pub(super) fn focus_name(world: &mut World) -> Option<Pulse> {
    actual_button(world, SurfacePresetAction::Focus(SurfacePresetField::Label))
}

pub(super) fn edit_name(world: &mut World, _: Domain, tab: u64, value: &str) -> bool {
    if !world
        .get_resource::<SurfacePresetEditorState>()
        .is_some_and(|state| state.has_tab(tab))
    {
        return false;
    }
    let entity = world
        .query::<(Entity, &SurfacePresetButton, &bevy::text::EditableText)>()
        .iter(world)
        .find_map(|(entity, target, _)| {
            (target.0 == SurfacePresetAction::Focus(SurfacePresetField::Label)).then_some(entity)
        });
    let Some(entity) = entity else {
        return false;
    };
    let mut text = world.get_mut::<bevy::text::EditableText>(entity).unwrap();
    text.clear();
    text.editor.set_text(value);
    text.queue_edit(bevy::text::TextEdit::TextEnd(false));
    world
        .resource_mut::<bevy::input_focus::InputFocus>()
        .set(entity, bevy::input_focus::FocusCause::Navigated);
    true
}

pub(super) fn buffer_matches(world: &World, _: Domain, _: u64, value: &str) -> bool {
    world
        .get_resource::<SurfacePresetEditorState>()
        .is_some_and(|state| name_active(world) && state.input_buffer == value)
}

pub(super) fn submit_name(world: &mut World) -> Result<(), String> {
    let window = world
        .query_filtered::<Entity, With<PrimaryWindow>>()
        .single(world)
        .map_err(|error| error.to_string())?;
    // 原地表文本绑定要求Enter/Tab提交；仅失焦不会提交，不能直接填草稿来绕过真实合同。
    world.write_message(KeyboardInput {
        key_code: KeyCode::Enter,
        logical_key: Key::Enter,
        state: bevy::input::ButtonState::Pressed,
        text: None,
        repeat: false,
        window,
    });
    Ok(())
}

#[cfg(test)]
pub(crate) fn dirty_surface_fixture() -> SurfacePresetEditorState {
    use feathrise_editor_surface_model::types::{SurfaceDraft, SurfaceDraftMode};
    // 真实普通作者类型和基线差异；不使用临时游戏预设或人为dirty标记。
    let descriptor = SurfacePresetDescriptor {
        id: "close-surface".into(),
        aliases: Vec::new(),
        label: "未保存地表".into(),
        base_color_srgba: [0.5, 0.5, 0.5, 1.0],
        base_color_texture_path: None,
        normal_texture_path: None,
        arm_height_texture_path: None,
        tile_meters: 2.0,
        normal_strength: 1.0,
        normal_y_flip: false,
        height_blend_strength: 0.0,
        perceptual_roughness: 0.8,
        metallic: 0.0,
        crater_response: 1.0,
        projection: feathrise_scene_content::SurfaceProjection::WorldXz,
    };
    let mut state = SurfacePresetEditorState::default();
    state.open_draft(SurfaceDraft::new(
        SurfaceDraftMode::Edit {
            original_id: descriptor.id.clone(),
        },
        descriptor,
    ));
    state.tabs[0].draft.descriptor.label.push_str("·修改");
    state
}
