//! 水体预设目录的单一写任务与热采用。插件完成后台磁盘校验和原子发布。

use bevy::prelude::*;
use bevy::tasks::IoTaskPool;
use bevy::tasks::futures::check_ready;
use feathrise_editor_water_model::{WaterCatalogMutation, WaterOperations};
use feathrise_scene_content::{
    WATER_PRESET_CATALOG_ASSET_PATH, WATER_PRESET_SCHEMA_VERSION, WaterPresetCatalogAsset,
    WaterPresetDescriptor, WaterPresetRegistry,
};
use super::types::{WaterDraftMode, WaterPresetEditorState};
use crate::authoring::{EditorAuthoringSession, workspace_asset_root};
use crate::resources::SceneEditorState;
use feathrise_editor_core::PresetWorkspaceState;

mod delete_preflight;
pub(super) use delete_preflight::{WaterDeletePreflight, advance_delete_preflight};

pub(super) fn start_upsert(
    ops: &WaterOperations,
    state: &mut WaterPresetEditorState,
    registry: &WaterPresetRegistry,
    mode: &WaterDraftMode,
    descriptor: WaterPresetDescriptor,
    tab_id: u64,
) -> Result<(), String> {
    ensure_writable(state, registry)?;
    let feedback_target = crate::types::EditorStatusTarget::new(&descriptor.id, &descriptor.label);
    let mutation = WaterCatalogMutation::Upsert {
        original_id: match mode {
            WaterDraftMode::Create => None,
            WaterDraftMode::Edit { original_id } => Some(original_id.clone()),
        },
        descriptor,
    };
    let baseline = baseline_catalog(registry);
    (ops.mutate_catalog)(baseline.clone(), &mutation)?;
    let baseline_revision = registry.revision;
    let root = workspace_asset_root();
    state.catalog_save.begin("water", tab_id, baseline_revision, root.join(WATER_PRESET_CATALOG_ASSET_PATH));
    state.status = "正在后台校验并原子保存水体预设目录…".to_owned();
    state.save_feedback_target = Some(feedback_target);
    state.save_feedback_error = None;
    let write_catalog_transaction = ops.write_catalog;
    state.write_task = Some(IoTaskPool::get().spawn(async move {
        write_catalog_transaction(root, baseline, mutation, baseline_revision, Some(tab_id))
    }));
    Ok(())
}

pub(super) fn start_delete(
    state: &mut WaterPresetEditorState,
    registry: &WaterPresetRegistry,
    session: &mut EditorAuthoringSession,
    preset: &WaterPresetDescriptor,
) -> Result<(), String> {
    ensure_writable(state, registry)?;
    if session.saving || session.draft.as_ref().is_some_and(|draft| draft.terrain_documents.loading) {
        return Err("场景保存或画布加载尚未完成，请稍后删除水体预设".into());
    }
    // 不复制草稿或扫描全部水层；停放画布也由有界游标检查，来源变化直接拒绝。
    state.delete_preflight = Some(WaterDeletePreflight::new(session, registry, preset.id.clone()));
    session.water_preset_delete_pending = true;
    state.status = "正在检查当前与停放草稿的水体引用；再次点击删除可取消尚未写入的检查…".to_owned();
    state.save_feedback_target = None;
    Ok(())
}

fn ensure_writable(
    state: &WaterPresetEditorState,
    registry: &WaterPresetRegistry,
) -> Result<(), String> {
    if state.busy() {
        return Err("已有水体目录保存或热采用任务正在进行".to_owned());
    }
    if registry.revision == 0 {
        return Err("水体预设目录尚未形成第一份有效快照".to_owned());
    }
    if let Some(error) = registry.last_error.as_deref() {
        return Err(format!("当前水体目录加载失败，修复后才能写入：{error}"));
    }
    Ok(())
}

fn baseline_catalog(registry: &WaterPresetRegistry) -> WaterPresetCatalogAsset {
    WaterPresetCatalogAsset {
        schema_version: WATER_PRESET_SCHEMA_VERSION,
        presets: registry.presets().to_vec(),
    }
}

pub(super) fn poll_catalog_write(
    mut state: ResMut<WaterPresetEditorState>,
    registry: Option<Res<WaterPresetRegistry>>,
    asset_server: Res<AssetServer>,
    mut editor: ResMut<SceneEditorState>,
    mut workspace: ResMut<PresetWorkspaceState>,
    mut session: Option<ResMut<EditorAuthoringSession>>,
) {
    if let Some(task) = state.write_task.as_mut()
        && let Some(result) = check_ready(task)
    {
        state.write_task = None;
        match result {
            Ok(result) => {
                state.catalog_save.published(Vec::new());
                asset_server.reload(WATER_PRESET_CATALOG_ASSET_PATH);
                state.status = "目录已发布，正在等待运行时原子采用并重建水面…".to_owned();
                state.adoption = Some(result); // 同一回执保留到 AssetServer 确认新修订。
            }
            Err(error) => {
                let error = state.catalog_save.failed(error);
                if let Some(session) = session.as_deref_mut() { session.water_preset_delete_pending = false; }
                editor.status = error.clone();
                state.status = error;
                if let Some(target) = state.save_feedback_target.take() {
                    editor.record_operation_result(
                        crate::types::EditorStatusOperation::WaterPresetSave,
                        &target,
                        crate::types::EditorStatusKind::Error,
                    );
                }
            }
        }
    }
    let Some(adoption) = state.adoption.as_ref() else {
        return;
    };
    let registry_changed = registry
        .as_ref()
        .is_some_and(|registry| registry.is_changed());
    let submitted_tab = adoption.tab_id;
    let Some(registry) = registry.as_deref() else {
        return;
    };
    if registry.revision <= adoption.baseline_revision {
        if adoption.deleted && let Some(error) = registry.last_error.as_deref() {
            crate::ui::preset_reference_check::report_delete_error(crate::ui::preset_reference_check::ReferenceKind::Water, &mut editor, &mut state.status, error);
            state.save_feedback_error = Some(error.into());
            return;
        }
        if registry_changed || state.save_feedback_error.is_none() {
            state.catalog_save.adoption(submitted_tab, false, registry.last_error.as_deref());
            state.observe_save_adoption_error(&mut editor, registry.last_error.as_deref());
        }
        return;
    }
    let adopted = registry.resolve(&adoption.preset_id).is_some();
    if adopted == adoption.deleted {
        let message = registry.last_error.as_deref().map_or_else(
            || "目录修订已变化，但目标预设状态不匹配；可能又被外部修改".to_owned(),
            |error| format!("文件已发布，但新水体目录热采用失败：{error}"),
        );
        editor.status = message.clone();
        state.catalog_save.adoption(submitted_tab, false, Some(&message));
        state.status = message;
        if let Some(target) = state.save_feedback_target.take() {
            editor.record_operation_result(
                crate::types::EditorStatusOperation::WaterPresetSave,
                &target,
                crate::types::EditorStatusKind::Error,
            );
        }
        state.adoption = None;
        if let Some(session) = session.as_deref_mut() { session.water_preset_delete_pending = false; }
        return;
    }
    let adoption = state.adoption.take().expect("上方已确认水体目录采用状态");
    if let Some(session) = session.as_deref_mut() { session.water_preset_delete_pending = false; }
    if adoption.deleted {
        if editor.water_selected_preset_id.as_deref() == Some(&adoption.preset_id) {
            editor.water_selected_preset_id = None;
        }
    } else {
        editor.water_selected_preset_id = Some(adoption.preset_id.clone());
    }
    if let Some(tab_id) = adoption.tab_id
        && let Some(saved) = registry.resolve(&adoption.preset_id).cloned()
        && let Some(draft) = state.draft_mut(tab_id)
    {
        draft.mode = WaterDraftMode::Edit {
            original_id: saved.id.clone(),
        };
        draft.descriptor = saved.clone();
        draft.baseline = saved;
        state.catalog_save.adoption(submitted_tab, true, None);
    } else if submitted_tab.is_some() {
        state.catalog_save.adoption(submitted_tab, false, Some("预设目录已发布，原标签已变化"));
    }
    state.active_field = None;
    state.input_buffer.clear();
    state.touch_ui();
    workspace.touch_ui();
    editor.status = adoption.message.clone();
    state.status = adoption.message;
    if let Some(target) = state.save_feedback_target.take() {
        editor.record_operation_result(
            crate::types::EditorStatusOperation::WaterPresetSave,
            &target,
            crate::types::EditorStatusKind::Success,
        );
    }
}

#[cfg(test)]
mod feedback_tests;

#[cfg(test)]
mod tests;
