//! 当前静水层水位与公共专业数值控件的作者请求桥。
//!
//! 左键拖实际水位、右键拖独立灵敏度、左键单击进入精确输入；Esc只在字符编辑期间
//! 恢复进入前数值。本模块仅负责冻结作者身份，并把有效提交转为现有可撤销水位操作。

use feathrise_editor_ui::metrics as ui_metrics;
use bevy::prelude::*; // 原生挂载公共控件、查询焦点并同步禁用态。
use feathrise_editor_core::{EditorSettings, SceneEditorScrubField}; // 水位字段独立右拖灵敏度进入统一settings.json。
use feathrise_editor_ui::{
    ActiveNumericInput, NumericFieldSync, NumericInputCommitOutcome,
    NumericInputCommitSource, NumericInputCommitted, NumericInputDisabled, NumericInputScrubConfig,
    NumericInputScrubSensitivityChanged,
    NumericInputScrubSensitivityCommitted, NumericInputSetValue, NumericProperty,
    NumericInputValue, NumericRefresh, NumericScrubFieldStyle, NumericValue,
    round_to_decimals,
}; // 不复制字符编辑、三种鼠标手势、自动fill、失焦提交、Esc字符恢复或视觉逻辑。

use feathrise_scene_content::{SceneId, SceneWaterLayer};
use crate::authoring::EditorAuthoringSession; // 当前草稿提供选中水层的稳定身份和正式水位。
use crate::components::{SceneEditorWaterLevelInput, SceneEditorWaterLevelInputSlot}; // BSN槽位与业务输入根。
use crate::constants::{
    MAX_WATER_LEVEL_METERS, MIN_WATER_LEVEL_METERS, WATER_LEVEL_INPUT_DECIMALS,
}; // UI校验与作者域共享同一业务边界。
use crate::resources::SceneEditorState; // 保存输入绑定、精确请求和用户可见状态。
use crate::types::{WaterLevelInputTarget, WaterLevelSetRequest}; // 提交后按完整冻结身份进入作者域。

use super::scene::FONT_PATH; // 动态挂载控件仍复用编辑器统一中文字体。

const WATER_LEVEL_UNITS_PER_PIXEL: f32 = 0.1; // 一倍灵敏度下水平一像素改变零点一米。
const WATER_LEVEL_SCRUB_STEP: f32 = 0.001; // 左拖继续保留毫米级可复现吸附。

/// 水位输入与拖动共享作者域的米制边界和毫米步长。
fn water_level_property() -> NumericProperty<'static> {
    NumericProperty::linear(
        "水位", "m", WATER_LEVEL_INPUT_DECIMALS, (MIN_WATER_LEVEL_METERS, MAX_WATER_LEVEL_METERS),
        WATER_LEVEL_SCRUB_STEP, WATER_LEVEL_UNITS_PER_PIXEL,
    )
}

/// 回显只借用当前水层；开始输入和提交时才冻结跨帧身份。
fn selected_water_layer<'a>(
    editor: &SceneEditorState,
    session: &'a EditorAuthoringSession,
) -> Option<(&'a SceneId, &'a SceneWaterLayer)> {
    let draft = session.draft.as_ref()?;
    Some((&draft.scene_id, draft.water.as_ref()?.layers.get(editor.selected_water_layer)?))
}

/// 首次聚焦尚未绑定不算过期；场景、层或作者修订任一变化都会使旧输入失效。
fn water_level_binding_is_stale(
    bound: Option<&WaterLevelInputTarget>,
    selected: Option<(&SceneId, &str, u64)>,
) -> bool {
    let Some((scene, layer, revision)) = selected else { return true; };
    bound.is_some_and(|bound| &bound.scene_id != scene || bound.layer_id != layer || bound.authoring_revision != revision)
}

/// 输入失败与同帧保存使用一个出口，避免旧值继续保存后覆盖真正错误状态。
fn reject_water_level_input(editor: &mut SceneEditorState, reason: impl Into<String>) {
    let reason = reason.into();
    editor.status = if std::mem::take(&mut editor.save_requested) {
        format!("{reason}；本次保存已取消")
    } else {
        reason
    };
}

/// 在BSN固定槽位内用editor_ui builder挂载完整专业数值控件。
pub(crate) fn setup_water_level_input(
    mut commands: Commands,
    slots: Query<Entity, Added<SceneEditorWaterLevelInputSlot>>,
    asset_server: Res<AssetServer>,
    settings: Res<EditorSettings>,
) {
    for slot in &slots {
        let font: Handle<Font> = feathrise_editor_core::editor_font(&asset_server, FONT_PATH); // 与静态BSN文字使用同一字体资产。
        let style = NumericScrubFieldStyle {
            width: 125.0,          // builder占位；返回根立即适配独占整行的水位槽。
            height: 24.0,          // 与周围静水作者按钮行高一致。
            border_radius: 2.0,    // 延续紧凑属性框小圆角。
            column_gap: 2.0,       // “水位”、数值和单位保持紧凑间隔。
            label_font_size: ui_metrics::FONT_HINT,  // 与原水位标签字号一致。
            value_font_size: ui_metrics::FONT_CONTROL, // 毫米精度数值保持主要视觉层级。
            unit_font_size: 9.0,   // 米制单位作为辅助信息。
        };
        let property = water_level_property().with_sensitivity(&settings, SceneEditorScrubField::WaterLevel);
        commands.entity(slot).with_children(|parent| {
            property.spawn(parent, SceneEditorWaterLevelInput, font, NumericValue::F32(0.0), style);
        });
    }
}

/// 消费公共控件提交并冻结完整作者目标；字符编辑仍完全由共享 UI 控件处理。
pub(crate) fn handle_water_level_input(
    modals: crate::ui::input_ownership::EditorModals,
    mut committed: MessageReader<NumericInputCommitted>,
    mut sensitivity_changed: MessageReader<NumericInputScrubSensitivityChanged>,
    mut sensitivity_committed: MessageReader<NumericInputScrubSensitivityCommitted>,
    active: Res<ActiveNumericInput>,
    inputs: Query<Entity, With<SceneEditorWaterLevelInput>>,
    mut set_values: MessageWriter<NumericInputSetValue>,
    mut editor: ResMut<SceneEditorState>,
    mut settings: ResMut<EditorSettings>,
    session: Res<EditorAuthoringSession>,
) {
    let Ok(input_entity) = inputs.single() else {
        committed.clear(); // 控件尚未挂载时丢弃其他界面的历史提交，不让reader无界滞留。
        sensitivity_changed.clear(); // 动态控件尚未生成时同样推进右拖即时消息reader。
        sensitivity_committed.clear(); // 无主右拖提交不得在控件稍后出现时误写设置。
        if editor.water_level_input_target.is_some() || editor.water_level_set_requested.is_some() {
            editor.water_level_input_target = None;
            editor.water_level_set_requested = None;
        }
        return;
    };
    let selected = selected_water_layer(&editor, &session);
    let freeze = || selected.map(|(scene, layer)| WaterLevelInputTarget {
        scene_id: scene.clone(), layer_id: layer.id.clone(), authoring_revision: session.revision,
    });
    let input_is_active = active.entity == Some(input_entity);
    let binding_is_stale = water_level_binding_is_stale(
        editor.water_level_input_target.as_ref(),
        selected.map(|(scene, layer)| (scene, layer.id.as_str(), session.revision)),
    );
    let input_context_invalid =
        modals.blocks_scene_edit(&editor) || session.saving;
    let must_cancel = input_is_active && (input_context_invalid || binding_is_stale);
    if must_cancel {
        let value = selected.map_or(0.0, |(_, layer)| layer.water_level);
        set_values.write(NumericInputSetValue {
            entity: input_entity,
            value: NumericValue::F32(value),
            cancel_edit: true,
        }); // F12关闭、保存、切换场景或切层时绝不留下隐藏键盘焦点。
        editor.water_level_input_target = None;
    } else if input_is_active && editor.water_level_input_target.is_none() {
        if let Some(target) = freeze() {
            editor.water_level_input_target = Some(target); // 首帧焦点冻结场景、修订与稳定层身份。
            editor.status = format!(
                "正在输入水位：Enter或点击空白提交，Esc恢复；范围{MIN_WATER_LEVEL_METERS:.0}～{MAX_WATER_LEVEL_METERS:.0}m"
            );
        }
    }

    let cursor_overrides_input = editor.water_level_from_cursor_requested.is_some(); // 点击“取地形水位”时丢弃同帧失焦文本提交。
    for event in committed.read() {
        if event.entity != input_entity {
            continue;
        }
        if must_cancel || event.source == NumericInputCommitSource::Scrub {
            continue; // 左拖由作者事务系统实时采用并在松开合并撤销，不能再冒充一次文本请求。
        }
        let target = editor
            .water_level_input_target
            .take()
            .or_else(freeze);
        if cursor_overrides_input {
            continue; // 光标地形高度具有本次显式按钮操作的最终优先级。
        }
        if input_context_invalid {
            continue; // F12两种关闭入口和模态切换统一取消，绝不在隐藏过程中写作者数据。
        }
        let Some(target) = target else {
            editor.status = "当前场景没有可编辑湖泊/池塘".to_owned();
            continue;
        };
        match event.outcome {
            NumericInputCommitOutcome::Canceled => {
                editor.status = "已取消水位输入；原水位保持不变".to_owned();
                continue;
            }
            NumericInputCommitOutcome::Rejected => {
                reject_water_level_input(&mut editor, "水位不是有效数字，已恢复原值");
                continue;
            }
            NumericInputCommitOutcome::Accepted if !event.edited => {
                continue; // 未编辑失焦不得把高精度作者值悄悄量化为输入框的三位小数。
            }
            NumericInputCommitOutcome::Accepted => {}
        }
        let Some(water_level) = event.value.as_f32() else {
            reject_water_level_input(&mut editor, "水位输入控件返回了非浮点值，已保留原水位");
            continue;
        };
        if !water_level.is_finite()
            || !(MIN_WATER_LEVEL_METERS..=MAX_WATER_LEVEL_METERS).contains(&water_level)
        {
            reject_water_level_input(
                &mut editor,
                format!(
                    "水位必须是{MIN_WATER_LEVEL_METERS:.0}～{MAX_WATER_LEVEL_METERS:.0}m之间的有限数字；原值未修改"
                ),
            );
            continue; // 业务层拒绝越界值，不让公共控件的格式化悄悄改变正式数据。
        }
        editor.water_level_set_requested = Some(WaterLevelSetRequest {
            target,
            water_level,
        }); // 作者域随后在同一Input阶段复核身份、登记撤销并推进正式GPU水面修订。
    }
    for event in sensitivity_changed.read() {
        if event.entity == input_entity {
            editor.status = format!("正在调整水位拖动灵敏度：×{:.3}", event.value); // 水位数字继续显示实际米数，状态栏实时说明右拖倍率。
        }
    }
    for event in sensitivity_committed.read() {
        if event.entity != input_entity {
            continue;
        }
        NumericProperty::commit_sensitivity(&mut settings, SceneEditorScrubField::WaterLevel, event.after);
        let value = NumericProperty::sensitivity(&settings, SceneEditorScrubField::WaterLevel);
        editor.status = format!("水位拖动灵敏度已设为 ×{value:.3}");
    }
}

/// 把当前草稿水位与可用性回写公共控件；活动编辑期间绝不覆盖用户缓冲。
pub(crate) fn sync_water_level_input(
    modals: crate::ui::input_ownership::EditorModals,
    mut fields: NumericFieldSync,
    editor: Res<SceneEditorState>,
    session: Res<EditorAuthoringSession>,
    settings: Res<EditorSettings>,
    mut inputs: Query<
        (
            Entity,
            &NumericInputValue,
            Has<NumericInputDisabled>,
            &mut NumericInputScrubConfig,
        ),
        With<SceneEditorWaterLevelInput>,
    >,
) {
    let Ok((input_entity, current, disabled, scrub)) = inputs.single_mut() else {
        return;
    };
    let selected = selected_water_layer(&editor, &session);
    let should_enable = !modals.blocks_scene_edit(&editor)
        && !session.saving
        && selected.is_some_and(|(_, layer)| session.draft.as_ref().is_some_and(|draft|
            crate::authoring::water_canvas::layer_edit_error(draft, &layer.id).is_none()));
    fields.sync_sensitivity(input_entity, scrub, &settings, SceneEditorScrubField::WaterLevel);
    let target = selected.map_or(0.0, |(_, layer)| {
        round_to_decimals(layer.water_level, WATER_LEVEL_INPUT_DECIMALS)
    });
    fields.sync(input_entity, current, disabled, should_enable, Some(NumericValue::F32(target)), NumericRefresh::Idle);
}

#[cfg(test)]
mod tests {
    use super::*; // 验证水位业务边界独立于渲染与完整编辑器场景。

    #[test]
    fn millimeter_precision_preserves_signed_water_levels() {
        assert_eq!(round_to_decimals(-2.75, WATER_LEVEL_INPUT_DECIMALS), -2.75);
        assert_eq!(
            round_to_decimals(37.125, WATER_LEVEL_INPUT_DECIMALS),
            37.125
        );
    }

    #[test]
    fn editor_water_level_range_rejects_non_finite_and_outside_values() {
        let accepted = |value: f32| {
            value.is_finite() && (MIN_WATER_LEVEL_METERS..=MAX_WATER_LEVEL_METERS).contains(&value)
        };
        assert!(accepted(-10_000.0));
        assert!(accepted(10_000.0));
        assert!(!accepted(-10_000.001));
        assert!(!accepted(10_000.001));
        assert!(!accepted(f32::NAN));
        assert!(!accepted(f32::INFINITY));
    }

    #[test]
    fn water_level_input_spec_matches_authoring_range_and_scrub_step() {
        let property = water_level_property();
        let spec = property.input;
        assert_eq!(property.scrub.drag_step, WATER_LEVEL_SCRUB_STEP);
        assert_eq!((property.scrub.minimum, property.scrub.maximum), (MIN_WATER_LEVEL_METERS, MAX_WATER_LEVEL_METERS));
        assert_eq!(
            spec.min.and_then(NumericValue::as_f32),
            Some(MIN_WATER_LEVEL_METERS)
        );
        assert_eq!(
            spec.max.and_then(NumericValue::as_f32),
            Some(MAX_WATER_LEVEL_METERS)
        );
        assert_eq!(
            spec.step.and_then(NumericValue::as_f32),
            Some(WATER_LEVEL_SCRUB_STEP)
        );
    }

    #[test]
    fn water_level_rebinding_cancels_same_frame_commit_from_the_old_revision() {
        let mut app = App::new();
        let mut draft = crate::authoring::test_heightfield_draft(std::sync::Arc::new(vec![0; 121]));
        draft.water = Some(crate::authoring::water_asset_with_layer_for_tests(&draft.scene_id, "scenes/test"));
        let root = app.world_mut().spawn(SceneEditorWaterLevelInput).id();
        app.insert_resource(SceneEditorState { open: true, selected_water_layer: 0, ..default() })
            .init_resource::<EditorAuthoringSession>()
            .init_resource::<EditorSettings>()
            .insert_resource(ActiveNumericInput { entity: Some(root) })
            .add_message::<NumericInputCommitted>()
            .add_message::<NumericInputScrubSensitivityChanged>()
            .add_message::<NumericInputScrubSensitivityCommitted>()
            .add_message::<NumericInputSetValue>()
            .add_systems(Update, handle_water_level_input);
        app.world_mut().resource_mut::<EditorAuthoringSession>().draft = Some(draft);
        app.update();
        assert!(app.world().resource::<SceneEditorState>().water_level_input_target.is_some());

        app.world_mut().resource_mut::<EditorAuthoringSession>().revision += 1;
        app.world_mut().write_message(NumericInputCommitted {
            entity: root, value: NumericValue::F32(12.5), outcome: NumericInputCommitOutcome::Accepted,
            source: NumericInputCommitSource::Text, changed: true, edited: true,
        });
        app.update();
        let editor = app.world().resource::<SceneEditorState>();
        assert!(editor.water_level_input_target.is_none() && editor.water_level_set_requested.is_none());
        let mut resets = app.world_mut().resource_mut::<Messages<NumericInputSetValue>>();
        assert!(resets.drain().any(|reset| reset.entity == root && reset.cancel_edit));
    }

    #[test]
    fn first_focus_binds_but_an_existing_binding_cannot_cross_authoring_identity() {
        let scene = SceneId::parse("MAP-a").unwrap();
        let other = SceneId::parse("MAP-b").unwrap();
        let river = WaterLevelInputTarget { scene_id: scene.clone(), layer_id: "river".into(), authoring_revision: 7 };
        let selection = Some((&scene, "river", 7));
        assert!(!water_level_binding_is_stale(None, selection));
        assert!(!water_level_binding_is_stale(Some(&river), selection));
        assert!(water_level_binding_is_stale(Some(&river), Some((&scene, "pond", 7))));
        assert!(water_level_binding_is_stale(Some(&river), Some((&other, "river", 7))));
        assert!(water_level_binding_is_stale(Some(&river), Some((&scene, "river", 8))));
        assert!(water_level_binding_is_stale(Some(&river), None));
    }
}
