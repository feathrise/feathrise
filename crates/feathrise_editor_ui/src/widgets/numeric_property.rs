//! 属性声明同时生成精确输入和拖动约束。业务保留目标身份、校验、预览和撤销事务。
use bevy::{ecs::system::SystemParam, prelude::*};
use feathrise_editor_core::{EditorSettings, SceneEditorScrubField};
use feathrise_ui_widgets::{
    ActiveNumericInput, ActiveNumericInputScrub, NumericInputDisabled, NumericInputScrubConfig,
    NumericInputScrubSettingsKey, NumericInputSetValue, NumericInputSpec, NumericInputValue, NumericValue,
};
use super::{NumericScrubFieldOptions, NumericScrubFieldStyle, spawn_localized_numeric_scrub_field, spawn_numeric_scrub_field};

/// 借用标签与单位，只有挂载控件时才构造带文本的选项。动态目标可原位更新规格。
#[derive(Clone, Copy)]
pub struct NumericProperty<'a> {
    pub label: &'a str,
    pub unit: &'a str,
    pub input: NumericInputSpec,
    pub scrub: NumericInputScrubConfig,
}

impl<'a> NumericProperty<'a> {
    pub fn new(label: &'a str, unit: &'a str, input: NumericInputSpec, scrub: NumericInputScrubConfig) -> Self {
        Self { label, unit, input, scrub }
    }

    pub fn linear(label: &'a str, unit: &'a str, decimals: u8, (min, max): (f32, f32), step: f32, units_per_pixel: f32) -> Self {
        let input = NumericInputSpec::f32(decimals)
            .with_min(NumericValue::F32(min))
            .with_max(NumericValue::F32(max))
            .with_step(NumericValue::F32(step))
            .with_step_buttons(false)
            .with_live_update(false)
            .with_replace_on_first_key(true);
        Self::new(label, unit, input, NumericInputScrubConfig::linear(units_per_pixel, step, min, max, 1.0))
    }

    /// 比例型作者参数沿用每 48 像素翻倍的拖动手感。
    pub fn exponential(label: &'a str, unit: &'a str, decimals: u8, range: (f32, f32), step: f32) -> Self {
        let mut property = Self::linear(label, unit, decimals, range, step, 1.0);
        property.scrub = NumericInputScrubConfig::exponential(std::f32::consts::LN_2 / 48.0, step, range.0, range.1, 1.0);
        property
    }

    pub fn sensitivity(settings: &EditorSettings, field: SceneEditorScrubField) -> f32 {
        let value = settings.scene_editor_scrub_sensitivities.get(field);
        if value.is_finite() { value.clamp(0.01, 100.0) } else { 1.0 }
    }

    pub fn with_sensitivity(mut self, settings: &EditorSettings, field: SceneEditorScrubField) -> Self {
        self.scrub.sensitivity = Self::sensitivity(settings, field);
        self
    }

    /// 保留原有个人设置键。拖回起点或无效事件不触发设置自动保存。
    pub fn commit_sensitivity(settings: &mut ResMut<EditorSettings>, field: SceneEditorScrubField, value: f32) -> bool {
        if !value.is_finite() { return false; }
        let value = value.clamp(0.01, 100.0);
        if settings.scene_editor_scrub_sensitivities.get(field) == value { return false; }
        settings.scene_editor_scrub_sensitivities.set(field, value);
        true
    }

    pub fn options(self, value: NumericValue) -> NumericScrubFieldOptions {
        NumericScrubFieldOptions::new(self.label, self.unit, value, self.input, self.scrub)
    }

    /// 已有独立倍率槽的属性在 BSN 槽位中占满可用宽度。
    pub fn spawn(self, parent: &mut ChildSpawnerCommands, marker: impl Component, font: Handle<Font>,
        value: NumericValue, style: NumericScrubFieldStyle) -> Entity {
        spawn_numeric_property(parent, marker, font, self.options(value).with_style(style), false, NumericSlot::Field)
    }
}

/// 整行字段跟随属性栏宽度，预设多列布局按内容区宽度换行。
#[derive(Clone, Copy)]
pub enum NumericSlot {
    /// 使用场景作者自己的类型化倍率槽。
    Field,
    /// 源节点等整行字段沿用控件自动分配的倍率键。
    Automatic,
    /// 使用自动键，参数为流式布局中的首选列宽。
    Flow(f32),
}

/// 本地化标签和普通标签共用挂载路径。
pub fn spawn_numeric_property(parent: &mut ChildSpawnerCommands, marker: impl Component, font: Handle<Font>,
    options: NumericScrubFieldOptions, localized: bool, slot: NumericSlot) -> Entity {
    let root = if localized {
        spawn_localized_numeric_scrub_field(parent, marker, font, options)
    } else {
        spawn_numeric_scrub_field(parent, marker, font, options)
    };
    let mut commands = parent.commands();
    let mut input = commands.entity(root);
    if matches!(slot, NumericSlot::Field) {
        input.remove::<NumericInputScrubSettingsKey>();
    }
    input.entry::<Node>().and_modify(move |mut node| {
        if let NumericSlot::Flow(basis) = slot {
            node.flex_basis = px(basis);
            node.flex_grow = 1.0;
            node.flex_shrink = 1.0;
        } else {
            node.width = percent(100);
        }
        node.min_width = px(0);
        node.max_width = percent(100);
    });
    root
}

/// 在修改业务对象与刷新显示之间明确焦点所有权。
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum NumericRefresh {
    /// 刷新空闲预设值，保留组件已有的编辑状态。
    Display,
    /// 空闲时回显业务值，并重置相应的输入缓冲。
    Idle,
    /// 控件失去编辑权限时取消活动输入，隐藏的空闲字段仍按差异刷新。
    CancelOnDisable,
    /// 绑定对象已改变，即使值相同也要取消旧会话。
    Rebind,
}

#[derive(SystemParam)]
pub struct NumericFieldSync<'w, 's> {
    commands: Commands<'w, 's>,
    pub active: Res<'w, ActiveNumericInput>,
    pub active_scrub: Res<'w, ActiveNumericInputScrub>,
    values: MessageWriter<'w, NumericInputSetValue>,
}

impl NumericFieldSync<'_, '_> {
    /// 只更新有差异的禁用标记和值。返回 false 时保留当前输入的数值规格及拖动快照。
    pub fn sync(&mut self, entity: Entity, current: &NumericInputValue, disabled: bool, enabled: bool,
        target: Option<NumericValue>, policy: NumericRefresh) -> bool {
        if disabled == enabled {
            if enabled {
                self.commands.entity(entity).remove::<NumericInputDisabled>();
            } else {
                self.commands.entity(entity).insert(NumericInputDisabled);
            }
        }
        let editing = self.active.entity == Some(entity) || self.active_scrub.entity == Some(entity);
        let rebound = policy == NumericRefresh::Rebind
            || (policy == NumericRefresh::CancelOnDisable && !enabled && editing);
        if editing && !rebound {
            return false;
        }
        if rebound || target.is_some_and(|value| current.0 != value) {
            self.values.write(NumericInputSetValue {
                entity,
                value: target.unwrap_or(current.0),
                cancel_edit: policy != NumericRefresh::Display,
            });
        }
        true
    }

    /// 接收 Mut 本身，确认倍率变化再解可变引用，稳定帧不触发 Changed。
    pub fn sync_sensitivity(&self, entity: Entity, mut scrub: Mut<NumericInputScrubConfig>,
        settings: &EditorSettings, field: SceneEditorScrubField) {
        if self.active_scrub.entity == Some(entity) { return; }
        let value = NumericProperty::sensitivity(settings, field);
        if scrub.sensitivity != value { scrub.sensitivity = value; }
    }
}

/// 同一表单的一组字段由各自的标记映射到业务值。需要动态更新范围的控件直接用 NumericFieldSync。
#[derive(SystemParam)]
pub struct NumericBindings<'w, 's, M: Component> {
    controls: NumericFieldSync<'w, 's>,
    roots: Query<'w, 's, (Entity, &'static M, &'static NumericInputValue, Has<NumericInputDisabled>)>,
}

impl<M: Component> NumericBindings<'_, '_, M> {
    pub fn sync(&mut self, enabled: bool, policy: NumericRefresh, read: impl Fn(&M) -> Option<NumericValue>) {
        for (entity, binding, value, disabled) in &self.roots {
            self.controls.sync(entity, value, disabled, enabled, read(binding), policy);
        }
    }
}

// 使用真实消息队列和变化检测验证属性回写，无需窗口或平台剪贴板。
#[cfg(test)]
mod tests {
    use super::*;
    use bevy::ecs::system::RunSystemOnce;

    #[test]
    fn numeric_property_updates_only_idle_changes_and_rebind_always_cancels() {
        let mut world = World::new();
        world.init_resource::<ActiveNumericInput>();
        world.init_resource::<ActiveNumericInputScrub>();
        world.init_resource::<Messages<NumericInputSetValue>>();
        let before = NumericValue::F32(3.0);
        let after = NumericValue::F32(7.5);
        let root = world.spawn(NumericInputValue(before)).id();
        let sync = |world: &mut World, enabled, target, policy| {
            world.run_system_once(move |mut fields: NumericFieldSync,
                query: Query<(&NumericInputValue, Has<NumericInputDisabled>)>| {
                let (current, disabled) = query.get(root).unwrap();
                fields.sync(root, current, disabled, enabled, target, policy);
            }).unwrap();
            assert_eq!(world.get::<NumericInputDisabled>(root).is_none(), enabled);
            world.resource_mut::<Messages<NumericInputSetValue>>().drain().collect::<Vec<_>>()
        };

        assert!(sync(&mut world, true, Some(before), NumericRefresh::Idle).is_empty());
        world.resource_mut::<ActiveNumericInput>().entity = Some(root);
        assert!(sync(&mut world, false, Some(after), NumericRefresh::Idle).is_empty());
        assert!(sync(&mut world, true, Some(after), NumericRefresh::Display).is_empty());
        let canceled = sync(&mut world, false, Some(before), NumericRefresh::CancelOnDisable);
        assert_eq!(canceled.len(), 1);
        assert!(canceled[0].cancel_edit);
        let rebind = sync(&mut world, false, None, NumericRefresh::Rebind);
        assert_eq!(rebind.len(), 1);
        assert!(rebind[0].cancel_edit && rebind[0].value == before);

        world.resource_mut::<ActiveNumericInput>().entity = None;
        world.resource_mut::<ActiveNumericInputScrub>().entity = Some(root);
        assert!(sync(&mut world, true, Some(after), NumericRefresh::Idle).is_empty());
        world.resource_mut::<ActiveNumericInputScrub>().entity = None;
        for (policy, cancel) in [(NumericRefresh::Display, false), (NumericRefresh::Idle, true)] {
            let updates = sync(&mut world, true, Some(after), policy);
            assert_eq!(updates.len(), 1);
            assert_eq!((updates[0].entity, updates[0].value, updates[0].cancel_edit), (root, after, cancel));
        }
    }

    #[test]
    fn numeric_property_keeps_scrub_snapshot_and_unchanged_settings_ticks() {
        let key = SceneEditorScrubField::WaterLevel;
        let mut app = App::new();
        app.init_resource::<ActiveNumericInput>()
            .init_resource::<ActiveNumericInputScrub>()
            .init_resource::<EditorSettings>()
            .add_message::<NumericInputSetValue>();
        let property = NumericProperty::linear("水位", "m", 3, (-10.0, 10.0), 0.001, 0.1);
        let entity = app.world_mut().spawn(property.scrub).id();
        app.add_systems(Update, move |fields: NumericFieldSync, mut settings: ResMut<EditorSettings>,
            mut inputs: Query<&mut NumericInputScrubConfig>| {
            NumericProperty::commit_sensitivity(&mut settings, key, 2.5);
            fields.sync_sensitivity(entity, inputs.get_mut(entity).unwrap(), &settings, key);
        });
        app.world_mut().resource_mut::<ActiveNumericInputScrub>().entity = Some(entity);
        app.update();
        assert_eq!(app.world().get::<NumericInputScrubConfig>(entity).unwrap().sensitivity, 1.0);
        let settings_tick = app.world().resource_ref::<EditorSettings>().last_changed();
        app.world_mut().resource_mut::<ActiveNumericInputScrub>().entity = None;
        app.update();
        assert_eq!(app.world().get::<NumericInputScrubConfig>(entity).unwrap().sensitivity, 2.5);
        let scrub_tick = app.world().entity(entity).get_ref::<NumericInputScrubConfig>().unwrap().last_changed();
        app.update();
        assert_eq!(app.world().resource_ref::<EditorSettings>().last_changed(), settings_tick);
        assert_eq!(app.world().entity(entity).get_ref::<NumericInputScrubConfig>().unwrap().last_changed(), scrub_tick);
    }
}
