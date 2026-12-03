//! 地表预设列表、中央标签、字段输入和场景局部层分配交互。

use std::time::{SystemTime, UNIX_EPOCH};

use bevy::input::keyboard::Key;
use bevy::input_focus::FocusCause; // 使用主菜单已验证的官方焦点。
use bevy::prelude::*;
use bevy::text::EditableText; // 业务只读取已确认文本。
use bevy::window::{PrimaryWindow, Window};
use feathrise_editor_ui::{
    NumericInputCommitOutcome, NumericInputDisabled, NumericInputSetValue, NumericValue,
};
use feathrise_scene_content::{SurfacePresetDescriptor, SurfacePresetRegistry, SurfaceProjection};

use super::persistence::{save_draft, start_delete};
use super::types::{
    SurfaceDraft, SurfaceDraftMode, SurfacePresetAction, SurfacePresetEditorState,
    SurfacePresetField, SurfaceSection, SurfaceTextureField,
};
use crate::helpers::set_ime_enabled;
use feathrise_editor_core::{PresetWorkspaceState, PresetWorkspaceTab};
use feathrise_editor_surface_model::{
    host::SurfaceEditorHost, system_params::*,
    types::{OpenSurfaceTexturePicker, SurfaceTextureTarget, is_surface_texture_path},
};

#[allow(clippy::too_many_arguments)]
pub(crate) fn handle_buttons(
    editor: &mut dyn SurfaceEditorHost,
    workspace: &mut PresetWorkspaceState,
    layer_preset: Option<(Entity, &str)>,
    params: ButtonsParams,
) {
    let ButtonsParams {
        mut commands,
        buttons,
        fields,
        mut numeric_commits,
        numeric_fields,
        mut numeric_values,
        mut numeric_refresh_pending,
        mut invalid_numeric_click,
        mut save_requests,
        mut texture_picker,
        mut picked_textures,
        numeric,
        scrub,
        mouse,
        guard,
        mut input_focus,
        mut state,
        registry,
        mut windows,
    } = params;
    if !editor.is_open() {
        numeric_commits.clear();
        save_requests.clear();
        picked_textures.clear();
        *numeric_refresh_pending = false;
        *invalid_numeric_click = None;
        return;
    }
    // 公共控件先完成松手、Enter 或失焦。保存按钮随后读取本帧已提交的草稿。
    let mut invalid_input = invalid_numeric_click.take().filter(|(tab, _)| {
        workspace.active_tab == PresetWorkspaceTab::Surface(*tab)
    });
    for commit in numeric_commits.read() {
        let Ok((_, input, false)) = numeric_fields.get(commit.entity) else {
            continue;
        };
        if state.busy()
            || workspace.active_tab != PresetWorkspaceTab::Surface(input.0)
            || commit.outcome == NumericInputCommitOutcome::Canceled
            || !(commit.changed || commit.edited)
        {
            continue;
        }
        let Some(tab) = state.tabs.iter_mut().find(|tab| tab.id == input.0) else {
            continue;
        };
        if tab.section != input.1.section() {
            continue;
        }
        let descriptor = &mut tab.draft.descriptor;
        let result = match (commit.outcome, commit.value) {
            (NumericInputCommitOutcome::Accepted, NumericValue::F32(value)) => {
                commit_number(descriptor, input.1, value)
            }
            _ if input.1 == SurfacePresetField::TileMeters => Err(INVALID_TILE_METERS),
            _ => Err("数值格式无效"),
        };
        match result {
            Ok(true) => {
                state.touch_ui();
                *numeric_refresh_pending = true;
                state.status = if input.1 == SurfacePresetField::TileMeters {
                    "通过顶栏保存后应用新的平铺尺寸"
                } else {
                    "数值已提交到当前草稿"
                }.to_owned();
                editor.set_status(state.status.clone());
            }
            Ok(false) => {}
            Err(error) => {
                invalid_input = Some((input.0, error));
                if let Some(field) = number_slot(descriptor, input.1)
                    && let Some(values) = numeric_values.as_deref_mut()
                {
                    values.write(NumericInputSetValue {
                        entity: commit.entity, value: NumericValue::F32(*field), cancel_edit: false,
                    }); // 复用公共回写，恢复输入显示，不触碰作者草稿。
                }
                *numeric_refresh_pending = true;
                state.status = error.to_owned();
                editor.set_status(state.status.clone());
            }
        }
    }
    for (entity, interaction, button) in &buttons {
        // 保留点击实体身份。
        if !interaction.is_clicked() {
            continue;
        }
        let action = button.0;
        let layer_preset_id = if action == SurfacePresetAction::EditLayerPreset {
            let Some((target, id)) = layer_preset else { continue; };
            if entity != target || workspace.active_tab != PresetWorkspaceTab::Scene {
                continue;
            }
            Some(id)
        } else {
            None
        };
        if state.busy() && matches!(action,
            SurfacePresetAction::Focus(_) | SurfacePresetAction::ChooseTexture(_)
            | SurfacePresetAction::ClearTexture(_) | SurfacePresetAction::ToggleNormalY
            | SurfacePresetAction::SetProjection(_)
        ) {
            continue; // 保存快照尚未完成采用，保持所有参数与名称处于只读状态。
        }
        if invalid_input.is_some() && !matches!(action, SurfacePresetAction::CloseTab(_)) {
            continue; // 被拒绝的失焦同时点击分区时，挡住原按压的松手动作。
        }
        if matches!(
            action,
            SurfacePresetAction::Focus(SurfacePresetField::Label)
        ) && state.active_field == Some(SurfacePresetField::Label)
        {
            // 重复点击仅移动官方光标。
            input_focus.set(entity, FocusCause::Navigated); // 保留选区与候选。
            continue; // 不重复提交或重建输入框。
        } // 其他动作继续业务处理。
        if matches!(action, SurfacePresetAction::SelectPreset(_)) && editor.surface_busy() {
            // 点击即写作者层，因此等待当前地表事务完成。
            state.status = "地表操作正在完成，请稍候再选择预设".to_owned(); // 明确反馈被阻止的创建请求。
            editor.set_status(state.status.clone()); // 全局状态与预设卡保持一致。
            continue; // 不更改所选预设或作者层。
        } // 普通预设表单操作不受该地表结构门影响。
        if !matches!(action, SurfacePresetAction::DeleteSelected) {
            state.delete_confirmation_id = None;
        }
        if !matches!(action, SurfacePresetAction::CloseTab(_))
            && let Err(error) = commit_action_input(
            &mut state, workspace, &mut windows, fields.single().ok(), guard.block_shortcuts,
        )
        {
            state.status = error;
            editor.set_status(state.status.clone());
            continue;
        }
        if !matches!(
            action,
            SurfacePresetAction::Focus(SurfacePresetField::Label)
        ) {
            input_focus.clear();
        } // 验证成功或取消后才释放焦点，错误继续保留名称编辑。
        let result = dispatch_action(
            action,
            layer_preset_id,
            &mut state,
            workspace,
            editor,
            registry.as_deref(),
            &mut windows,
            &mut texture_picker,
        );
        if let Err(error) = result {
            state.status = error;
        }
        if matches!(
            action,
            SurfacePresetAction::Focus(SurfacePresetField::Label)
        ) && state.active_field == Some(SurfacePresetField::Label)
        {
            // 名称成功激活后才设置官方焦点。
            input_focus.set(entity, FocusCause::Navigated); // 聚焦真实可见输入框。
        } // 数值输入不占用官方中文焦点。
        editor.set_status(state.status.clone());
    }
    let active = workspace.active_tab;
    for choice in picked_textures.read() {
        // 确认来自文件窗，仍须核对当前纹理页和冻结的标签，避免切页或保存时串入别的草稿。
        if state.texture_picker_tab(active) == Some(choice.target.tab)
            && is_surface_texture_path(std::path::Path::new(&choice.path))
            && set_texture(&mut state, workspace, choice.target.field, Some(choice.path.clone())).is_ok()
        {
            editor.set_status(state.status.clone());
        }
    }
    let input_pending = [
        numeric.as_ref().and_then(|input| input.entity),
        scrub.as_ref().and_then(|input| input.entity),
    ].into_iter().flatten().any(|entity| {
        numeric_fields.get(entity).is_ok_and(|(_, input, _)| active == PresetWorkspaceTab::Surface(input.0))
    });
    let save_requested = save_requests.read().any(|request| active == PresetWorkspaceTab::Surface(request.0));
    save_requests.clear(); // 同帧点击和快捷键只受理一笔，切走的旧请求直接丢弃。
    if save_requested && let PresetWorkspaceTab::Surface(tab) = active && !state.busy() {
        let result = if let Some((_, error)) = invalid_input {
            Err(error.to_owned())
        } else if input_pending {
            Err("请先提交或取消地表预设数值输入".to_owned())
        } else {
            let release_focus = state.active_field.is_some();
            commit_action_input(
                &mut state, workspace, &mut windows, fields.single().ok(), guard.block_shortcuts,
            ).and_then(|()| {
                if release_focus {
                    input_focus.clear();
                }
                state.delete_confirmation_id = None;
                save_draft(&mut state, registry.as_deref(), tab)
            })
        };
        if let Err(error) = result {
            state.status = error;
            state.record_save_warning(editor, active);
        }
        editor.set_status(state.status.clone());
    }
    let pointer_down = mouse.as_ref().is_some_and(|mouse| mouse.pressed(MouseButton::Left));
    // 失焦可发生在另一控件的按下帧，松手前要保留该控件和已捕获滑块的实体。
    if *numeric_refresh_pending && !input_pending && !pointer_down {
        workspace.touch_ui();
        *numeric_refresh_pending = false;
    }
    if pointer_down {
        *invalid_numeric_click = invalid_input;
    }
    for (entity, _, disabled) in &numeric_fields {
        if state.busy() != disabled {
            let mut input = commands.entity(entity);
            if disabled {
                input.try_remove::<NumericInputDisabled>();
            } else {
                input.try_insert(NumericInputDisabled);
            }
        }
    }
}

#[allow(clippy::too_many_arguments)]
fn dispatch_action(
    action: SurfacePresetAction,
    layer_preset_id: Option<&str>,
    state: &mut SurfacePresetEditorState,
    workspace: &mut PresetWorkspaceState,
    editor: &mut dyn SurfaceEditorHost,
    registry: Option<&SurfacePresetRegistry>,
    windows: &mut Query<&mut Window, With<PrimaryWindow>>,
    texture_picker: &mut MessageWriter<OpenSurfaceTexturePicker>,
) -> Result<(), String> {
    match action {
        SurfacePresetAction::SelectPreset(index) => select_preset(index, state, editor, registry),
        SurfacePresetAction::Create => create_preset(state, workspace, registry),
        SurfacePresetAction::EditSelected | SurfacePresetAction::EditTextureScale => {
            edit_preset(state, workspace, registry, editor.selected_preset(), false)?;
            if action == SurfacePresetAction::EditTextureScale {
                switch_section(state, workspace, SurfaceSection::Mapping)?;
            }
            Ok(())
        }
        SurfacePresetAction::EditLayerPreset => {
            edit_preset(state, workspace, registry, layer_preset_id, true)
        }
        SurfacePresetAction::DeleteSelected => delete_selected(state, editor, registry),
        SurfacePresetAction::ActivateTab(id) => activate_tab(state, workspace, id, windows),
        SurfacePresetAction::CloseTab(id) => {
            close_tab(state, workspace, id, windows, editor.fallback_tab())
        }
        SurfacePresetAction::Section(section) => switch_section(state, workspace, section),
        SurfacePresetAction::Focus(SurfacePresetField::Label) => focus_name(state, workspace, windows),
        SurfacePresetAction::Focus(_) => Err("数字字段由公共滑块接收输入".to_owned()),
        SurfacePresetAction::ChooseTexture(field) => {
            let Some(tab) = state.texture_picker_tab(workspace.active_tab) else {
                return Ok(());
            };
            let draft = state.active_draft_mut(workspace.active_tab).expect("已核对活动纹理标签");
            texture_picker.write(OpenSurfaceTexturePicker {
                target: SurfaceTextureTarget { tab, field },
                current_path: texture_slot(&mut draft.descriptor, field).clone(),
            });
            Ok(())
        }
        SurfacePresetAction::ClearTexture(kind) => {
            set_texture(state, workspace, kind, None)
        }
        SurfacePresetAction::ToggleNormalY => {
            let draft = state
                .active_draft_mut(workspace.active_tab)
                .ok_or_else(|| "请先打开一个地表预设标签".to_owned())?;
            draft.descriptor.normal_y_flip = !draft.descriptor.normal_y_flip;
            touch(state, workspace);
            Ok(())
        }
        SurfacePresetAction::SetProjection(mode) => {
            let draft = state
                .active_draft_mut(workspace.active_tab)
                .ok_or_else(|| "请先打开一个地表预设标签".to_owned())?;
            if draft.descriptor.projection != mode {
                draft.descriptor.projection = mode;
                touch(state, workspace);
            }
            Ok(())
        }
        SurfacePresetAction::TogglePreviewGrid => {
            let PresetWorkspaceTab::Surface(id) = workspace.active_tab else {
                return Err("当前不是地表预设标签".to_owned());
            };
            let tab = state.tabs.iter_mut().find(|tab| tab.id == id)
                .ok_or_else(|| "活动地表预设标签已不存在".to_owned())?;
            tab.preview_grid_visible = !tab.preview_grid_visible;
            touch(state, workspace); // 格线只更新当前文档视图，不推进作者草稿。
            Ok(())
        }
    }
}

fn switch_section(
    state: &mut SurfacePresetEditorState,
    workspace: &mut PresetWorkspaceState,
    section: SurfaceSection,
) -> Result<(), String> {
    let PresetWorkspaceTab::Surface(id) = workspace.active_tab else {
        return Err("当前不是地表预设标签".to_owned());
    };
    let tab = state
        .tabs
        .iter_mut()
        .find(|tab| tab.id == id)
        .ok_or_else(|| "活动地表预设标签已不存在".to_owned())?;
    if tab.section != section {
        tab.section = section;
        touch(state, workspace); // 仅换正文；进入此处前仍按原协议验证并提交已确认字段。
    }
    Ok(()) // 不启动源图处理，不改目录基线或场景作者层。
}

fn select_preset(
    index: usize,
    state: &mut SurfacePresetEditorState,
    editor: &mut dyn SurfaceEditorHost,
    registry: Option<&SurfacePresetRegistry>,
) -> Result<(), String> {
    let registry = registry.ok_or_else(|| "PBR 地表预设目录尚未加载".to_owned())?;
    let preset = registry
        .presets()
        .get(index)
        .ok_or_else(|| "地表预设列表已热更，请等待界面同步".to_owned())?;
    state.status = editor.select_preset(preset, registry)?;
    Ok(())
}

fn create_preset(
    state: &mut SurfacePresetEditorState,
    workspace: &mut PresetWorkspaceState,
    registry: Option<&SurfacePresetRegistry>,
) -> Result<(), String> {
    if state.busy() {
        return Err("地表目录任务进行中，暂不能新建".to_owned());
    }
    let registry = registry.ok_or_else(|| "PBR 地表预设目录尚未加载".to_owned())?;
    let id = unique_id(registry);
    let descriptor = SurfacePresetDescriptor {
        id,
        aliases: Vec::new(),
        label: "新地表".to_owned(),
        base_color_srgba: [0.55, 0.48, 0.36, 1.0],
        base_color_texture_path: None,
        normal_texture_path: None,
        arm_height_texture_path: None,
        tile_meters: 4.0,
        normal_strength: 1.0,
        normal_y_flip: false,
        height_blend_strength: 0.0,
        perceptual_roughness: 0.9,
        metallic: 0.0,
        crater_response: 1.0, // 新建预设默认与现有土壤技能行为一致。
        projection: SurfaceProjection::WorldXz,
    };
    let id = state.open_draft(SurfaceDraft::new(SurfaceDraftMode::Create, descriptor));
    workspace.active_tab = PresetWorkspaceTab::Surface(id);
    touch(state, workspace);
    state.status = "已打开新 PBR 地表标签，可在「资料与纹理」选择源图".to_owned();
    Ok(())
}

fn edit_preset(
    state: &mut SurfacePresetEditorState,
    workspace: &mut PresetWorkspaceState,
    registry: Option<&SurfacePresetRegistry>,
    id: Option<&str>,
    from_layer: bool,
) -> Result<(), String> {
    if state.busy() {
        return Err("地表目录任务进行中，暂不能编辑".to_owned());
    }
    let registry = registry.ok_or_else(|| "PBR 地表预设目录尚未加载".to_owned())?;
    let id = id.ok_or_else(|| "请先点击左栏一个地表预设".to_owned())?;
    let preset = registry
        .resolve(id)
        .ok_or_else(|| format!("所选地表预设{id}已不存在"))?
        .clone();
    let label = preset.label.clone();
    let tab_id = state.open_draft(SurfaceDraft::new(
        SurfaceDraftMode::Edit {
            original_id: preset.id.clone(),
        },
        preset,
    ));
    if from_layer && let Some(tab) = state.tabs.iter_mut().find(|tab| tab.id == tab_id) {
        // 已打开的同 ID 草稿也保留本次场景入口的关闭去向。
        tab.return_to_scene = true;
    }
    workspace.active_tab = PresetWorkspaceTab::Surface(tab_id);
    touch(state, workspace);
    state.status = format!("已在中央打开“{label}”完整 PBR 编辑标签");
    Ok(())
}

fn delete_selected(
    state: &mut SurfacePresetEditorState,
    editor: &mut dyn SurfaceEditorHost,
    registry: Option<&SurfacePresetRegistry>,
) -> Result<(), String> {
    if state.delete_preflight.take().is_some() {
        editor.finish_delete();
        state.status = "已取消地表预设删除检查，没有写入文件".into();
        return Ok(());
    }
    if state.busy() {
        return Err("地表目录任务进行中，暂不能删除".to_owned());
    }
    let registry = registry.ok_or_else(|| "PBR 地表预设目录尚未加载".to_owned())?;
    let id = editor
        .selected_preset()
        .ok_or_else(|| "请先点击左栏一个地表预设".to_owned())?;
    let preset = registry
        .resolve(id)
        .ok_or_else(|| "所选预设已不存在".to_owned())?;
    if state.tabs.iter().any(|tab| {
        matches!(&tab.draft.mode, SurfaceDraftMode::Edit { original_id } if original_id == &preset.id)
    }) {
        return Err("该地表预设仍在中央编辑标签中；请先关闭标签".to_owned());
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
    start_delete(state, registry, editor, preset)
}

fn activate_tab(
    state: &mut SurfacePresetEditorState,
    workspace: &mut PresetWorkspaceState,
    id: u64,
    windows: &mut Query<&mut Window, With<PrimaryWindow>>,
) -> Result<(), String> {
    if !state.tabs.iter().any(|tab| tab.id == id) {
        return Err("目标地表预设标签已关闭".to_owned());
    }
    clear_input(state, windows);
    workspace.active_tab = PresetWorkspaceTab::Surface(id);
    for tab in &mut state.tabs {
        tab.close_confirmation = false;
    }
    touch(state, workspace);
    Ok(())
}

fn close_tab(
    state: &mut SurfacePresetEditorState,
    workspace: &mut PresetWorkspaceState,
    id: u64,
    windows: &mut Query<&mut Window, With<PrimaryWindow>>,
    fallback: PresetWorkspaceTab,
) -> Result<(), String> {
    if state.busy() {
        return Err("地表目录保存或热采用期间不能关闭标签".to_owned());
    }
    let index = state
        .tabs
        .iter()
        .position(|tab| tab.id == id)
        .ok_or_else(|| "目标地表预设标签已关闭".to_owned())?;
    if state.tabs[index].draft.dirty() && !state.tabs[index].close_confirmation {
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
    clear_input(state, windows);
    let active = workspace.active_tab == PresetWorkspaceTab::Surface(id);
    let closed = state.tabs.remove(index);
    if active {
        workspace.active_tab = if closed.return_to_scene {
            PresetWorkspaceTab::Scene
        } else {
            state.tabs.get(index.saturating_sub(1))
                .map_or(fallback, |tab| PresetWorkspaceTab::Surface(tab.id))
        };
    }
    state.status = format!("已关闭“{}”地表预设标签", closed.draft.descriptor.label);
    touch(state, workspace);
    Ok(())
}

fn focus_name(
    state: &mut SurfacePresetEditorState,
    workspace: &mut PresetWorkspaceState,
    windows: &mut Query<&mut Window, With<PrimaryWindow>>,
) -> Result<(), String> {
    let value = state
        .active_draft(workspace.active_tab)
        .map(|draft| draft.descriptor.label.clone())
        .ok_or_else(|| "请先打开一个地表预设标签".to_owned())?;
    state.active_field = Some(SurfacePresetField::Label);
    state.input_buffer = value;
    set_ime_enabled(windows, true); // 中文聚焦不销毁官方编辑器实体。
    Ok(())
}

fn set_texture(
    state: &mut SurfacePresetEditorState,
    workspace: &mut PresetWorkspaceState,
    kind: SurfaceTextureField,
    value: Option<String>,
) -> Result<(), String> {
    let draft = state
        .active_draft_mut(workspace.active_tab)
        .ok_or_else(|| "请先打开一个地表预设标签".to_owned())?;
    let slot = texture_slot(&mut draft.descriptor, kind);
    if *slot != value {
        *slot = value;
        state.status = if slot.is_some() {
            "图片已写入当前草稿，通过顶栏保存后应用".to_owned()
        } else {
            "已清空当前纹理通道，使用内部中性回退".to_owned()
        };
        touch(state, workspace);
    }
    Ok(())
}

fn texture_slot(descriptor: &mut SurfacePresetDescriptor, kind: SurfaceTextureField) -> &mut Option<String> {
    match kind {
        SurfaceTextureField::BaseColor => &mut descriptor.base_color_texture_path,
        SurfaceTextureField::Normal => &mut descriptor.normal_texture_path,
        SurfaceTextureField::ArmHeight => &mut descriptor.arm_height_texture_path,
    }
}

pub(crate) fn handle_text_input(
    editor_open: bool,
    modal_open: bool,
    workspace: &mut PresetWorkspaceState,
    params: TextParams,
) {
    let TextParams {
        mut keyboard_inputs,
        fields,
        numeric,
        guard,
        mut input_focus,
        mut state,
        mut windows,
    } = params;
    if state.active_field != Some(SurfacePresetField::Label) {
        keyboard_inputs.clear();
        return;
    } // 唯一文字编辑会话是显示名称。
    if !editor_open || state.active_draft(workspace.active_tab).is_none() || state.busy() {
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
    let Ok((entity, editable)) = fields.single() else {
        keyboard_inputs.clear();
        return;
    }; // 重建期间不猜测目标。
    state.input_buffer = editable.value().to_string(); // 失焦时也保留官方控件本帧确认的文字。
    if input_focus.get() != Some(entity)
        || modal_open
        || numeric.as_ref().is_some_and(|input| input.entity.is_some())
    {
        keyboard_inputs.clear();
        return; // 模态或其他焦点拥有按键时不提交名称。
    }
    let composing = editable.is_composing() || guard.block_shortcuts;
    let mut submit = false;
    let mut cancel = false;
    for input in keyboard_inputs.read() {
        if !input.state.is_pressed() || composing {
            continue;
        } // 组合过程不触发业务动作。
        match input.logical_key {
            Key::Enter | Key::Tab => submit = true,
            Key::Escape => cancel = true,
            _ => {}
        }
    }
    if submit {
        match commit_pending_name(&mut state, workspace, &mut windows) {
            Ok(()) => {
                input_focus.clear();
                state.status = "字段已提交到当前草稿".to_owned();
            }
            Err(error) => state.status = error,
        }
    } else if cancel {
        input_focus.clear();
        clear_input(&mut state, &mut windows);
        state.status = "已放弃本次字符修改".to_owned();
        touch(&mut state, workspace);
    }
}

fn commit_action_input(
    state: &mut SurfacePresetEditorState,
    workspace: &mut PresetWorkspaceState,
    windows: &mut Query<&mut Window, With<PrimaryWindow>>,
    label: Option<&EditableText>,
    ime_pending: bool,
) -> Result<(), String> {
    if state.active_field != Some(SurfacePresetField::Label) {
        return Ok(());
    }
    if ime_pending || label.is_some_and(EditableText::is_composing) {
        return Err("请先确认输入法候选".to_owned());
    }
    if let Some(label) = label {
        // 点击与快捷键共享已确认文字，焦点先变时也不会读取落后一帧的名称。
        state.input_buffer = label.value().to_string();
    }
    commit_pending_name(state, workspace, windows)
}

fn commit_pending_name(
    state: &mut SurfacePresetEditorState,
    workspace: &mut PresetWorkspaceState,
    windows: &mut Query<&mut Window, With<PrimaryWindow>>,
) -> Result<(), String> {
    let label = state.input_buffer.trim();
    if label.is_empty() {
        return Err("显示名称不能为空".to_owned());
    }
    let label = label.to_owned();
    let draft = state
        .active_draft_mut(workspace.active_tab)
        .ok_or_else(|| "活动地表预设标签已不存在".to_owned())?;
    draft.descriptor.label = label;
    clear_input(state, windows);
    touch(state, workspace);
    Ok(())
}

fn number_slot(descriptor: &mut SurfacePresetDescriptor, field: SurfacePresetField) -> Option<&mut f32> {
    match field {
        SurfacePresetField::Label => None,
        SurfacePresetField::TileMeters => Some(&mut descriptor.tile_meters),
        SurfacePresetField::BaseColor(component) => descriptor.base_color_srgba.get_mut(component),
        SurfacePresetField::NormalStrength => Some(&mut descriptor.normal_strength),
        SurfacePresetField::HeightBlendStrength => Some(&mut descriptor.height_blend_strength),
        SurfacePresetField::Roughness => Some(&mut descriptor.perceptual_roughness),
        SurfacePresetField::Metallic => Some(&mut descriptor.metallic),
        SurfacePresetField::CraterResponse => Some(&mut descriptor.crater_response),
    }
}

const INVALID_TILE_METERS: &str = "平铺尺寸须为大于 0 的有限米数";

pub(super) fn commit_number(
    descriptor: &mut SurfacePresetDescriptor,
    field: SurfacePresetField,
    value: f32,
) -> Result<bool, &'static str> {
    let slot = number_slot(descriptor, field).ok_or("地表数值字段无效")?;
    let valid = match field {
        SurfacePresetField::TileMeters => {
            if !value.is_finite() || value <= 0.0 {
                return Err(INVALID_TILE_METERS);
            }
            true
        }
        _ if !value.is_finite() => return Err("PBR 数值必须有限"),
        SurfacePresetField::NormalStrength | SurfacePresetField::HeightBlendStrength => {
            value >= 0.0
        }
        _ => (0.0..=1.0).contains(&value),
    };
    if !valid {
        return Err("数值超出允许范围：颜色/粗糙度/金属度/浅坑响应为0..1，其余强度非负");
    }
    let changed = *slot != value;
    *slot = value;
    Ok(changed)
}

fn clear_input(
    state: &mut SurfacePresetEditorState,
    windows: &mut Query<&mut Window, With<PrimaryWindow>>,
) {
    state.active_field = None;
    state.input_buffer.clear();
    set_ime_enabled(windows, false);
}

fn unique_id(registry: &SurfacePresetRegistry) -> String {
    let millis = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_millis();
    let base = format!("surface-{millis}");
    if registry.resolve(&base).is_none() {
        return base;
    }
    (2_u32..)
        .map(|suffix| format!("{base}-{suffix}"))
        .find(|candidate| registry.resolve(candidate).is_none())
        .expect("u32后缀空间足以形成新地表预设ID")
}

fn touch(state: &mut SurfacePresetEditorState, workspace: &mut PresetWorkspaceState) {
    state.touch_ui();
    workspace.touch_ui(); // 中央共享标签条由植被工作区壳统一持有显示修订。
}

#[cfg(test)]
#[path = "interaction_tests.rs"]
mod tests;
