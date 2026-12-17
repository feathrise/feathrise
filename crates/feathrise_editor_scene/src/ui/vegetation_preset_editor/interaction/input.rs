//! 植被表单接收官方文本及公共数值控件的提交，统一更新活动草稿。

use feathrise_editor_core::PresetWorkspaceState;
use super::super::types::{PresetEditorFieldText, PresetNumericField, PresetReferenceOwner};
use crate::ui::text_input::EditorTextInputGuard; // 同帧候选事件保护业务快捷键。
use bevy::input::keyboard::{Key, KeyboardInput}; // 逻辑字符与按键分别处理。
use bevy::prelude::*; // 消息、资源和当前键盘修饰键。
use bevy::text::EditableText; // 中文、选区和剪贴板由官方组件处理。
use bevy::window::{PrimaryWindow, Window}; // 中文候选与窗口IME所有权。
use feathrise_editor_ui::{
    ActiveNumericInput, ActiveNumericInputScrub, NumericInputCommitOutcome, NumericInputCommitSource,
    NumericInputCommitted, NumericInputConfig, NumericInputDisabled, format_numeric_value,
};

use super::super::fields::{commit_field, field_value}; // 唯一强类型字段读写入口。
use super::super::types::{PresetField, VegetationPresetEditorState}; // 沿用所有预设的单缓冲状态。
use crate::resources::{SceneBrowserState, SceneEditorState}; // F12关闭后停止输入并清除焦点。
use crate::ui::actions::set_ime_enabled; // 不另建输入法开关。

/// 单行仍Enter提交；备注Enter换行、Ctrl+Enter提交，IME确认不得多插入一行。
pub(crate) fn handle_text_input(
    // 所有输入先进入当前明确聚焦字段，不修改其他标签。
    mut keyboard_inputs: MessageReader<KeyboardInput>, // 读取本次键盘批次。
    browser: Option<Res<SceneBrowserState>>, // 模态文件夹输入屏蔽底层预设。
    mut focus: ResMut<bevy::input_focus::InputFocus>,  // 原生点击直接聚焦可见文本。
    texts: Query<(Entity, &PresetEditorFieldText, &EditableText)>, // 官方已提交文本唯一来源。
    guard: Res<EditorTextInputGuard>,                  // 候选确认不能同时触发提交。
    keys: Option<Res<ButtonInput<KeyCode>>>,           // 最小无窗口测试可以省略物理修饰键资源。
    numeric: (Option<Res<ActiveNumericInput>>, Option<Res<ActiveNumericInputScrub>>),
    mut state: ResMut<VegetationPresetEditorState>,
    mut workspace: ResMut<PresetWorkspaceState>,    // 当前唯一输入焦点和字符缓冲。
    editor: Res<SceneEditorState>,                       // 只有打开F12时允许作者输入。
    mut windows: Query<&mut Window, With<PrimaryWindow>>, // 聚焦收口时释放主窗口IME。
) {
    if let Some(previous) = state.active_field // 同帧官方编辑先读旧字段，避免切焦点丢末字。
        && let Some((_, _, editable)) = texts.iter().find(|(_, marker, _)| marker.0 == previous)
    {
        // 原业务身份确定唯一来源。
        let value = editable.value().to_string(); // 官方已提交内容不包含预编辑。
        if state.input_buffer != value {
            state.input_buffer = value;
        } // 保存/切字段使用同帧最新文本。
    } // 不依赖InputFocus仍指向旧字段。
    if editor.new_scene_dialog_open
        || browser
            .as_ref()
            .is_some_and(|browser| browser.dialog.is_some())
    {
        // 模态层拥有所有业务快捷键。
        keyboard_inputs.clear(); // 底层字段不处理Enter/Esc。
        return; // 保留底层未提交事务，关闭模态后继续。
    } // 官方焦点稍后由公共模态同步收口。
    if numeric.0.as_ref().is_some_and(|input| input.entity.is_some())
        || numeric.1.as_ref().is_some_and(|input| input.entity.is_some())
    {
        if !guard.block_shortcuts {
            if let Err(error) = commit_pending_input(&mut state, &mut workspace, &mut windows) {
                state.status = error;
            }
            if focus.get().is_some_and(|entity| texts.contains(entity)) { focus.clear(); }
        }
        keyboard_inputs.clear();
        return; // 同一批按键只交给已捕获的公共数值框。
    }
    if editor.open
        && !state.busy()
        && let Some((_, marker, _)) = focus.get().and_then(|entity| texts.get(entity).ok())
    {
        // 子文本点击无需依赖父按钮命中。
        if state.active_field != Some(marker.0) {
            if guard.block_shortcuts {
                keyboard_inputs.clear();
                return;
            } // 组合中禁止切字段，只查询公共官方状态。
            // 当前字段再次点击保持光标和选区。
            if let Err(error) = commit_pending_input(&mut state, &mut workspace, &mut windows) {
                state.status = error;
                keyboard_inputs.clear();
                return;
            } // 切字段先提交原业务值。
            state.active_field = Some(marker.0); // 记录官方已聚焦字段身份。
        } // 后续只镜像新字段官方值。
    } // 不从其它域焦点猜本域输入。
    let Some(field) = state.active_field else {
        // 没有焦点时丢弃旧消息，避免下次聚焦重放字符。
        keyboard_inputs.clear(); // 消费无主键盘消息。
        return; // 没有字段需要修改。
    }; // 本帧字段在进入时冻结。
    if !editor.open || state.active_draft(workspace.active_tab).is_none() || state.busy() {
        // 关闭、换页失效或资产任务期间不保留悬挂焦点。
        clear_input(&mut state, &mut windows); // 一并取消未完成的备注粘贴。
        keyboard_inputs.clear(); // 无效批次不能稍后补写。
        return; // 不再处理当前帧按键。
    } // 正常字段进入相同单缓冲编辑链。
    let Some((_, _, editable)) = focus
        .get()
        .and_then(|entity| texts.get(entity).ok())
        .filter(|(_, marker, _)| marker.0 == field)
    else {
        keyboard_inputs.clear();
        return;
    };
    let value = editable.value().to_string(); // 官方值排除未确认的拼音。
    if state.input_buffer != value { state.input_buffer = value; }
    if guard.block_shortcuts || editable.is_composing() {
        keyboard_inputs.clear();
        return;
    } // 候选确认键只归输入法。
    let control = keys.as_deref().is_some_and(|keys| {
        keys.pressed(KeyCode::ControlLeft) || keys.pressed(KeyCode::ControlRight)
    }); // 左右Ctrl等价。
    for input in keyboard_inputs.read() {
        // 单批次只写当前字段。
        if !input.state.is_pressed() {
            continue;
        } // 键释放不重复插字。
        match &input.logical_key {
            // 特殊键先于普通文本。
            Key::Enter if field == PresetField::Notes && !control => {
                // 官方EditableText负责备注换行，业务系统不重复插字。
            } // Enter只换行，不保存或失焦。
            Key::Enter | Key::Tab => {
                // 单行Enter、备注Ctrl+Enter与Tab只提交草稿。
                match commit_pending_input(&mut state, &mut workspace, &mut windows) {
                    // 保存按钮复用相同收口入口。
                    Ok(()) => {
                        state.status = "字段已提交到当前预设草稿；保存全局预设后写入文件".to_owned()
                    } // 不谎称已写盘。
                    Err(error) => state.status = error, // 无效字段保留输入供修正。
                } // 本次提交结束。
                break; // 不把提交后消息写回已清空焦点。
            } // 明确提交边界。
            Key::Escape => {
                // 无IME候选时Esc只放弃字符修改。
                clear_input(&mut state, &mut windows); // 已提交草稿保持原值。
                state.status = "已放弃本次字符修改；预设草稿保持原值".to_owned(); // 明确取消范围。
                break; // 同帧后续键盘不进入已取消字段。
            } // 单缓冲取消完成。
            _ => {} // 普通字符、删除、光标、选区和剪贴板全部由官方组件处理。
        } // 当前按键处理完毕。
    } // 真实描述仍等待显式提交。
}

/// 左拖过程中由公共控件即时回显；松手或精确输入完成才更新预设草稿和预览。
pub(in super::super) fn handle_numeric_input(
    mut commits: MessageReader<NumericInputCommitted>,
    fields: Query<(&PresetNumericField, &NumericInputConfig), Without<NumericInputDisabled>>,
    parents: Query<&ChildOf>,
    owners: Query<&PresetReferenceOwner>,
    guard: Res<EditorTextInputGuard>,
    browser: Option<Res<SceneBrowserState>>,
    mut state: ResMut<VegetationPresetEditorState>,
    mut workspace: ResMut<PresetWorkspaceState>,
    mut editor: ResMut<SceneEditorState>,
) {
    if numeric_input_disabled(&state, &editor, &guard, browser.as_deref()) {
        commits.clear();
        return;
    }
    let feathrise_editor_core::PresetWorkspaceTab::Vegetation(tab) = workspace.active_tab else { commits.clear(); return; };
    for commit in commits.read() {
        let Ok((field, config)) = fields.get(commit.entity) else { continue; };
        let owner = parents.iter_ancestors(commit.entity).find_map(|entity| owners.get(entity).ok());
        if owner.map(|owner| owner.0) != Some(tab) { continue; } // 标签换页后不允许旧实体改新草稿。
        let status = match commit.outcome {
            // 拖回起点不改变草稿。显式输入当前派生种子允许将它固定为指定值。
            NumericInputCommitOutcome::Accepted
                if commit.changed || (commit.source == NumericInputCommitSource::Text && commit.edited) => {
                let value = format_numeric_value(commit.value, config.0);
                match commit_draft_value(&mut state, &mut workspace, field.0, &value) {
                    Ok(()) => "数值已提交到当前预设草稿".to_owned(),
                    Err(error) => error,
                }
            }
            NumericInputCommitOutcome::Rejected => "数值格式无效，已恢复上次提交的值".to_owned(),
            _ => continue,
        };
        editor.status.clone_from(&status);
        state.status = status;
    }
}

pub(in super::super) fn sync_numeric_availability(
    mut commands: Commands,
    state: Res<VegetationPresetEditorState>,
    editor: Res<SceneEditorState>,
    guard: Res<EditorTextInputGuard>,
    browser: Option<Res<SceneBrowserState>>,
    fields: Query<(Entity, Has<NumericInputDisabled>), With<PresetNumericField>>,
) {
    let disabled = numeric_input_disabled(&state, &editor, &guard, browser.as_deref());
    for (entity, was_disabled) in &fields {
        if disabled != was_disabled {
            if disabled { commands.entity(entity).insert(NumericInputDisabled); }
            else { commands.entity(entity).remove::<NumericInputDisabled>(); }
        }
    }
}

fn numeric_input_disabled(state: &VegetationPresetEditorState, editor: &SceneEditorState, guard: &EditorTextInputGuard, browser: Option<&SceneBrowserState>) -> bool {
    !editor.open || editor.close_requested || editor.pending_scene_transition.is_some()
        || editor.new_scene_dialog_open || browser.is_some_and(|browser| browser.dialog.is_some())
        || state.busy() || guard.block_shortcuts
}

/// 提交活动字符缓冲；备注允许空串并完整保留换行和空白。
pub(in super::super) fn commit_pending_input(
    // 多行备注复用保存、切页和普通离焦链。
    state: &mut VegetationPresetEditorState,
    workspace: &mut PresetWorkspaceState, // 唯一预设会话。
    windows: &mut Query<&mut Window, With<PrimaryWindow>>, // 提交后归还IME。
) -> Result<(), String> {
    // 没有焦点时不修改描述。
    let Some(field) = state.active_field else {
        return Ok(());
    }; // 无焦点提交为空操作。
    let input = state.input_buffer.clone(); // 只冻结当前字段，不克隆全部配置。
    commit_draft_value(state, workspace, field, &input)?;
    clear_input(state, windows);
    Ok(())
}

pub(super) fn commit_draft_value(
    state: &mut VegetationPresetEditorState,
    workspace: &mut PresetWorkspaceState,
    field: PresetField,
    input: &str,
) -> Result<(), String> {
    let draft = state
        .active_draft_mut(workspace.active_tab)
        .ok_or_else(|| "活动预设标签已不存在".to_owned())?; // 不猜另一标签。
    let previous_geometry = matches!(field, PresetField::ScaleMin | PresetField::ScaleMax | PresetField::MeshGroundEmbed | PresetField::MeshPart { .. })
        .then(|| field_value(&draft.descriptor, field).ok()).flatten();
    commit_field(&mut draft.descriptor, field, input)?;
    // 规范化后的值仍相同时保留预览身份，避免同值重输导致模型重载。
    if previous_geometry.is_some_and(|before| field_value(&draft.descriptor, field).is_ok_and(|after| before != after)) {
        draft.mesh_revision = draft.mesh_revision.wrapping_add(1);
    }
    workspace.touch_ui(); // 采用后刷新草稿脏标记。
    Ok(()) // 此处没有磁盘写入。
}

/// 清焦点同时撤销粘贴身份，迟到结果不能写入后来字段。
pub(in super::super) fn clear_input(
    // 单行与多行共用收口行为。
    state: &mut VegetationPresetEditorState, // 当前唯一输入会话。
    windows: &mut Query<&mut Window, With<PrimaryWindow>>, // 主窗口IME状态。
) {
    // 不改任何已提交描述。
    state.active_field = None; // 清除字段拥有者。
    state.input_buffer.clear(); // 丢弃未提交字符。
    set_ime_enabled(windows, false); // 归还窗口输入法。
}

#[cfg(test)] // 用真实KeyboardInput/IME验证多行和提交。
mod tests; // 回归不启动窗口、不读取用户剪贴板。
