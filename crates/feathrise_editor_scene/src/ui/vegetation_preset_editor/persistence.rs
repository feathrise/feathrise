//! 全局植被预设目录的乐观并发、引用保护与原子写入事务。

use feathrise_editor_core::PresetWorkspaceState;
use bevy::prelude::*; // AssetServer、Res与ECS资源。
use bevy::tasks::IoTaskPool; // 跨场景扫描和文件写入绝不占用帧主线程。
use bevy::tasks::futures::check_ready; // Update只做非阻塞任务探测。
use feathrise_scene_content::{
    ResolvedVegetationPresetCatalog, VEGETATION_PRESET_CATALOG_ASSET_PATH,
    VEGETATION_PRESET_SCHEMA_VERSION, VegetationPresetCatalogAsset, VegetationPresetDescriptor,
    VegetationPresetRegistry,
}; // 写入前后复用运行时同一目录校验与场景正式格式。

use super::references::{preset_reference_names, references_preset, scan_scene_references};
use super::types::{
    CatalogAdoption, CatalogWriteResult, PresetDraftMode, VegetationPresetEditorState,
}; // UI草稿身份和唯一任务槽。
use crate::authoring::{
    EditorAuthoringSession, atomic_write, safe_asset_path, workspace_asset_root,
}; // 当前未保存场景引用与共享安全文件边界。
use crate::resources::SceneEditorState; // 热采用完成后更新目录选择和作者状态栏。

/// 一次目录原子修改的纯拥有快照。
#[derive(Clone, Debug)]
enum CatalogMutation {
    Upsert {
        original_id: Option<String>, // None表示新建，Some表示稳定ID原位编辑。
        descriptor: VegetationPresetDescriptor, // 完整强类型新值。
    },
    Delete {
        id: String, // 删除目标在任务启动时冻结。
    },
}

/// 从已加载注册表启动新建或编辑事务。
pub(super) fn start_upsert(
    state: &mut VegetationPresetEditorState,
    registry: &VegetationPresetRegistry,
    mode: &PresetDraftMode,
    mut descriptor: VegetationPresetDescriptor, // 显式保存时才固定未设置备注的来源初值。
    tab_id: u64,
) -> Result<(), String> {
    ensure_writable(state, registry)?;
    initialize_notes(&mut descriptor); // 旧目录只在第一次明确保存时把来源固化为可编辑备注。
    let original_id = match mode {
        PresetDraftMode::Create => None,
        PresetDraftMode::Edit { original_id } => Some(original_id.clone()),
    };
    let mutation = CatalogMutation::Upsert {
        original_id,
        descriptor: descriptor.clone(),
    };
    let baseline = baseline_catalog(registry);
    let preview = mutate_catalog(baseline.clone(), &mutation)?;
    if preview.presets == baseline.presets {
        return Err("预设内容没有变化，无需写入".to_owned());
    }
    let baseline_revision = registry.revision;
    let root = workspace_asset_root();
    state.status = "正在后台校验并原子保存全局植被预设…".to_owned();
    state.save_feedback_target = Some(crate::types::EditorStatusTarget::new(
        &descriptor.id,
        &descriptor.label,
    ));
    state.save_feedback_error = None;
    state.write_task = Some(IoTaskPool::get().spawn(async move {
        write_catalog_transaction(root, baseline, mutation, baseline_revision, Some(tab_id))
    }));
    Ok(())
}

/// 旧目录缺少备注时借用作者来源一次；显式空串及已有说明始终保持原样。
fn initialize_notes(descriptor: &mut VegetationPresetDescriptor) {
    // 单独抽出纯函数锁定迁移边界。
    if descriptor.notes.is_none() {
        // 只有真正缺省才属于旧数据。
        descriptor.notes = Some(descriptor.author_asset_path.clone()); // 保存后备注与内部兼容来源彼此独立。
    } // Some("")不能被误判为空缺并重新复活来源。
} // 不执行目录校验、文件IO或运行时修改。

/// 从已加载注册表启动安全删除；当前未保存场景也必须先通过引用门。
pub(super) fn start_delete(
    state: &mut VegetationPresetEditorState,
    registry: &VegetationPresetRegistry,
    session: &EditorAuthoringSession,
    preset: &VegetationPresetDescriptor,
) -> Result<(), String> {
    ensure_writable(state, registry)?;
    let names = preset_reference_names(preset);
    if let Some(draft) = session.draft.as_ref()
        && let Some(vegetation) = draft.vegetation.as_ref()
        && vegetation.layers.iter().any(|layer| references_preset(layer, &names))
    {
        return Err("当前未保存场景仍引用该预设；请先删除对应植被层并保存场景".to_owned());
    }
    let baseline = baseline_catalog(registry);
    let mutation = CatalogMutation::Delete {
        id: preset.id.clone(),
    };
    mutate_catalog(baseline.clone(), &mutation)?; // 启动IO前先确认目标确实存在且目录删除后仍合法。
    let baseline_revision = registry.revision;
    let root = workspace_asset_root();
    state.status = "正在后台检查全部场景引用；确认无引用后才会删除…".to_owned();
    state.save_feedback_target = None;
    state.write_task = Some(IoTaskPool::get().spawn(async move {
        write_catalog_transaction(root, baseline, mutation, baseline_revision, None)
    }));
    Ok(())
}

/// 注册表失败快照、加载中或已有任务时不允许覆盖全局目录。
fn ensure_writable(
    state: &VegetationPresetEditorState,
    registry: &VegetationPresetRegistry,
) -> Result<(), String> {
    if state.busy() {
        return Err("已有预设资产检查、保存或热采用任务正在进行".to_owned());
    }
    if let Some(error) = registry.last_error.as_deref() {
        return Err(format!("当前预设目录加载失败，修复后才能写入：{error}"));
    }
    Ok(())
}

/// 把当前已校验注册表冻结为文件乐观并发基线。
fn baseline_catalog(registry: &VegetationPresetRegistry) -> VegetationPresetCatalogAsset {
    VegetationPresetCatalogAsset {
        schema_version: VEGETATION_PRESET_SCHEMA_VERSION,
        presets: registry.presets().to_vec(),
    }
}

/// 在纯内存目录上应用修改并执行完整公共校验。
fn mutate_catalog(
    mut catalog: VegetationPresetCatalogAsset,
    mutation: &CatalogMutation,
) -> Result<VegetationPresetCatalogAsset, String> {
    match mutation {
        CatalogMutation::Upsert {
            original_id: None,
            descriptor,
        } => catalog.presets.push(descriptor.clone()),
        CatalogMutation::Upsert {
            original_id: Some(original_id),
            descriptor,
        } => {
            let existing = catalog
                .presets
                .iter_mut()
                .find(|preset| preset.id == *original_id)
                .ok_or_else(|| format!("待编辑预设{original_id}已不存在"))?;
            if descriptor.id != existing.id
                || descriptor.output_id != existing.output_id
                || descriptor.runtime_layer_id != existing.runtime_layer_id
                || descriptor.prototype_id != existing.prototype_id
                || std::mem::discriminant(&descriptor.runtime)
                    != std::mem::discriminant(&existing.runtime)
            {
                return Err(
                    "编辑只能修改内容参数；稳定ID、输出ID、运行时身份和后端类型已锁定".to_owned(),
                );
            }
            *existing = descriptor.clone();
        }
        CatalogMutation::Delete { id } => {
            let index = catalog
                .presets
                .iter()
                .position(|preset| preset.id == *id)
                .ok_or_else(|| format!("待删除预设{id}已不存在"))?;
            catalog.presets.remove(index);
        }
    }
    ResolvedVegetationPresetCatalog::build(&catalog)?; // 数量不限，但全部结构、路径和身份必须原子有效。
    Ok(catalog)
}

/// 在IO线程核对磁盘基线、扫描引用并原子替换完整目录。
fn write_catalog_transaction(
    root: std::path::PathBuf,
    baseline: VegetationPresetCatalogAsset,
    mutation: CatalogMutation,
    baseline_revision: u64,
    tab_id: Option<u64>,
) -> Result<CatalogWriteResult, String> {
    // 在同一资产根的作者事务之间串行执行基线比较、引用扫描和目录发布。
    let _author_lock = feathrise_scene_content::ContentAuthorLock::acquire(&root)?;
    let catalog_path = safe_asset_path(&root, VEGETATION_PRESET_CATALOG_ASSET_PATH)?;
    let bytes = std::fs::read(&catalog_path)
        .map_err(|error| format!("读取植被预设目录{}失败：{error}", catalog_path.display()))?;
    let disk: VegetationPresetCatalogAsset = serde_json::from_slice(&bytes)
        .map_err(|error| format!("解析植被预设目录{}失败：{error}", catalog_path.display()))?;
    ResolvedVegetationPresetCatalog::build(&disk)?;
    if disk.schema_version != baseline.schema_version || disk.presets != baseline.presets {
        return Err("植被预设目录已被外部修改；已拒绝覆盖，请等待热加载后重试".to_owned());
    }
    if let CatalogMutation::Delete { id } = &mutation {
        let preset = disk
            .presets
            .iter()
            .find(|preset| preset.id == *id)
            .ok_or_else(|| format!("待删除预设{id}已不存在"))?;
        let references = scan_scene_references(&root, &preset_reference_names(preset), None)?.scenes;
        if !references.is_empty() {
            return Err(format!(
                "不能删除预设{}：仍被{}引用",
                preset.label,
                references.join("、")
            ));
        }
    }
    let updated = mutate_catalog(disk, &mutation)?;
    let mut output = serde_json::to_vec_pretty(&updated)
        .map_err(|error| format!("序列化植被预设目录失败：{error}"))?;
    output.push(b'\n');
    atomic_write(&catalog_path, &output)?;
    let (preset_id, deleted, message) = match mutation {
        CatalogMutation::Upsert {
            original_id: None,
            descriptor,
        } => (
            descriptor.id,
            false,
            format!("已新建全局植被预设“{}”", descriptor.label),
        ),
        CatalogMutation::Upsert {
            original_id: Some(_),
            descriptor,
        } => (
            descriptor.id,
            false,
            format!("已更新全局植被预设“{}”", descriptor.label),
        ),
        CatalogMutation::Delete { id } => (id, true, "已安全删除全局植被预设".to_owned()),
    };
    Ok(CatalogWriteResult {
        baseline_revision,
        preset_id,
        deleted,
        tab_id,
        message,
    })
}

/// 非阻塞采用写入结果，并等待AssetServer注册表推进后才开放下一次写入。
pub(super) fn poll_catalog_write(
    mut state: ResMut<VegetationPresetEditorState>,
    mut workspace: ResMut<PresetWorkspaceState>,
    registry: Option<Res<VegetationPresetRegistry>>,
    asset_server: Res<AssetServer>,
    mut editor: ResMut<SceneEditorState>,
) {
    if let Some(task) = state.write_task.as_mut()
        && let Some(result) = check_ready(task)
    {
        state.write_task = None;
        match result {
            Ok(result) => {
                asset_server.reload(VEGETATION_PRESET_CATALOG_ASSET_PATH);
                state.status = "文件已原子保存，正在等待运行时热采用…".to_owned();
                state.adoption = Some(CatalogAdoption {
                    baseline_revision: result.baseline_revision,
                    preset_id: result.preset_id,
                    deleted: result.deleted,
                    tab_id: result.tab_id,
                    message: result.message,
                });
            }
            Err(error) => {
                editor.status = error.clone();
                state.status = error;
                if let Some(target) = state.save_feedback_target.take() {
                    editor.record_operation_result(
                        crate::types::EditorStatusOperation::VegetationPresetSave,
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
    let Some(registry) = registry.as_deref() else {
        return;
    };
    if registry.revision <= adoption.baseline_revision {
        if registry_changed || state.save_feedback_error.is_none() {
            state.observe_save_adoption_error(&mut editor, registry.last_error.as_deref());
        }
        return;
    }
    let adopted = registry.resolve(&adoption.preset_id).is_some();
    if adopted == adoption.deleted {
        let message = if let Some(error) = registry.last_error.as_deref() {
            format!("文件已保存，但新目录热采用失败：{error}")
        } else {
            "目录修订已变化，但目标预设状态不匹配；可能又被外部修改".to_owned()
        };
        editor.status = message.clone();
        state.status = message;
        if let Some(target) = state.save_feedback_target.take() {
            editor.record_operation_result(
                crate::types::EditorStatusOperation::VegetationPresetSave,
                &target,
                crate::types::EditorStatusKind::Error,
            );
        }
        state.adoption = None;
        return;
    }
    let adoption = state.adoption.take().expect("已在上方确认采用状态存在");
    if adoption.deleted {
        if editor.vegetation_selected_preset_id.as_deref() == Some(adoption.preset_id.as_str()) {
            editor.vegetation_selected_preset_id = None;
        }
    } else {
        editor.vegetation_selected_preset_id = Some(adoption.preset_id.clone());
    }
    if let Some(tab_id) = adoption.tab_id
        && let Some(saved) = registry.resolve(&adoption.preset_id).cloned()
        && let Some(draft) = state.draft_mut(tab_id)
    {
        draft.mode = PresetDraftMode::Edit {
            original_id: saved.id.clone(),
        };
        draft.descriptor = saved.clone();
        draft.baseline = saved; // 热采用后的正式值成为新的脏状态基线。
    }
    state.active_field = None;
    state.input_buffer.clear();
    workspace.touch_ui();
    editor.status = adoption.message.clone();
    state.status = adoption.message;
    if let Some(target) = state.save_feedback_target.take() {
        editor.record_operation_result(
            crate::types::EditorStatusOperation::VegetationPresetSave,
            &target,
            crate::types::EditorStatusKind::Success,
        );
    }
}

#[cfg(test)] // 备注持久化回归使用隔离临时目录，不改作者真实配置。
mod notes_tests; // 覆盖来源初值、自由中文、清空和完整事务往返。

#[cfg(test)]
mod feedback_tests;

#[cfg(test)]
mod tests {
    use super::*;
    use super::notes_tests::{TestAssetRoot, write_baseline};
    use feathrise_editor_assets::files::atomic_write_json;
    use feathrise_scene_content::{
        SCENE_CATALOG_ASSET_PATH, SceneCatalogAsset, SceneCatalogEntry, SceneTerrainDescriptor,
        SceneVegetationAsset, SceneVegetationPaintGroup, TerrainId,
    };
    use std::sync::Arc;

    /// 从随包树木复制合法完整数据Mesh，目录事务测试不再依赖已删除的注册后端。
    fn preset(id: &str) -> VegetationPresetDescriptor {
        let catalog: VegetationPresetCatalogAsset = serde_json::from_str(include_str!(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/tests/fixtures/vegetation_presets.vegetation_presets.json"
        )))
        .expect("随包数据预设目录必须可解析");
        let mut preset = catalog
            .presets
            .into_iter()
            .find(|preset| preset.id == "hn01_tree")
            .expect("随包树木数据预设必须存在");
        preset.id = id.to_owned(); // 测试调用方控制规范身份。
        preset.aliases.clear(); // 基线不携带树木历史别名。
        preset.label = id.to_owned(); // 显示名与测试身份保持直观一致。
        preset.output_id = id.to_owned(); // 目录事务据此验证稳定输出身份。
        preset.runtime_layer_id = None; // 使用测试ID派生新的层身份。
        preset.prototype_id = None; // 使用测试ID派生新的Mesh原型身份。
        preset
    }

    #[test]
    fn edit_cannot_change_stable_identity_or_backend() {
        let baseline = VegetationPresetCatalogAsset {
            schema_version: VEGETATION_PRESET_SCHEMA_VERSION,
            presets: vec![preset("tree")],
        };
        let mut changed_id = preset("tree");
        changed_id.output_id = "other".to_owned();
        assert!(
            mutate_catalog(
                baseline.clone(),
                &CatalogMutation::Upsert {
                    original_id: Some("tree".to_owned()),
                    descriptor: changed_id,
                },
            )
            .is_err()
        );
        let deleted = mutate_catalog(
            baseline,
            &CatalogMutation::Delete {
                id: "tree".to_owned(),
            },
        )
        .expect("无引用纯目录删除应合法");
        assert!(deleted.presets.is_empty());
    }

    #[test]
    fn catalog_delete_can_retry_after_the_content_author_lock_is_released() {
        let fixture = TestAssetRoot::new();
        let root = fixture.path();
        let baseline = VegetationPresetCatalogAsset {
            schema_version: VEGETATION_PRESET_SCHEMA_VERSION, presets: vec![preset("tree")],
        };
        write_baseline(root, &baseline);
        atomic_write_json(&root.join(SCENE_CATALOG_ASSET_PATH), &SceneCatalogAsset::default()).unwrap();
        let path = root.join(VEGETATION_PRESET_CATALOG_ASSET_PATH);
        let before = std::fs::read(&path).unwrap();
        let delete = || write_catalog_transaction(root.to_owned(), baseline.clone(),
            CatalogMutation::Delete { id: "tree".into() }, 1, None);

        let held = feathrise_scene_content::ContentAuthorLock::acquire(root).unwrap();
        let error = delete().unwrap_err();
        assert!(error.contains("另一作者正在修改"), "{error}");
        assert_eq!(std::fs::read(&path).unwrap(), before);
        drop(held);
        assert!(delete().unwrap().deleted);
        let disk: VegetationPresetCatalogAsset = serde_json::from_slice(&std::fs::read(path).unwrap()).unwrap();
        assert!(disk.presets.is_empty());
    }

    #[test]
    fn deletion_protects_private_vegetation_and_unused_paint_group_templates() {
        for template_only in [false, true] {
            let fixture = TestAssetRoot::new();
            let root = fixture.path();
            let mut tree = preset("tree");
            tree.aliases.push("old-tree".into());
            let folder = "scenes/EDGE-TEST";
            let entry: SceneCatalogEntry = serde_json::from_value(serde_json::json!({
                "id": "EDGE-TEST", "display_name": "植被场景", "folder": folder,
            })).unwrap();
            let mut manifest = crate::authoring::test_heightfield_draft(Arc::new(vec![0; 121])).manifest;
            let mut terrains = manifest.terrain_objects_for_edit().to_vec();
            let terrain = &mut terrains[0];
            terrain.id = TerrainId::parse("private").unwrap();
            let terrain_folder = terrain.private_folder(&entry.id);
            let mut layer = tree.create_scene_layer(&terrain_folder);
            layer.runtime_profile = Some("old-tree".into());
            let vegetation_path = format!("{terrain_folder}/{}", feathrise_scene_content::SCENE_VEGETATION_FILE_NAME);

            if template_only {
                manifest.vegetation_paint_groups = vec![SceneVegetationPaintGroup {
                    id: "draw-tree".into(), label: "未落笔绘制组".into(), template: layer,
                    targets: [terrain.id.clone()].into(), members: Default::default(),
                }].into();
            } else {
                terrain.vegetation_path = Some(vegetation_path.clone());
                atomic_write_json(&root.join(vegetation_path), &SceneVegetationAsset {
                    scene_id: entry.id.clone(), layers: vec![layer], ..Default::default()
                }).unwrap();
            }
            manifest.terrain = SceneTerrainDescriptor::empty();
            manifest.terrains = Some(terrains.into());
            let scene_path = root.join(entry.manifest_path());
            atomic_write_json(&scene_path, &manifest).unwrap();
            atomic_write_json(&root.join(SCENE_CATALOG_ASSET_PATH), &SceneCatalogAsset {
                scenes: vec![entry], ..Default::default()
            }).unwrap();
            let baseline = VegetationPresetCatalogAsset {
                schema_version: VEGETATION_PRESET_SCHEMA_VERSION, presets: vec![tree],
            };
            write_baseline(root, &baseline);
            let files = [root.join(VEGETATION_PRESET_CATALOG_ASSET_PATH), scene_path];
            let before = files.each_ref().map(|path| std::fs::read(path).unwrap());

            // 两种来源都没有登记场景根植被，旧扫描会成功删除目录中唯一的预设。
            let error = write_catalog_transaction(root.to_owned(), baseline,
                CatalogMutation::Delete { id: "tree".into() }, 1, None)
                .err().expect("正式地形和未落笔的绘制组都应阻止删除");
            assert!(error.contains("仍被植被场景(EDGE-TEST)引用"), "{error}");
            assert_eq!(files.map(|path| std::fs::read(path).unwrap()), before);
        }
    }

    #[test]
    fn model_usage_lists_each_author_layer_and_respects_an_empty_parked_canvas() {
        use super::super::references::DraftCapture;
        use crate::{authoring::EditorAuthoringSession, ui::scene_documents::{SceneDocumentSnapshot, SceneDocuments}};
        use feathrise_scene_content::{SceneVegetationAuthorLayer, SceneVegetationAuthoring};

        let fixture = TestAssetRoot::new();
        let root = fixture.path();
        let mut tree = preset("tree");
        tree.aliases.push("old-tree".into());
        let mut draft = crate::authoring::test_heightfield_draft(Arc::new(vec![0; 121]));
        let folder = "scenes/usage";
        let relative = format!("{folder}/{}", feathrise_scene_content::SCENE_VEGETATION_FILE_NAME);
        let entry: SceneCatalogEntry = serde_json::from_value(serde_json::json!({
            "id": draft.scene_id, "display_name": "模型引用", "folder": folder, "vegetation_path": relative,
        })).unwrap();
        let mut output = tree.create_scene_layer(folder);
        output.runtime_profile = Some("old-tree".into());
        let authoring = SceneVegetationAuthoring {
            groups: vec![serde_json::from_value(serde_json::json!({
                "id": "base", "label": "共用组", "mode": "additive", "output_merge": "maximum",
            })).unwrap()],
            layers: ["forest-west", "forest-east"].into_iter().map(|id| SceneVegetationAuthorLayer {
                id: id.into(), label: id.into(), group_id: "base".into(), output_layer_id: output.id.clone(),
                density_source_path: format!("{folder}/vegetation/author/{id}.r8"), resolution: output.resolution,
                enabled: true, locked: false, opacity: 1.0, priority: 0, weight: 1.0,
            }).collect(),
        };
        authoring.validate(std::slice::from_ref(&output)).unwrap();
        let mut vegetation = SceneVegetationAsset { scene_id: entry.id.clone(), layers: vec![output],
            authoring: Some(authoring), ..Default::default() };
        atomic_write_json(&root.join(&relative), &vegetation).unwrap();
        atomic_write_json(&root.join(entry.manifest_path()), &draft.manifest).unwrap();
        atomic_write_json(&root.join(SCENE_CATALOG_ASSET_PATH), &SceneCatalogAsset {
            scenes: vec![entry.clone()], ..Default::default()
        }).unwrap();

        let names = preset_reference_names(&tree);
        let scan = |capture| scan_scene_references(root, &names, Some(capture)).unwrap().usages;
        let disk = scan(DraftCapture::default());
        let rows: Vec<_> = disk.iter().map(|row| (row.id.as_str(), row.index, row.legacy_output)).collect();
        assert_eq!(rows, [("forest-west", 0, false), ("forest-east", 1, false)]);

        vegetation.authoring.as_mut().unwrap().layers.clear();
        draft.vegetation = Some(vegetation);
        let parked = EditorAuthoringSession { draft: Some(draft), ..Default::default() };
        let mut docs = SceneDocuments::default();
        docs.parked.insert(entry.id, SceneDocumentSnapshot::with_test_session(parked));
        let mut capture = DraftCapture::default();
        assert!((0..8).any(|_| capture.advance(&EditorAuthoringSession::default(), Some(&docs), &names, 3)));
        assert!(scan(capture).is_empty(), "停放画布的空结果也必须覆盖磁盘旧图层");
        assert_eq!(scan_scene_references(root, &names, None).unwrap().scenes.len(), 1);
    }
}
