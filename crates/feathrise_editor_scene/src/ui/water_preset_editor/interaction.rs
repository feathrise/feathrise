//! 水体预设选择、中央标签输入、贴图绑定和静水层引用应用。

use crate::ui::text_input::EditorTextInputGuard; // 保护候选确认所在帧。
use bevy::input::keyboard::{Key, KeyboardInput};
use bevy::input_focus::{FocusCause, InputFocus}; // 使用主菜单已验证的官方焦点。
use bevy::prelude::*;
use bevy::text::EditableText; // 业务只读取已确认文本。
use bevy::window::{PrimaryWindow, Window};
use feathrise_scene_content::WaterPresetRegistry;

use super::assets::set_texture;
use super::fields::{commit_field, field_value};
use super::ids::unique_id;
use super::persistence::{start_delete, start_upsert};
use super::types::{
    WaterDraft, WaterDraftMode, WaterPresetAction, WaterPresetButton, WaterPresetEditorState,
    WaterPresetField, WaterSection,
};
use crate::authoring::{EditorAuthoringSession, EditorCommand};
use crate::resources::SceneEditorState;
use crate::types::EditorTool;
use crate::ui::actions::set_ime_enabled;
use crate::ui::vegetation_preset_editor::{PresetWorkspaceTab, VegetationPresetEditorState};

#[allow(clippy::too_many_arguments)]
pub(super) fn handle_buttons(
    buttons: Query<(Entity, &feathrise_editor_ui::EditorButtonClick, &WaterPresetButton), Changed<feathrise_editor_ui::EditorButtonClick>>, // 点击目标就是官方输入实体。
    fields: Query<&EditableText, With<WaterPresetButton>>, // 检查当前真实候选状态。
    guard: Res<EditorTextInputGuard>,                      // 候选确认所在帧不允许按钮提前保存。
    mut input_focus: ResMut<InputFocus>,                   // 切换业务字段时同步官方焦点。
    clock: Res<Time<Real>>,
    mut state: ResMut<WaterPresetEditorState>,
    mut workspace: ResMut<VegetationPresetEditorState>,
    mut editor: ResMut<SceneEditorState>,
    registry: Option<Res<WaterPresetRegistry>>,
    mut session: ResMut<EditorAuthoringSession>,
    mut windows: Query<&mut Window, With<PrimaryWindow>>,
) {
    if !editor.open {
        return;
    }
    for (entity, interaction, button) in &buttons {
        // 保留点击实体身份。
        if !interaction.is_clicked() {
            continue;
        }
        let action = button.0;
        if matches!(action, WaterPresetAction::TogglePreview | WaterPresetAction::TogglePlayback) {
            // 查看样品是文档内的显示操作，保留正在编辑的字段与未完成的输入。
            if let PresetWorkspaceTab::Water(id) = workspace.active_tab
                && let Some(tab) = state.tabs.iter_mut().find(|tab| tab.id == id)
            {
                if action == WaterPresetAction::TogglePreview {
                    tab.preview_collapsed = !tab.preview_collapsed;
                } else if let Some(phase) = tab.paused_at.take() {
                    tab.time_offset = clock.elapsed_secs() - phase;
                } else {
                    tab.paused_at = Some(tab.sample_time(clock.elapsed_secs()));
                }
                state.touch_ui();
            }
            continue;
        }
        if matches!(action, WaterPresetAction::FocusName)
            && state.active_field == Some(WaterPresetField::Label)
        {
            // 重复点击仅移动官方光标。
            input_focus.set(entity, FocusCause::Navigated); // 保留选区与候选。
            continue; // 不重复提交或重建输入框。
        } // 其他动作继续业务处理。
        if state.active_field == Some(WaterPresetField::Label)
            && (guard.block_shortcuts || fields.iter().any(EditableText::is_composing))
            && !matches!(
                action,
                WaterPresetAction::CloseTab(_)
            )
        {
            // 候选不能提前进入草稿。
            state.status = "请先确认输入法候选".to_owned(); // 告知阻止提交的原因。
            editor.status = state.status.clone(); // 同步状态栏。
            continue; // 保持当前输入会话。
        } // 取消仍可放弃候选。

        if state.active_field == Some(WaterPresetField::Label)
            && let Ok(editable) = fields.single()
        {
            // 点击按钮时直接取官方已确认值，避免焦点先变导致缓冲落后一帧。
            state.input_buffer = editable.value().to_string(); // 保存与数值切换都提交完整名称。
        } // 非名称输入继续使用原缓冲。
        if !matches!(action, WaterPresetAction::DeleteSelected) {
            state.delete_confirmation_id = None;
        }
        if !matches!(
            action,
            WaterPresetAction::CloseTab(_)
        ) && let Err(error) = commit_pending_input(
            &mut state,
            workspace.active_tab,
            &mut windows,
        ) {
            state.status = error;
            editor.status = state.status.clone();
            continue;
        }
        if !matches!(action, WaterPresetAction::FocusName | WaterPresetAction::CloseTab(_)) {
            input_focus.clear();
        } // 验证成功或取消后才释放焦点，错误继续保留名称编辑。
        if let Err(error) = dispatch_action(
            action,
            &mut state,
            &mut workspace,
            &mut editor,
            registry.as_deref(),
            &mut session,
            &mut windows,
        ) {
            state.status = error;
        }
        if matches!(action, WaterPresetAction::FocusName)
            && state.active_field == Some(WaterPresetField::Label)
        {
            // 名称成功激活后才设置官方焦点。
            input_focus.set(entity, FocusCause::Navigated); // 聚焦真实可见输入框。
        } // 数值输入不占用官方中文焦点。
        editor.status = state.status.clone();
    }
}

#[allow(clippy::too_many_arguments)]
fn dispatch_action(
    action: WaterPresetAction,
    state: &mut WaterPresetEditorState,
    workspace: &mut VegetationPresetEditorState,
    editor: &mut SceneEditorState,
    registry: Option<&WaterPresetRegistry>,
    session: &mut EditorAuthoringSession,
    windows: &mut Query<&mut Window, With<PrimaryWindow>>,
) -> Result<(), String> {
    match action {
        WaterPresetAction::SelectPreset(index) => select_preset(index, state, editor, registry),
        WaterPresetAction::Create => create_preset(state, workspace, registry),
        WaterPresetAction::EditSelected => edit_selected(state, workspace, editor, registry),
        WaterPresetAction::DeleteSelected => delete_selected(state, editor, registry, session),
        WaterPresetAction::ApplyToSelectedStillWater => {
            apply_to_selected_still_water(state, editor, registry, session)
        }
        WaterPresetAction::ActivateTab(id) => activate_tab(state, workspace, id, windows),
        WaterPresetAction::CloseTab(id) => close_tab(state, workspace, id, windows),
        WaterPresetAction::Section(section) => switch_section(state, workspace, section),
        WaterPresetAction::FocusName => focus_name(state, workspace, windows),
        WaterPresetAction::ApplySelectedAsset(layer) => {
            set_texture(state, workspace, editor, layer, false)
        }
        WaterPresetAction::ClearTexture(layer) => {
            set_texture(state, workspace, editor, layer, true)
        }
        WaterPresetAction::ToggleColorPicker => {
            if let PresetWorkspaceTab::Water(id) = workspace.active_tab
                && let Some(tab) = state.tabs.iter_mut().find(|tab| tab.id == id)
            {
                tab.color_picker_open = !tab.color_picker_open;
                state.touch_ui();
            }
            Ok(())
        }
        WaterPresetAction::TogglePreview | WaterPresetAction::TogglePlayback => unreachable!(),
    }
}

/// 公共保存接收时复核标签。合法的待提交字段与当前草稿一起进入原目录写入事务。
pub(super) fn handle_save(
    mut requests: MessageReader<super::SaveWaterPreset>,
    numeric: (Option<Res<feathrise_editor_ui::ActiveNumericInput>>, Query<&super::WaterNumericField>,
        Option<ResMut<Messages<feathrise_editor_ui::NumericInputSetValue>>>),
    guard: Res<EditorTextInputGuard>,
    fields: Query<(Entity, &EditableText), With<WaterPresetButton>>,
    mut focus: ResMut<InputFocus>,
    mut state: ResMut<WaterPresetEditorState>,
    workspace: Res<VegetationPresetEditorState>,
    mut editor: ResMut<SceneEditorState>,
    registry: Option<Res<WaterPresetRegistry>>,
    mut windows: Query<&mut Window, With<PrimaryWindow>>,
) {
    let active = workspace.active_tab;
    let requested = requests.read().any(|request| active == PresetWorkspaceTab::Water(request.0));
    requests.clear();
    if !requested || !editor.open || state.busy() || guard.block_shortcuts { return; }
    let name = fields.single().ok();
    if state.active_field == Some(WaterPresetField::Label) && let Some((_, field)) = name {
        if field.is_composing() { return; }
        state.input_buffer = field.value().to_string();
    }
    state.delete_confirmation_id = None;
    let result = commit_pending_input(&mut state, active, &mut windows)
        .and_then(|()| {
            if name.is_some_and(|(entity, _)| focus.get() == Some(entity)) { focus.clear(); }
            save_draft(&mut state, &workspace, registry.as_deref())
        });
    // Ctrl+S 可在公共数值框仍持有精确输入时发生。成功后归还该控件，避免重开旧缓冲。
    let (owner, bindings, updates) = numeric;
    if result.is_ok() && let Some(entity) = owner.and_then(|input| input.entity)
        && let Ok(binding) = bindings.get(entity) && active == PresetWorkspaceTab::Water(binding.tab)
        && let Some(value) = state.active_draft(active).and_then(|d| super::fields::number(&d.descriptor, binding.field))
        && let Some(mut updates) = updates {
        updates.write(feathrise_editor_ui::NumericInputSetValue { entity,
            value: feathrise_editor_ui::NumericValue::F32(value), cancel_edit: true });
    }
    if let Err(error) = result {
        state.status = error;
        state.record_save_warning(&mut editor, active);
    }
    editor.status = state.status.clone();
}

fn select_preset(
    index: usize,
    state: &mut WaterPresetEditorState,
    editor: &mut SceneEditorState,
    registry: Option<&WaterPresetRegistry>,
) -> Result<(), String> {
    let registry = registry.ok_or_else(|| "水体预设目录尚未加载".to_owned())?;
    let preset = registry
        .presets()
        .get(index)
        .ok_or_else(|| "水体预设列表已热更，请等待界面同步".to_owned())?;
    editor.water_selected_preset_id = Some(preset.id.clone());
    state.status = format!(
        "已选择“{}”；可应用到当前静水体或用于新建静水体",
        preset.label
    );
    Ok(())
}

fn create_preset(
    state: &mut WaterPresetEditorState,
    workspace: &mut VegetationPresetEditorState,
    registry: Option<&WaterPresetRegistry>,
) -> Result<(), String> {
    if state.busy() {
        return Err("水体目录任务进行中，暂不能新建".to_owned());
    }
    let registry = registry.ok_or_else(|| "水体预设目录尚未加载".to_owned())?;
    let mut descriptor = registry
        .presets()
        .first()
        .cloned()
        .unwrap_or_else(super::defaults::new_descriptor);
    descriptor.id = unique_id(registry);
    descriptor.aliases.clear();
    descriptor.label = "新水体预设".to_owned();
    let id = state.open_draft(WaterDraft::new(WaterDraftMode::Create, descriptor));
    workspace.active_tab = PresetWorkspaceTab::Water(id);
    touch(state, workspace);
    state.status = "已打开新水体标签；四层波浪与两层微法线均可独立编辑".to_owned();
    Ok(())
}

fn edit_selected(
    state: &mut WaterPresetEditorState,
    workspace: &mut VegetationPresetEditorState,
    editor: &SceneEditorState,
    registry: Option<&WaterPresetRegistry>,
) -> Result<(), String> {
    if state.busy() {
        return Err("水体目录任务进行中，暂不能编辑".to_owned());
    }
    let registry = registry.ok_or_else(|| "水体预设目录尚未加载".to_owned())?;
    let id = editor
        .water_selected_preset_id
        .as_deref()
        .ok_or_else(|| "请先点击左栏一个水体预设".to_owned())?;
    let preset = registry
        .resolve(id)
        .ok_or_else(|| format!("所选水体预设{id}已不存在"))?
        .clone();
    let label = preset.label.clone();
    let tab_id = state.open_draft(WaterDraft::new(
        WaterDraftMode::Edit {
            original_id: preset.id.clone(),
        },
        preset,
    ));
    workspace.active_tab = PresetWorkspaceTab::Water(tab_id);
    touch(state, workspace);
    state.status = format!("已在中央打开“{label}”完整水体编辑标签");
    Ok(())
}

fn delete_selected(
    state: &mut WaterPresetEditorState,
    editor: &SceneEditorState,
    registry: Option<&WaterPresetRegistry>,
    session: &mut EditorAuthoringSession,
) -> Result<(), String> {
    if state.delete_preflight.take().is_some() {
        session.water_preset_delete_pending = false;
        state.status = "已取消水体预设删除检查，没有写入文件".into();
        return Ok(());
    }
    if state.busy() {
        return Err("水体目录任务进行中，暂不能删除".to_owned());
    }
    let registry = registry.ok_or_else(|| "水体预设目录尚未加载".to_owned())?;
    let id = editor
        .water_selected_preset_id
        .as_deref()
        .ok_or_else(|| "请先点击左栏一个水体预设".to_owned())?;
    let preset = registry
        .resolve(id)
        .ok_or_else(|| "所选预设已不存在".to_owned())?;
    if state.tabs.iter().any(|tab| {
        matches!(&tab.draft.mode, WaterDraftMode::Edit { original_id } if original_id == &preset.id)
    }) {
        return Err("该水体预设仍在中央编辑标签中；请先关闭标签".to_owned());
    }
    if state.delete_confirmation_id.as_deref() != Some(preset.id.as_str()) {
        state.delete_confirmation_id = Some(preset.id.clone());
        state.status = format!(
            "再次点击删除确认移除「{}」；任何场景引用都会自动阻止",
            preset.label
        );
        return Ok(());
    }
    state.delete_confirmation_id = None;
    start_delete(state, registry, session, preset)
}

fn apply_to_selected_still_water(
    state: &mut WaterPresetEditorState,
    editor: &mut SceneEditorState,
    registry: Option<&WaterPresetRegistry>,
    session: &mut EditorAuthoringSession,
) -> Result<(), String> {
    if session.water_preset_delete_pending {
        return Err("水体预设删除事务尚未完成，暂不能新增引用".into());
    }
    if session.saving {
        return Err("保存期间不能替换静水预设".to_owned());
    }
    if editor.tool != EditorTool::Water {
        return Err("请先在水域对象列表选择一个静水体".to_owned());
    }
    let registry = registry.ok_or_else(|| "水体预设目录尚未加载".to_owned())?;
    let selected_id = editor
        .water_selected_preset_id
        .as_deref()
        .ok_or_else(|| "请先选择一个水体预设".to_owned())?;
    let preset = registry
        .resolve(selected_id)
        .ok_or_else(|| "所选水体预设已不存在".to_owned())?;
    let draft = session.draft.as_ref().ok_or_else(|| "场景作者草稿尚未就绪".to_owned())?;
    let before = draft.water.clone()
        .ok_or_else(|| "当前场景没有可编辑水域文件".to_owned())?;
    let mut after = before.clone();
    let layer = after
        .layers
        .get_mut(editor.selected_water_layer)
        .ok_or_else(|| "当前没有可应用预设的静水体".to_owned())?;
    if let Some(reason) = crate::authoring::water_canvas::layer_edit_error(draft, &layer.id) { return Err(reason.into()); }
    layer.preset_id = preset.id.clone();
    layer.base_color_srgba = preset.base_color_srgba; // 同步兼容回退，使缺目录诊断状态仍保留作者所见基础材质。
    layer.perceptual_roughness = preset.perceptual_roughness;
    if before == after {
        state.status = format!("当前静水体已经使用“{}”", preset.label);
        return Ok(());
    }
    session
        .draft
        .as_mut()
        .ok_or_else(|| "场景作者草稿在应用期间失效".to_owned())?
        .water = Some(after.clone());
    session.push_bounded_water_history(EditorCommand::WaterDefinitionsChanged { before, after });
    session.mark_water_definition_changed(editor);
    state.status = format!("已把“{}”应用到当前静水体；预览正在重建", preset.label);
    Ok(())
}

fn activate_tab(
    state: &mut WaterPresetEditorState,
    workspace: &mut VegetationPresetEditorState,
    id: u64,
    windows: &mut Query<&mut Window, With<PrimaryWindow>>,
) -> Result<(), String> {
    if !state.tabs.iter().any(|tab| tab.id == id) {
        return Err("目标水体预设标签已关闭".to_owned());
    }
    clear_input(state, windows);
    workspace.active_tab = PresetWorkspaceTab::Water(id);
    for tab in &mut state.tabs {
        tab.close_confirmation = false;
    }
    touch(state, workspace);
    Ok(())
}

fn close_tab(
    state: &mut WaterPresetEditorState,
    workspace: &mut VegetationPresetEditorState,
    id: u64,
    windows: &mut Query<&mut Window, With<PrimaryWindow>>,
) -> Result<(), String> {
    if state.busy() {
        return Err("水体目录保存或热采用期间不能关闭标签".to_owned());
    }
    let index = state
        .tabs
        .iter()
        .position(|tab| tab.id == id)
        .ok_or_else(|| "目标水体预设标签已关闭".to_owned())?;
    if state.needs_save(&state.tabs[index], workspace.active_tab) && !state.tabs[index].close_confirmation {
        for tab in &mut state.tabs {
            tab.close_confirmation = tab.id == id;
        }
        state.status = format!(
            "“{}”有未保存修改；再次点击标签关闭按钮确认丢弃",
            state.tabs[index].draft.descriptor.label
        );
        touch(state, workspace);
        return Ok(());
    }
    let active = workspace.active_tab == PresetWorkspaceTab::Water(id);
    if active { clear_input(state, windows); }
    let closed = state.tabs.remove(index);
    if active {
        workspace.active_tab = state
            .tabs
            .get(index.saturating_sub(1))
            .map(|tab| PresetWorkspaceTab::Water(tab.id))
            .or_else(|| {
                workspace
                    .tabs
                    .last()
                    .map(|tab| PresetWorkspaceTab::Vegetation(tab.id))
            })
            .unwrap_or(PresetWorkspaceTab::Scene);
    }
    state.status = format!("已关闭“{}”水体预设标签", closed.draft.descriptor.label);
    touch(state, workspace);
    Ok(())
}

/// 按钮入口先验证旧字段；这里只换UI分区，不写目录、不换代独立水面样品。
fn switch_section(
    state: &mut WaterPresetEditorState,
    workspace: &mut VegetationPresetEditorState,
    section: WaterSection,
) -> Result<(), String> {
    let PresetWorkspaceTab::Water(id) = workspace.active_tab else {
        return Err("当前不是水体预设标签".to_owned());
    };
    let tab = state
        .tabs
        .iter_mut()
        .find(|tab| tab.id == id)
        .ok_or_else(|| "活动水体预设标签已不存在".to_owned())?;
    if tab.section != section {
        tab.section = section;
        touch(state, workspace);
    }
    Ok(())
}

fn focus_name(
    state: &mut WaterPresetEditorState,
    workspace: &mut VegetationPresetEditorState,
    windows: &mut Query<&mut Window, With<PrimaryWindow>>,
) -> Result<(), String> {
    let field = WaterPresetField::Label;
    let value = state
        .active_draft(workspace.active_tab)
        .map(|draft| field_value(&draft.descriptor, field))
        .ok_or_else(|| "请先打开一个水体预设标签".to_owned())?;
    state.active_field = Some(field);
    state.input_buffer = value;
    set_ime_enabled(windows, field.accepts_text());
    state.touch_ui(); // 焦点与数值在原控件上刷新，保留相机和输入实体。
    Ok(())
}

fn save_draft(
    state: &mut WaterPresetEditorState,
    workspace: &VegetationPresetEditorState,
    registry: Option<&WaterPresetRegistry>,
) -> Result<(), String> {
    let registry = registry.ok_or_else(|| "水体预设目录尚未加载".to_owned())?;
    let PresetWorkspaceTab::Water(tab_id) = workspace.active_tab else {
        return Err("当前不是水体预设标签".to_owned());
    };
    let draft = state
        .active_draft(workspace.active_tab)
        .ok_or_else(|| "活动水体预设标签已不存在".to_owned())?;
    start_upsert(
        state,
        registry,
        &draft.mode.clone(),
        draft.descriptor.clone(),
        tab_id,
    )
}

pub(super) fn handle_text_input(
    mut keyboard_inputs: MessageReader<KeyboardInput>,
    fields: Query<(Entity, &EditableText), With<WaterPresetButton>>,
    modal_browser: Option<Res<crate::resources::SceneBrowserState>>,
    numeric: Option<Res<feathrise_editor_ui::ActiveNumericInput>>,
    guard: Res<EditorTextInputGuard>,
    mut input_focus: ResMut<InputFocus>,            // 结束会话时释放官方焦点。
    mut state: ResMut<WaterPresetEditorState>,      // 当前字段缓冲与草稿。
    mut workspace: ResMut<VegetationPresetEditorState>, // 共享标签身份。
    editor: Res<SceneEditorState>,                    // 检查编辑器是否仍开启。
    mut windows: Query<&mut Window, With<PrimaryWindow>>, // 数值仍沿用原 IME 开关。
) {
    // 每帧处理唯一活动字段。
    // 数字的读键、退格、取消与拖动完全由公共控件处理。
    if state.active_field != Some(WaterPresetField::Label) {
        keyboard_inputs.clear();
        return;
    }
    if !editor.open || state.active_draft(workspace.active_tab).is_none() || state.busy() {
        // 会话失效立即退出。
        if fields
            .iter()
            .any(|(entity, _)| input_focus.get() == Some(entity))
        {
            input_focus.clear();
        } // 只释放本域旧字段，不覆盖其他输入框焦点。
        clear_input(&mut state, &mut windows); // 清除业务缓冲。
        keyboard_inputs.clear(); // 丢弃失效事件。
        return; // 不能把旧候选提交到新标签。
    } // 只有有效草稿能继续输入。
    let Ok((entity, editable)) = fields.single() else { keyboard_inputs.clear(); return; };
    let confirmed = editable.value();
    if confirmed != state.input_buffer.as_str() {
        state.input_buffer = confirmed.to_string();
        state.touch_ui();
    }
    if input_focus.get() != Some(entity) { keyboard_inputs.clear(); return; }
    let composing = editable.is_composing() || guard.block_shortcuts;
    if editor.new_scene_dialog_open // 新建场景模态独占确认与取消键。
        || modal_browser.as_ref().is_some_and(|browser| browser.dialog.is_some()) // 文件夹模态不能提交底层预设。
        || numeric.as_ref().is_some_and(|input| input.entity.is_some()) // 专业数值输入不得串写旧字段。
    // 旧数值字段不消费新中文焦点的快捷键。
    {
        // 保留字段缓冲，等待用户显式返回或取消会话。
        keyboard_inputs.clear(); // 当前消息仅属于上层输入目标。
        return; // 不提交、取消或改写底层草稿。
    } // 无模态且确实持有输入权限时才执行业务键。
    let mut submit = false; // 原 Enter、Tab 提交语义。
    let mut cancel = false; // 原 Escape 取消语义。
    for input in keyboard_inputs.read() {
        // 推进独立业务事件游标。
        if !input.state.is_pressed() || composing {
            continue;
        } // 组合过程不触发业务动作。
        match (&input.logical_key, &input.text) {
            // 不再自行拼接中文或普通文本。
            (Key::Enter | Key::Tab, _) => submit = true, // 提交完整字段。
            (Key::Escape, _) => cancel = true,           // 放弃本次修改。
            _ => {} // 文字编辑由官方系统接收。
        } // 当前事件完成。
    } // 所有事件已消费。
    if submit {
        // 先验证业务值，再结束输入。
        match commit_pending_input(
            &mut state,
            workspace.active_tab,
            &mut windows,
        ) {
            // 保留非空名称和数值范围检查。
            Ok(()) => {
                input_focus.clear();
                state.status = "字段已提交到当前草稿".to_owned();
            } // 成功后释放焦点。
            Err(error) => state.status = error, // 错误保留输入供用户修正。
        } // 提交结果处理完成。
    } else if cancel {
        // 取消不修改正式草稿。
        input_focus.clear();
        clear_input(&mut state, &mut windows); // 丢弃未提交缓冲。
        state.status = "已放弃本次字符修改".to_owned(); // 保留原提示。
        touch(&mut state, &mut workspace); // 重新显示草稿原值。
    }
} // 官方文本业务同步结束。

pub(super) fn commit_pending_input(
    state: &mut WaterPresetEditorState,
    active: PresetWorkspaceTab,
    windows: &mut Query<&mut Window, With<PrimaryWindow>>,
) -> Result<(), String> {
    let Some(field) = state.active_field else {
        return Ok(());
    };
    let input = state.input_buffer.clone();
    let draft = state
        .active_draft_mut(active)
        .ok_or_else(|| "活动水体预设标签已不存在".to_owned())?;
    commit_field(&mut draft.descriptor, field, input.trim())?;
    clear_input(state, windows);
    state.touch_ui();
    Ok(())
}

fn clear_input(
    state: &mut WaterPresetEditorState,
    windows: &mut Query<&mut Window, With<PrimaryWindow>>,
) {
    state.active_field = None;
    state.input_buffer.clear();
    set_ime_enabled(windows, false);
}

fn touch(state: &mut WaterPresetEditorState, workspace: &mut VegetationPresetEditorState) {
    state.touch_ui();
    workspace.touch_ui();
}
