//! 在中央视口工具栏拖动或精确输入权重、画笔强度和像素半径。

use feathrise_editor_glb_model::weights::Tool;
use super::{
    animation::AnimationEditorState,
    panel::{Field, tr},
    resources::{Session, WeightEditor},
    systems::{Gate, Target},
};
use feathrise_editor_scene_model::{viewport::brush_field_style, sidebars::{EditorRightSidebarTab, SceneEditorSidebarState}};
use feathrise_editor_core::FONT_PATH;
use feathrise_editor_weights_model::{components::{ParameterToolbar, Slot}, host::WeightHost};
use bevy::prelude::*;
use feathrise_editor_ui::{
    ActiveNumericInput, ActiveNumericInputScrub, NumericInputCommitOutcome, NumericInputCommitted,
    NumericInputConfig, NumericInputDisabled, NumericInputScrubConfig, NumericInputSetValue,
    NumericInputSpec, NumericInputValue, NumericScrubFieldOptions, NumericValue,
    localization::EditorLocale, normalize_numeric_value, spawn_numeric_scrub_field,
};

fn matches_context(target: &Target, sidebar: &SceneEditorSidebarState, session: &Session) -> bool {
    sidebar.right == EditorRightSidebarTab::Weights
        && target.visible(session)
        && target.projection_ready(session)
        && target.matches(&session.key)
        && !session.stale
}

trait FieldDisplay {
    fn applies(self, session: &Session) -> bool;
    fn range(self) -> (f32, f32, f32, f32, &'static str);
    fn label(self, locale: EditorLocale) -> &'static str;
    fn displayed_value(self, session: &Session) -> f32;
}
impl FieldDisplay for Field {
    fn applies(self, session: &Session) -> bool {
        if session.original {
            return false;
        }
        match self {
            Self::Radius | Self::Strength => session.tool.paint(),
            Self::TransferStrength | Self::CleanThreshold => session.tool != Tool::Bone,
            Self::Amount => {
                session.tool == Tool::Set
                    && !session.drafts[session.surface].selection.is_empty()
                    && !session.current_locks()[session.joint as usize]
            }
        }
    }

    fn range(self) -> (f32, f32, f32, f32, &'static str) {
        match self {
            Self::Radius => (4.0, 256.0, 1.0, 32.0, "px"),
            Self::Strength => (1.0, 100.0, 1.0, 30.0, "%"),
            Self::TransferStrength => (0.0, 100.0, 1.0, 100.0, "%"),
            Self::CleanThreshold => (0.0, 100.0, 0.1, 1.0, "%"),
            Self::Amount => (0.0, 100.0, 0.5, 50.0, "%"),
        }
    }
    fn label(self, locale: EditorLocale) -> &'static str {
        match self {
            Self::Radius => tr(locale, "半径", "Radius"),
            Self::Strength => tr(locale, "强度", "Strength"),
            Self::TransferStrength => tr(locale, "传递强度", "Transfer"),
            Self::CleanThreshold => tr(locale, "清理阈值", "Threshold"),
            Self::Amount => tr(locale, "设定权重", "Target weight"),
        }
    }
    fn displayed_value(self, session: &Session) -> f32 {
        match self {
            Self::Radius => session.radius,
            Self::Strength => session.strength * 100.0,
            Self::TransferStrength => session.transfer_strength * 100.0,
            Self::CleanThreshold => session.clean_threshold * 100.0,
            Self::Amount => session.amount * 100.0,
        }
    }
}

pub(super) fn setup(
    mut commands: Commands,
    slots: Query<(Entity, &Slot), Added<Slot>>,
    assets: Option<Res<AssetServer>>,
    locale: Option<Res<EditorLocale>>,
) {
    let Some(assets) = assets else { return };
    let locale = locale.as_deref().copied().unwrap_or_default();
    for (slot, Slot(field)) in &slots {
        let (min, max, step, start, unit) = field.range();
        let spec = NumericInputSpec::f32(if *field == Field::Radius { 0 } else { 2 })
            .with_step_buttons(false)
            .with_live_update(false)
            .with_min(NumericValue::F32(min))
            .with_max(NumericValue::F32(max));
        let options = NumericScrubFieldOptions::new(
            field.label(locale),
            unit,
            NumericValue::F32(start),
            spec,
            NumericInputScrubConfig::linear(step, step, min, max, 1.0),
        )
        .with_style(brush_field_style());
        let font = feathrise_editor_core::editor_font(&assets, FONT_PATH);
        commands.entity(slot).with_children(|parent| {
            let root = spawn_numeric_scrub_field(parent, *field, font, options);
            parent
                .commands()
                .entity(root)
                .insert(NumericInputDisabled)
                .entry::<Node>()
                .and_modify(|mut node| {
                    node.width = percent(100);
                    node.min_width = px(0);
                });
        });
    }
}

pub(super) fn input(
    mut commits: MessageReader<NumericInputCommitted>,
    fields: Query<&Field, Without<NumericInputDisabled>>,
    gate: Gate,
    editor: Res<WeightHost>,
    target: Target,
    sidebar: Res<SceneEditorSidebarState>,
    mut state: ResMut<WeightEditor>,
    animation: Option<Res<AnimationEditorState>>,
) {
    let moving = animation.as_ref().is_some_and(|animation| animation.weight_motion_active());
    for commit in commits.read() {
        let Ok(field) = fields.get(commit.entity) else {
            continue;
        };
        if moving && !matches!(field, Field::Radius | Field::Strength) || commit.outcome != NumericInputCommitOutcome::Accepted
            || !gate.open(&editor)
            || state.busy()
        {
            continue;
        }
        let Some(session) = state
            .session
            .as_mut()
            .filter(|session| matches_context(&target, &sidebar, session) && field.applies(session))
        else {
            continue;
        };
        let (min, max, _, _, _) = field.range();
        let Some(value) = commit.value.as_f32().filter(|value| value.is_finite()) else {
            continue;
        };
        let value = value.clamp(min, max);
        match field {
            Field::Radius => session.radius = value,
            Field::Strength => session.strength = value * 0.01,
            Field::TransferStrength => session.transfer_strength = value * 0.01,
            Field::CleanThreshold => session.clean_threshold = value * 0.01,
            Field::Amount => session.amount = value * 0.01,
        }
        state.bump();
    }
}

pub(super) fn sync(
    mut commands: Commands,
    mut groups: Query<&mut Node, (With<ParameterToolbar>, Without<Slot>)>,
    mut slots: Query<(&Slot, &mut Node)>,
    fields: Query<(
        Entity,
        &Field,
        &NumericInputValue,
        &NumericInputConfig,
        Has<NumericInputDisabled>,
    )>,
    state: Res<WeightEditor>,
    target: Target,
    sidebar: Res<SceneEditorSidebarState>,
    gate: Gate,
    editor: Res<WeightHost>,
    animation: Option<Res<AnimationEditorState>>,
    active: Option<Res<ActiveNumericInput>>,
    scrub: Option<Res<ActiveNumericInputScrub>>,
    mut values: MessageWriter<NumericInputSetValue>,
) {
    let moving = animation.as_ref().is_some_and(|animation| animation.weight_motion_active());
    let context = state.session.as_ref().filter(|session| {
        editor.open && matches_context(&target, &sidebar, session)
    });
    let shows = |field: Field| (!moving || matches!(field, Field::Radius | Field::Strength))
        && context.is_some_and(|session| field.applies(session));
    let display = if shows(Field::Radius) || shows(Field::Amount) {
        Display::Flex
    } else {
        Display::None
    };
    let available = gate.open(&editor) && !state.busy();
    for mut group in &mut groups {
        if group.display != display {
            // 同地图笔刷，只控制右端参数组显隐，工具切换不改用户的横滚位置。
            group.display = display;
        }
    }
    for (Slot(field), mut slot) in &mut slots {
        let display = if shows(*field) { Display::Flex } else { Display::None };
        if slot.display != display {
            slot.display = display;
        }
    }
    for (entity, field, current, config, disabled) in &fields {
        let enabled = available && shows(*field);
        if enabled == disabled {
            if enabled {
                commands.entity(entity).remove::<NumericInputDisabled>();
            } else {
                commands.entity(entity).insert(NumericInputDisabled);
            }
        }
        let editing = active
            .as_ref()
            .is_some_and(|input| input.entity == Some(entity));
        if (editing && enabled)
            || scrub
                .as_ref()
                .is_some_and(|input| input.entity == Some(entity))
        {
            continue;
        }
        // 隐藏时结束精确输入。拖动仍由公共鼠标门持有到松键，失效的提交由业务门拒绝。
        let value = state
            .session
            .as_ref()
            .map_or_else(|| field.range().3, |session| field.displayed_value(session));
        let value = normalize_numeric_value(NumericValue::F32(value), config.0);
        if editing || current.0 != value {
            values.write(NumericInputSetValue {
                entity,
                value,
                cancel_edit: true,
            });
        }
    }
}
