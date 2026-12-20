//! 建筑名称和连接标识沿用 EditableText，业务侧只处理提交、取消和输入法归属。

use super::*; // 复用父模块的字段、输入法、草稿与工作区协议。

/// 只处理官方文本框的提交、取消和组合态。
#[allow(clippy::too_many_arguments)] // 输入所有权需要同时核对模态、官方焦点、草稿和窗口。
pub(in crate::ui::building_presets) fn handle_text_input(
    ops: Res<BuildingOperations>,
    mut keyboard_inputs: MessageReader<KeyboardInput>,
    fields: Query<(Entity, &EditableText, &BuildingPresetButton)>, // 当前活动名称或连接技术字段。
    modal_browser: Option<Res<crate::resources::SceneBrowserState>>, // 文件夹模态独占快捷键。
    numeric: Option<Res<feathrise_editor_ui::ActiveNumericInput>>, // 专业数值弹框优先。
    guard: Res<EditorTextInputGuard>,                              // 输入法确认帧继续保护业务键。
    mut input_focus: ResMut<InputFocus>,                           // 成功或取消后释放建筑名称焦点。
    mut state: ResMut<BuildingPresetEditorState>,                  // 活动字段和缓冲。
    mut workspace: ResMut<PresetWorkspaceState>,                   // 当前标签身份。
    editor: Res<SceneEditorState>,                                 // F12 与模态状态。
    mut windows: Query<&mut Window, With<PrimaryWindow>>,          // IME 开关。
) {
    let Some(field) = state.active_field.filter(|field| field.accepts_text()) else {
        keyboard_inputs.clear();
        return; // 本域无输入会话时不积压消息。
    };
    if !editor.open || state.active_draft(workspace.active_tab).is_none() || state.busy() {
        if fields
            .iter()
            .any(|(entity, _, _)| input_focus.get() == Some(entity))
        {
            input_focus.clear(); // 只释放本域真实文本实体。
        }
        clear_input(&mut state, &mut windows);
        keyboard_inputs.clear();
        return; // 失效标签或任务期间绝不提交旧缓冲。
    }
    let Some((entity, editable, _)) = fields
        .iter()
        .find(|(_, _, button)| button.0 == BuildingPresetAction::Focus(field))
    else {
        keyboard_inputs.clear();
        return;
    };
    let value = editable.value().to_string();
    if state.input_buffer != value {
        state.input_buffer = value;
    }
    if input_focus.get() != Some(entity)
        || editable.is_composing()
        || (field.accepts_ime() && guard.block_shortcuts)
        || editor.new_scene_dialog_open
        || modal_browser
            .as_ref()
            .is_some_and(|browser| browser.dialog.is_some())
        || numeric.as_ref().is_some_and(|input| input.entity.is_some())
    {
        keyboard_inputs.clear();
        return;
    }
    for input in keyboard_inputs
        .read()
        .filter(|input| input.state.is_pressed())
    {
        match input.logical_key {
            Key::Enter | Key::Tab => {
                match commit_pending_input(&ops, &mut state, &mut workspace, &mut windows) {
                    Ok(()) => {
                        input_focus.clear();
                        state.status = "建筑字段已提交到当前草稿".to_owned();
                    }
                    Err(error) => state.status = error,
                }
            }
            Key::Escape => {
                input_focus.clear();
                clear_input(&mut state, &mut windows);
                state.status = "已放弃本次建筑字段修改".to_owned();
                touch(&mut state, &mut workspace);
            }
            _ => continue,
        }
        break;
    }
    keyboard_inputs.clear();
}

/// 按钮和数值框获取焦点前，先提交原文本。数值输入由公共控件在失焦时独立提交。
pub(in crate::ui::building_presets) fn commit_pending_input(
    ops: &BuildingOperations,
    state: &mut BuildingPresetEditorState,
    workspace: &mut PresetWorkspaceState,
    windows: &mut Query<&mut Window, With<PrimaryWindow>>,
) -> Result<(), String> {
    let Some(field) = state.active_field else {
        return Ok(()); // 普通按钮无需额外工作。
    };
    if !field.accepts_text() {
        return Err(state.status.clone());
    }
    let input = state.input_buffer.clone(); // 避免借用草稿时继续借用状态缓冲。
    let draft = state
        .active_draft_mut(workspace.active_tab)
        .ok_or_else(|| "活动建筑预设标签已不存在".to_owned())?;
    (ops.commit_text)(&mut draft.descriptor, field, &input)?;
    clear_input(state, windows);
    touch(state, workspace);
    Ok(())
}

/// 清除字段身份和窗口输入法状态。
pub(super) fn clear_input(
    state: &mut BuildingPresetEditorState,
    windows: &mut Query<&mut Window, With<PrimaryWindow>>,
) {
    state.active_field = None;
    state.input_buffer.clear();
    set_ime_enabled(windows, false);
}

/// 生成目录内唯一的新建筑规范身份。
pub(super) fn unique_id(registry: &BuildingPresetRegistry) -> String {
    let millis = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_millis();
    let base = format!("building-{millis}");
    if registry.resolve(&base).is_none() {
        return base;
    }
    (2_u32..)
        .map(|suffix| format!("{base}-{suffix}"))
        .find(|candidate| registry.resolve(candidate).is_none())
        .expect("u32 后缀空间足以形成新建筑预设 ID")
}

/// 从相对资产路径生成可继续编辑的短名称。
pub(super) fn label_from_asset_path(path: &str) -> String {
    let file = path.rsplit('/').next().unwrap_or(path); // 项目资产路径统一使用正斜杠。
    let stem = file.rsplit_once('.').map_or(file, |(stem, _)| stem);
    let label: String = stem.chars().take(128).collect(); // 与目录文字上限一致。
    if label.trim().is_empty() {
        "新建筑".to_owned()
    } else {
        label
    }
}

/// 同时推进建筑局部修订与中央共享工作区修订。
pub(super) fn touch(state: &mut BuildingPresetEditorState, workspace: &mut PresetWorkspaceState) {
    state.touch_ui();
    workspace.touch_ui(); // 唯一中央壳只观察共享修订。
}
