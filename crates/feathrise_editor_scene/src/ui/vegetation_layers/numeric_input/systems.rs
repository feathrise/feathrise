//! 植被连续参数的公共控件挂载、输入消费与增量同步系统。

use bevy::prelude::*; // ECS查询、Commands、资源和字体加载。
use feathrise_editor_core::EditorSettings; // 右拖松手持久化字段独立灵敏度。
use feathrise_editor_ui::{
    ActiveNumericInput, NumericFieldSync, NumericInputChanged, NumericInputCommitOutcome,
    NumericInputCommitSource, NumericInputCommitted, NumericInputDisabled, NumericInputScrubConfig,
    NumericInputScrubSensitivityChanged, NumericInputScrubSensitivityCommitted,
    NumericInputSetValue, NumericInputValue, NumericProperty, NumericRefresh, NumericScrubFieldStyle,
    format_numeric_value,
}; // 开箱即用字段拥有完整视觉、输入模型、左右拖和左键单击精确输入。

use crate::authoring::EditorAuthoringSession; // 当前作者草稿、修订、撤销和编译门。
use crate::resources::SceneEditorState; // 当前植被选择与用户可见状态。
use crate::ui::scene::FONT_PATH; // 动态公共字段与F12静态文字使用同一中文字体。

use super::transaction::{
    VegetationNumericFocus, apply_exact_value, apply_scrub_value, begin_scrub, finish_scrub,
    restore_scrub_raw_origin, rollback_scrub, scrub_identity, selected_numeric,
}; // 所有作者变更都通过稳定ID事务边界。
use super::{VegetationNumericInput, VegetationNumericInputSlot, VegetationNumericInputState}; // 根与槽位marker以及唯一焦点/拖动状态。

const VEGETATION_NUMERIC_FIELD_WIDTH: f32 = 206.0; // builder占位宽度；实际根在创建帧适配可调侧栏。

/// Added槽位只生成一次完整公共控件子树，业务不再手工拼标签、填充或命中组件。
pub(crate) fn setup_vegetation_numeric_inputs(
    mut commands: Commands,
    slots: Query<(Entity, &VegetationNumericInputSlot), Added<VegetationNumericInputSlot>>,
    asset_server: Res<AssetServer>,
    settings: Res<EditorSettings>,
) {
    let font: Handle<Font> = feathrise_editor_core::editor_font(&asset_server, FONT_PATH); // 五个字段共享一个字体句柄。
    for (slot, marker) in &slots {
        let kind = marker.0; // 冻结字段身份供根marker、规格和设置槽共同使用。
        let property = kind.property().with_sensitivity(&settings, kind.scrub_field());
        commands.entity(slot).with_children(|parent| {
            property.spawn(
                parent, VegetationNumericInput(kind), font.clone(), kind.initial_value(),
                NumericScrubFieldStyle { width: VEGETATION_NUMERIC_FIELD_WIDTH, height: 24.0, ..default() },
            );
        });
    }
}

/// 左键单击字符编辑提交和右键灵敏度提交；左拖Scrub由独立事务系统收口。
#[allow(clippy::too_many_arguments)] // 输入消息、稳定目标、设置和取消桥均是明确业务边界。
pub(crate) fn handle_vegetation_numeric_input(
    modals: crate::ui::input_ownership::EditorModals,
    mut committed: MessageReader<NumericInputCommitted>,
    mut sensitivity_changed: MessageReader<NumericInputScrubSensitivityChanged>,
    mut sensitivity_committed: MessageReader<NumericInputScrubSensitivityCommitted>,
    active: Res<ActiveNumericInput>,
    inputs: Query<(Entity, &VegetationNumericInput)>,
    mut set_values: MessageWriter<NumericInputSetValue>,
    mut state: ResMut<VegetationNumericInputState>,
    mut editor: ResMut<SceneEditorState>,
    mut session: ResMut<EditorAuthoringSession>,
    mut settings: ResMut<EditorSettings>,
) {
    let blocked = modals.blocks_scene_edit(&editor);
    // 同帧从 A 转向 B 时先消费 A 冻结的目标，再为 B 建立绑定。
    for event in committed.read() {
        let Ok((_, marker)) = inputs.get(event.entity) else {
            continue; // 其他公共数字框的消息由各自业务reader消费。
        };
        if event.source == NumericInputCommitSource::Scrub {
            continue; // 左拖松手只允许事务系统形成一条作者命令。
        }
        let bound_target = state.focus.take_if(|focus| focus.entity == event.entity)
            .map(|focus| focus.target);
        if blocked { continue; }
        match event.outcome {
            NumericInputCommitOutcome::Canceled => {
                editor.status = format!("已取消{}精确输入；原值保持不变", marker.0.label());
                continue;
            }
            NumericInputCommitOutcome::Rejected => {
                editor.status = format!("{}不是有效数字，已恢复原值", marker.0.label());
                continue;
            }
            NumericInputCommitOutcome::Accepted if !event.edited => {
                continue; // 未编辑失焦不得量化或重写作者高精度值。
            }
            NumericInputCommitOutcome::Accepted => {} // 有效字符提交进入作者域完整复核。
        }
        let target = bound_target.or_else(|| {
            selected_numeric(&editor, &session).map(|selected| selected.freeze(marker.0))
        }); // 防御左键单击激活和提交恰好发生在同一帧。
        let Some(target) = target else {
            editor.status = format!("{}提交时没有有效作者目标", marker.0.label());
            continue;
        };
        match apply_exact_value(&mut editor, &mut session, &target, event.value) {
            Ok(true) => {
                editor.status = format!(
                    "{}已精确设为{}；正在编译正式植被结果",
                    marker.0.label(),
                    format_numeric_value(event.value, marker.0.property().input.with_decimals(2)),
                );
            }
            Ok(false) => {
                let value = format_numeric_value(event.value, marker.0.property().input.with_decimals(2));
                editor.status = format!("{}保持{value}", marker.0.label());
            }
            Err(error) => editor.status = error, // 失败不污染草稿、撤销栈或编译修订。
        }
    }

    for event in sensitivity_changed.read() {
        let Ok((_, marker)) = inputs.get(event.entity) else {
            continue;
        };
        editor.status = format!(
            "正在调整{}拖动灵敏度：×{:.3}",
            marker.0.label(),
            event.value
        ); // 数字框继续显示实际业务值，状态栏单独说明倍率。
    }
    for event in sensitivity_committed.read() {
        let Ok((_, marker)) = inputs.get(event.entity) else {
            continue;
        };
        let field = marker.0.scrub_field();
        NumericProperty::commit_sensitivity(&mut settings, field, event.after);
        editor.status = format!(
            "{}拖动灵敏度已设为 ×{:.3}",
            marker.0.label(),
            NumericProperty::sensitivity(&settings, field),
        );
    }

    let Some((entity, marker)) = active.entity.and_then(|entity| inputs.get(entity).ok()) else {
        if state.focus.is_some() { state.focus = None; }
        return;
    };
    let kind = marker.0;
    let selected = selected_numeric(&editor, &session);
    if let Some(selection) = selected.filter(|selection| !blocked && selection.editable(kind)) {
        match state.focus.as_ref().filter(|focus| focus.entity == entity) {
            Some(focus) if focus.target.kind == kind && selection.matches(&focus.target) => return,
            None => {
                state.focus = Some(VegetationNumericFocus { entity, target: selection.freeze(kind) });
                editor.status = format!("正在精确输入{}；Enter或点击空白提交，Esc恢复原值", kind.label());
                return;
            }
            _ => {} // 同一输入根已经换层或换代，不能把旧缓冲直接重新绑定。
        }
    }
    state.focus = None;
    set_values.write(NumericInputSetValue {
        entity,
        value: selected.map_or_else(|| kind.initial_value(), |selection| selection.value(kind)),
        cancel_edit: true,
    });
    editor.status = format!("{}目标已改变或不可编辑，已取消输入", kind.label());
}

/// 消费左拖Changed并实时修改一个小型作者标量，Scrub松手只形成一条完整撤销。
pub(crate) fn apply_vegetation_numeric_scrub(
    modals: crate::ui::input_ownership::EditorModals,
    mut changed: MessageReader<NumericInputChanged>,
    mut committed: MessageReader<NumericInputCommitted>,
    inputs: Query<(Entity, &VegetationNumericInput)>,
    mut state: ResMut<VegetationNumericInputState>,
    mut editor: ResMut<SceneEditorState>,
    mut session: ResMut<EditorAuthoringSession>,
) {
    let blocked = modals.blocks_scene_edit(&editor);
    for event in changed.read() {
        if blocked { continue; }
        let Ok((_, marker)) = inputs.get(event.entity) else {
            continue; // 只消费植被根的左拖实际值。
        };
        if state.scrub_is_aborted() {
            continue; // 外部换代回滚后，同一次物理拖动的第三个及后续Changed不得重新begin。
        }
        if scrub_identity(&state).is_none() {
            match begin_scrub(event.entity, &editor, &session, marker.0) {
                Ok(transaction) => state.scrub = Some(transaction), // 第一次真实变化才冻结起点。
                Err(error) => {
                    state.abort_scrub_until_release(event.entity, marker.0); // 建立失败后的余下Changed全部丢弃。
                    editor.status = error;
                    continue;
                }
            }
        }
        if scrub_identity(&state) != Some((event.entity, marker.0)) {
            if let Some(transaction) = state.scrub.take() {
                rollback_scrub(&mut session, &transaction); // 跨根迟到消息不能遗留无历史参数变化。
            }
            state.abort_scrub_until_release(event.entity, marker.0); // 当前物理捕获根保持拒绝到对应松键。
            editor.status = "植被拖动输入根在事务中途发生变化，已恢复安全起点".to_owned();
            continue;
        }
        let result = {
            let Some(transaction) = state.scrub.as_mut() else {
                continue;
            };
            apply_scrub_value(&editor, &mut session, transaction, event.value)
        };
        match result {
            Ok(true) => {
                editor.status = format!(
                    "正在拖动{}：{}；松手后编译一次正式结果",
                    marker.0.label(),
                    format_numeric_value(event.value, marker.0.property().input.with_decimals(2)),
                ); // 列表文字随草稿Changed即时刷新，正式大图编译仍等待松手。
            }
            Ok(false) => {} // 同一吸附档不重复更新状态或分配快照。
            Err(error) => {
                if let Some(transaction) = state.scrub.take() {
                    rollback_scrub(&mut session, &transaction); // 目标失效时恢复仍由本拖动拥有的值。
                    state.abort_scrub_until_release(transaction.entity, transaction.target.kind); // 外部修订/场景换代后吞掉余下物理Changed。
                }
                editor.status = error;
            }
        }
    }

    for event in committed.read() {
        let Ok((_, marker)) = inputs.get(event.entity) else {
            continue;
        };
        if event.source != NumericInputCommitSource::Scrub {
            continue; // 左键单击精确输入由前一系统处理。
        }
        if state.release_aborted_scrub(event.entity, marker.0) {
            continue; // 异常事务已owned-field回滚；松键只清拒绝门，不进入finish或编译。
        }
        let Some(transaction) = state.scrub.take() else {
            continue; // 未越过阈值或未改变吸附档不建立作者事务。
        };
        if blocked || transaction.entity != event.entity || transaction.target.kind != marker.0 {
            rollback_scrub(&mut session, &transaction);
            editor.status = "植被拖动结束消息与活动事务不匹配，已恢复安全起点".to_owned();
            continue;
        }
        if !event.changed {
            match restore_scrub_raw_origin(&mut session, &transaction) {
                Ok(true) => {
                    editor.status =
                        format!("{}已拖回显示起点；作者原始精度保持不变", marker.0.label()); // 只恢复草稿raw，不压入历史、不标dirty也不启动正式编译。
                }
                Ok(false) => {
                    editor.status = format!(
                        "{}拖动结束前当前字段已被后来作者状态接管；未覆盖其结果",
                        marker.0.label()
                    ); // 外部同字段后写值优先于旧拖动raw起点。
                }
                Err(error) => {
                    editor.status = format!(
                        "{}拖回显示起点时恢复作者精度失败：{error}",
                        marker.0.label()
                    )
                } // 损坏冻结快照必须明确报告而不是伪称没有修改。
            }
            continue; // 共享 UI 控件显示起终点相同，本次不进入正式finish与编译链。
        }
        match finish_scrub(&mut editor, &mut session, transaction) {
            Ok(true) => {
                editor.status = format!("{}拖动已应用；正在编译正式植被结果", marker.0.label());
            }
            Ok(false) => {
                editor.status = format!("{}已拖回原值；未产生场景修改", marker.0.label());
            }
            Err(error) => editor.status = error, // 校验失败已由事务恢复起点。
        }
    }
}

/// 撤销、切层、规则切换和设置加载后原地同步值、禁用状态与下一次拖动倍率。
#[allow(clippy::too_many_arguments)] // 四类公共模型状态需要在一个稳定遍历中保持一致。
pub(crate) fn sync_vegetation_numeric_inputs(
    modals: crate::ui::input_ownership::EditorModals,
    mut fields: NumericFieldSync,
    mut editor: ResMut<SceneEditorState>,
    mut session: ResMut<EditorAuthoringSession>,
    settings: Res<EditorSettings>,
    mut state: ResMut<VegetationNumericInputState>,
    mut inputs: Query<(
        Entity,
        &VegetationNumericInput,
        &NumericInputValue,
        &mut NumericInputScrubConfig,
        Has<NumericInputDisabled>,
    )>,
) {
    let blocked = modals.blocks_scene_edit(&editor);
    let scrub_needs_fallback = state.scrub.as_ref().is_some_and(|transaction| {
        let root_matches = inputs
            .get(transaction.entity)
            .ok()
            .is_some_and(|(_, marker, _, _, _)| marker.0 == transaction.target.kind); // 根换代不能把旧事务串到同位置的新字段。
        let target_matches = selected_numeric(&editor, &session).is_some_and(|selected| {
            selected.matches(&transaction.target) && selected.editable(transaction.target.kind)
        }); // 场景、稳定层组、修订、锁定和规则必须仍连续。
        blocked
            || session.saving
            || fields.active_scrub.entity != Some(transaction.entity)
            || !root_matches
            || !target_matches
    }); // 强制隐藏、根/场景换代或物理捕获消失时必须先owned-field恢复，不能直接drop live事务。
    if scrub_needs_fallback {
        let transaction = state.scrub.take().expect("上方已确认存在orphaned植被拖动"); // 保留完整raw起点直到恢复结束。
        let captured_root_still_current = fields.active_scrub.entity == Some(transaction.entity)
            && inputs
                .get(transaction.entity)
                .ok()
                .is_some_and(|(_, marker, _, _, _)| marker.0 == transaction.target.kind); // 无MouseMotion的外部revision也可能在原左键仍按住时触发fallback。
        match restore_scrub_raw_origin(&mut session, &transaction) {
            Ok(true) => {
                if editor.open {
                    editor.status = format!(
                        "{}拖动目标已换代；未提交的实时值已恢复",
                        transaction.target.kind.label()
                    ); // Presentation兜底不压历史、不标dirty也不启动编译。
                }
            }
            Ok(false) => {} // 同字段已被外部作者接管或场景已卸载时保持其权威结果。
            Err(error) => {
                editor.status = format!(
                    "{}拖动目标换代且raw恢复失败：{error}",
                    transaction.target.kind.label()
                ); // 损坏事务明确报告，仍释放旧身份防止跨场景写入。
            }
        }
        if captured_root_still_current {
            state.abort_scrub_until_release(transaction.entity, transaction.target.kind); // Presentation回滚后继续吞同次拖动的后续Changed。
        } else {
            state.aborted_scrub = None; // 根或物理捕获真正消失时旧release不会到达。
        }
    }
    if !editor.open {
        state.focus = None; // 强制隐藏后精确字符稳定身份也不能跨会话保留。
        state.aborted_scrub = None; // 关闭会话释放任何尚在等待旧release的拒绝门。
    } else if let Some((entity, kind)) = state.aborted_scrub {
        let aborted_root_is_current = fields.active_scrub.entity == Some(entity)
            && inputs
                .get(entity)
                .ok()
                .is_some_and(|(_, marker, _, _, _)| marker.0 == kind); // 原业务根和物理捕获都存在才继续等待松键。
        if !aborted_root_is_current {
            state.aborted_scrub = None; // 根换代后旧release不会到达，安全解除拒绝门。
        }
    }
    let selected = selected_numeric(&editor, &session);
    for (entity, marker, current, scrub, disabled) in &mut inputs {
        let enabled = !blocked && selected.is_some_and(|selected| selected.editable(marker.0));
        let target = selected.map_or_else(|| marker.0.initial_value(), |selected| selected.value(marker.0));
        fields.sync_sensitivity(entity, scrub, &settings, marker.0.scrub_field());
        fields.sync(entity, current, disabled, enabled, Some(target), NumericRefresh::Idle);
    }
}
