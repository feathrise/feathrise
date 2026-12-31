//! 建筑预设目录预检、未保存草稿保护和热采用。磁盘事务由建筑插件在原任务内执行。

use bevy::prelude::*; // AssetServer、Res 与系统参数。
use bevy::tasks::IoTaskPool; // 文件读取、全图引用扫描和写入离开帧关键路径。
use bevy::tasks::futures::check_ready; // 主线程只非阻塞轮询单任务。
use feathrise_editor_building_model::{BuildingCatalogMutation, BuildingOperations};
use crate::ui::preset_reference_check::{CatalogDelete, DeleteSources, ReferenceKind};
use feathrise_scene_content::{
    BUILDING_PRESET_CATALOG_ASSET_PATH, BUILDING_PRESET_SCHEMA_VERSION, BuildingPresetCatalogAsset,
    BuildingPresetDescriptor, BuildingPresetRegistry,
};
use super::types::{BuildingDraftMode, BuildingPresetEditorState};
use crate::authoring::{EditorAuthoringSession, workspace_asset_root};
use crate::resources::SceneEditorState; // 成功采用后规范化当前选择并回显状态。
use feathrise_editor_core::PresetWorkspaceState; // 中央共享标签修订。

/// 启动新建或编辑事务。
pub(super) fn start_upsert(
    ops: &BuildingOperations,
    state: &mut BuildingPresetEditorState, // 唯一写任务槽。
    registry: &BuildingPresetRegistry,     // 当前有效内存基线。
    mode: &BuildingDraftMode,              // 决定追加或替换。
    descriptor: BuildingPresetDescriptor,  // 已提交字段的完整草稿。
    tab_id: u64,                           // 成功后回写对应标签基线。
) -> Result<(), String> {
    ensure_writable(state, registry)?; // 坏目录或在途任务失败关闭。
    let mutation = BuildingCatalogMutation::Upsert {
        original_id: match mode {
            BuildingDraftMode::Create => None, // 新建追加到作者顺序末尾。
            BuildingDraftMode::Edit { original_id } => Some(original_id.clone()), // 编辑只替换原项。
        },
        descriptor, // 完整值移入后台任务。
    };
    let baseline = baseline_catalog(registry); // O(n) 复制只发生在显式保存点击。
    (ops.mutate_catalog)(baseline.clone(), &mutation)?; // 主线程先纯校验，错误不启动 IO。
    let baseline_revision = registry.revision; // 热采用必须观察到更高修订。
    let root = workspace_asset_root(); // 后台任务不依赖当前进程目录变化。
    state.catalog_save.begin("building", tab_id, baseline_revision, root.join(BUILDING_PRESET_CATALOG_ASSET_PATH));
    state.status = "正在后台校验并原子保存建筑预设目录…".to_owned(); // 明确任务阶段。
    let write_catalog_transaction = ops.write_catalog;
    state.write_task = Some(IoTaskPool::get().spawn(async move {
        write_catalog_transaction(root, baseline, mutation, baseline_revision, Some(tab_id))
    })); // single-flight 任务拥有完整输入快照。
    Ok(())
}

/// 启动引用保护删除事务。
pub(super) fn start_delete(
    state: &mut BuildingPresetEditorState, // 唯一任务槽。
    registry: &BuildingPresetRegistry,     // 当前有效目录。
    session: &EditorAuthoringSession,      // 当前未保存场景必须先检查。
    preset: &BuildingPresetDescriptor,     // 删除目标及全部历史别名。
) -> Result<(), String> {
    ensure_writable(state, registry)?; // 不覆盖坏目录或另一个事务。
    state.delete_preflight = Some(CatalogDelete::new(
        session, ReferenceKind::Building, preset.id.clone(), registry.revision,
    ));
    state.status = "正在检查当前和停放场景的建筑引用…".into();
    Ok(())
}

pub(super) fn advance_delete(
    mut state: ResMut<BuildingPresetEditorState>,
    registry: Option<Res<BuildingPresetRegistry>>,
    ops: Res<BuildingOperations>,
    mut sources: DeleteSources,
) {
    if state.delete_preflight.is_none() { return; }
    let state = &mut *state;
    let catalog = registry.as_deref().filter(|registry| registry.last_error.is_none())
        .map(|registry| (registry, registry.revision));
    let Some((registry, id)) = sources.ready(
        &mut state.delete_preflight, &mut state.status, catalog,
        |registry, name, target| registry.resolve(name).is_some_and(|preset| preset.id == target),
    ) else { return; };
    // 仅冻结目标预设，目录合法性、场景落盘引用和外部改动在原后台事务内再次核对。
    sources.session.building_preset_delete = Some(id.clone());
    let baseline = baseline_catalog(registry);
    let revision = registry.revision;
    let root = workspace_asset_root();
    let write = ops.write_catalog;
    state.write_task = Some(IoTaskPool::get().spawn(async move {
        write(root, baseline, BuildingCatalogMutation::Delete { id }, revision, None)
    }));
}

/// 拒绝在目录无有效基线、已报错或已有任务时写入。
fn ensure_writable(
    state: &BuildingPresetEditorState,
    registry: &BuildingPresetRegistry,
) -> Result<(), String> {
    if state.busy() {
        return Err("已有建筑目录保存或热采用任务正在进行".to_owned()); // 保持单在途。
    }
    if registry.revision == 0 {
        return Err("建筑预设目录尚未形成第一份有效快照".to_owned()); // 禁止用空猜测覆盖磁盘。
    }
    if let Some(error) = registry.last_error.as_deref() {
        return Err(format!("当前建筑目录加载失败，修复后才能写入：{error}")); // 旧快照可读但不可覆盖坏文件。
    }
    Ok(())
}

/// 从当前原子快照构造磁盘比较基线。
fn baseline_catalog(registry: &BuildingPresetRegistry) -> BuildingPresetCatalogAsset {
    BuildingPresetCatalogAsset {
        schema_version: BUILDING_PRESET_SCHEMA_VERSION, // 使用当前公共格式。
        presets: registry.presets().to_vec(),           // 显式点击允许一次完整有界复制。
    }
}

/// 非阻塞轮询文件任务，并等待 AssetServer 发布完整有效新快照。
pub(super) fn poll_catalog_write(
    mut session: Option<ResMut<EditorAuthoringSession>>,
    mut state: ResMut<BuildingPresetEditorState>, // 任务和采用状态。
    registry: Option<Res<BuildingPresetRegistry>>, // 新修订来源。
    asset_server: Res<AssetServer>,               // 文件发布后显式请求目录重载。
    mut editor: ResMut<SceneEditorState>,           // 当前选择与底栏状态。
    mut workspace: ResMut<PresetWorkspaceState>, // 中央标签重建修订。
) {
    if let Some(task) = state.write_task.as_mut()
        && let Some(result) = check_ready(task)
    {
        state.write_task = None; // 完成值只消费一次。
        match result {
            Ok(result) => {
                state.catalog_save.published(Vec::new());
                asset_server.reload(BUILDING_PRESET_CATALOG_ASSET_PATH); // 进入公共加载和严格校验链。
                state.status = "文件已原子发布，正在等待运行时采用新建筑目录…".to_owned();
                state.adoption = Some(result); // 同一回执保留到 AssetServer 确认新修订。
            }
            Err(error) => {
                let error = state.catalog_save.failed(error);
                if let Some(session) = session.as_deref_mut() { session.building_preset_delete = None; }
                editor.status = error.clone(); // 底栏显示具体 IO 或引用错误。
                state.status = error; // 左栏同步显示。
            }
        }
    }
    let Some(adoption) = state.adoption.as_ref() else {
        return; // 没有待采用结果保持 O(1)。
    };
    let submitted_tab = adoption.tab_id;
    let registry_changed = registry.as_ref().is_some_and(|registry| registry.is_changed());
    let Some(registry) = registry.as_deref() else {
        return; // SceneContent 暂未提供注册表继续等待。
    };
    if registry.revision <= adoption.baseline_revision {
        if adoption.deleted && let Some(error) = registry.last_error.as_deref() {
            crate::ui::preset_reference_check::report_delete_error(ReferenceKind::Building, &mut editor, &mut state.status, error);
        } else if registry_changed {
            state.catalog_save.adoption(submitted_tab, false, registry.last_error.as_deref());
        }
        return; // 旧有效快照不能证明本次文件已采用。
    }
    if adoption.deleted && let Some(session) = session.as_deref_mut() { session.building_preset_delete = None; }
    let adopted = registry.resolve(&adoption.preset_id).is_some(); // 别名也会解析，但目标写的是规范 ID。
    if adopted == adoption.deleted {
        let message = registry.last_error.as_deref().map_or_else(
            || "目录修订已变化，但目标建筑状态不匹配；可能又被外部修改".to_owned(),
            |error| format!("文件已发布，但新建筑目录热采用失败：{error}"),
        );
        editor.status = message.clone(); // 明确失败而不伪造保存成功。
        state.catalog_save.adoption(submitted_tab, false, Some(&message));
        state.status = message;
        state.adoption = None; // 等待作者修复后重新保存。
        return;
    }
    let adoption = state.adoption.take().expect("上方已经确认存在待采用状态");
    if adoption.deleted {
        if editor.building_selected_preset_id.as_deref() == Some(&adoption.preset_id) {
            editor.building_selected_preset_id = None; // 删除后清理悬空选择。
        }
    } else {
        editor.building_selected_preset_id = Some(adoption.preset_id.clone()); // 新建和编辑规范化选择。
    }
    if let Some(tab_id) = adoption.tab_id
        && let Some(saved) = registry.resolve(&adoption.preset_id).cloned()
        && let Some(draft) = state.draft_mut(tab_id)
    {
        draft.mode = BuildingDraftMode::Edit {
            original_id: saved.id.clone(), // 后续保存执行原位替换。
        };
        draft.descriptor = saved.clone(); // 采用公共规范化结果。
        draft.baseline = saved; // 清除脏星号。
        state.catalog_save.adoption(submitted_tab, true, None);
    } else if submitted_tab.is_some() {
        state.catalog_save.adoption(submitted_tab, false, Some("预设目录已发布，原标签已变化"));
    }
    state.active_field = None; // 旧输入身份不能跨目录修订。
    state.input_buffer.clear(); // 清除已提交缓冲。
    state.touch_ui(); // 建筑标签标题和字段采用新值。
    workspace.touch_ui(); // 共享工作区实际重建。
    editor.status = adoption.message.clone(); // 顶部作者反馈。
    state.status = adoption.message; // 左栏反馈。
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        authoring::{EditorCommand, test_heightfield_draft},
        ui::{
            preset_reference_check::CHECKS_PER_FRAME,
            scene_documents::{SceneDocumentSnapshot, SceneDocuments},
        },
        viewport::placement_move::interaction_tests::record,
    };
    use feathrise_scene_content::{ResolvedBuildingPresetCatalog, SceneId};
    use std::sync::Arc;

    fn deletion_app(history: bool) -> App {
        let mut preset = BuildingPresetDescriptor::from_asset(
            "house".into(), "建筑".into(), "gltf/house.glb".into(), default(),
        );
        preset.aliases.push("old-house".into());
        let registry = BuildingPresetRegistry {
            catalog: default(), revision: 1, last_error: None,
            resolved: ResolvedBuildingPresetCatalog::build(&BuildingPresetCatalogAsset {
                schema_version: BUILDING_PRESET_SCHEMA_VERSION, presets: vec![preset.clone()],
            }).unwrap(),
        };
        let session = || EditorAuthoringSession {
            draft: Some(test_heightfield_draft(Arc::new(vec![0; 121]))), ..default()
        };
        let mut active = session();
        // 普通摆放也要消耗预算，不能把第一条空预设误当作来源结束。
        active.draft.as_mut().unwrap().placements.placements = vec![record(); CHECKS_PER_FRAME + 1];
        let mut other = session();
        let id = SceneId::parse("PARKED-MAP").unwrap();
        other.draft.as_mut().unwrap().scene_id = id.clone();
        let mut house = record();
        house.building_preset_id = Some("old-house".into());
        if history {
            other.redo.push(EditorCommand::PlacementAdded(house));
        } else {
            other.draft.as_mut().unwrap().placements.placements.push(house);
        }
        let mut documents = SceneDocuments::default();
        documents.parked.insert(id, SceneDocumentSnapshot::with_test_session(other));
        let mut state = BuildingPresetEditorState::default();
        start_delete(&mut state, &registry, &active, &preset).unwrap();
        let mut ops = feathrise_editor_building::OPERATIONS;
        ops.write_catalog = |_, _, _, _, _| Err("预检被拒绝时不应进入磁盘事务".into());
        let mut app = App::new();
        app.insert_resource(SceneEditorState { open: true, ..default() })
            .insert_resource(active).insert_resource(documents).insert_resource(state)
            .insert_resource(registry).insert_resource(ops).add_systems(Update, advance_delete);
        app.update();
        assert!(app.world().resource::<BuildingPresetEditorState>().delete_preflight.is_some());
        assert!(!app.world().resource::<EditorAuthoringSession>().preset_delete_pending());
        app
    }

    #[test]
    fn failed_building_delete_adoption_keeps_target_guard_until_registry_recovers() {
        use bevy::ecs::system::RunSystemOnce;
        use feathrise_editor_building_model::BuildingCatalogWriteResult;
        let mut app = crate::ui::status_bar::feedback_tests::asset_app();
        app.insert_resource(EditorAuthoringSession { building_preset_delete: Some("house".into()), ..default() })
            .insert_resource(BuildingPresetEditorState { adoption: Some(BuildingCatalogWriteResult {
                baseline_revision: 1, preset_id: "house".into(), deleted: true, tab_id: None,
                message: "建筑预设已删除".into(),
            }), ..default() })
            .insert_resource(BuildingPresetRegistry {
                catalog: default(), revision: 1, resolved: default(), last_error: Some("目录错误".into()),
            });
        let world = app.world_mut();
        world.resource_mut::<SceneEditorState>().save_requested = true;
        world.run_system_once(poll_catalog_write).unwrap();
        assert!(!world.resource::<SceneEditorState>().save_requested);
        assert!(world.resource::<BuildingPresetEditorState>().adoption.is_some());
        assert!(world.resource::<EditorAuthoringSession>().preset_delete_pending());
        let mut registry = world.resource_mut::<BuildingPresetRegistry>();
        registry.last_error = None;
        registry.revision += 1;
        world.run_system_once(poll_catalog_write).unwrap();
        assert!(!world.resource::<EditorAuthoringSession>().preset_delete_pending());
        assert!(world.resource::<BuildingPresetEditorState>().adoption.is_none());
    }

    #[test]
    fn parked_placement_and_redo_alias_each_prevent_building_delete() {
        for history in [false, true] {
            let mut app = deletion_app(history);
            app.update();
            let state = app.world().resource::<BuildingPresetEditorState>();
            assert!(state.status.contains("仍引用该建筑预设"), "{}", state.status);
            assert!(state.delete_preflight.is_none() && state.write_task.is_none());
            assert!(!app.world().resource::<EditorAuthoringSession>().preset_delete_pending());
        }
    }

    #[test]
    fn building_delete_rejects_registry_or_scene_changes_between_frames() {
        for change in 0..3 {
            let mut app = deletion_app(false);
            let world = app.world_mut();
            match change {
                0 => world.resource_mut::<BuildingPresetRegistry>().revision += 1,
                1 => world.resource_mut::<EditorAuthoringSession>().placement_structure_revision += 1,
                _ => {
                    let mut docs = world.resource_mut::<SceneDocuments>();
                    let id = SceneId::parse("PARKED-MAP").unwrap();
                    docs.parked.get_mut(&id).unwrap().session.revision += 1;
                }
            }
            app.update();
            let state = app.world().resource::<BuildingPresetEditorState>();
            assert!(!state.status.contains("仍引用"), "{}", state.status);
            assert!(state.delete_preflight.is_none() && state.write_task.is_none());
        }
    }
}
