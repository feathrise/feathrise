//! 场景会话管理保存等待、创建票据与目录回执。
use super::{creation_input::{SceneDimensions, validated_creation_request}, files::workspace_asset_root};
#[cfg(test)]
pub(crate) use super::creation_input::new_scene_surface_asset;
use feathrise_scene_content::{SceneId, SCENE_CATALOG_ASSET_PATH};
use crate::constants::SCENE_FOLDER_ASSET_PATH; // 创建归入虚拟文件夹后显式刷新编辑器专用资产。
use crate::scene_browser::{expand_folder_ancestors, selected_container_folder_id}; // 树选择决定创建归属并在成功后展开完整父链。
use crate::resources::{
    EditorAssetCatalog, NewSceneForm, SceneBrowserState, SceneCreationResult, SceneCreationTask, SceneEditorState, SceneFolderPersistence,
};
use crate::types::{SceneBrowserItem, SceneCreationRequest, NewSceneTerrainMode};
use crate::types::{EditorStatusKind, EditorStatusOperation, EditorStatusTarget};
use bevy::prelude::*; // ECS资源与日志。
use bevy::tasks::futures::check_ready; // Update只非阻塞探测任务结果。
use bevy::tasks::IoTaskPool; // 空容器和分页高度源的目录事务均在IO池完成。
/// 启动一份已经校验的创建快照；调用方保证同一时间没有其他在途事务。
fn start_scene_creation(
    editor: &mut SceneEditorState,
    task: &mut SceneCreationTask,
    request: SceneCreationRequest,
) {
    let dimensions = SceneDimensions::for_mode(
        request.terrain_mode,
        request.width_meters,        // 启动前再次确认冻结的世界X尺寸。
        request.length_meters,       // 启动前再次确认冻结的世界Z尺寸。
        request.terrain_cell_meters, // 启动前按路线再次确认作者格距与容量。
    )
    .expect("新建请求在进入任务槽前已经完成尺寸校验");
    let width_meters = request.width_meters;
    let length_meters = request.length_meters;
    let terrain_mode = request.terrain_mode;
    let display_name = request.display_name.clone();
    task.feedback_target = Some(EditorStatusTarget::new(&display_name, &display_name)); // 名称在进入后台前冻结，失败回执不读取后来修改的输入。
    task.ticket = task.ticket.wrapping_add(1);
    let ticket = task.ticket;
    let asset_root = workspace_asset_root();
    let create_scene = task.io().create;
    task.task = Some(IoTaskPool::get().spawn(async move {
        (
            ticket,
            create_scene(&asset_root, request).map(SceneCreationResult::Created),
        )
    })); // 同一任务槽和票据覆盖可选计算、IO及发布阶段，主线程始终只非阻塞轮询。
    let grid_label = match terrain_mode {
        NewSceneTerrainMode::Empty => "无地形格点",
        NewSceneTerrainMode::SparseClipmap => "稀疏作者格点",
    };
    editor.status = format!(
        "正在后台生成场景“{display_name}”：{width_meters}×{length_meters}米，{}，{grid_label}{}×{}",
        terrain_mode.label(),
        dimensions.terrain_mesh_resolution[0],
        dimensions.terrain_mesh_resolution[1],
    ); // 作者在生成期间可核对已经冻结的路线和实际规格。
}

/// 前台拒绝只形成需处理回执，不启动IO、不修改保存等待或创建票据。
fn record_creation_warning(editor: &mut SceneEditorState, form: &NewSceneForm) {
    let name = form.name.trim();
    let target = EditorStatusTarget::new(name, name);
    editor.record_operation_result(
        EditorStatusOperation::SceneCreate,
        &target,
        EditorStatusKind::Warning,
    );
}

/// 从UI请求一次创建；多文档入口保留源草稿，独立旧入口继续先保存。
pub(crate) fn request_scene_creation(
    editor: &mut SceneEditorState,
    form: &NewSceneForm,
    task: &mut SceneCreationTask,
    browser: &SceneBrowserState,
    persistence: &SceneFolderPersistence,
    preserve_document: bool,
) {
    if task.busy() {
        editor.status = "已有场景创建请求正在执行".to_owned();
        record_creation_warning(editor, form);
        return;
    }
    if persistence.busy() {
        editor.status = "场景归类保存完成前不能新建场景".to_owned();
        record_creation_warning(editor, form);
        return; // 创建任务必须冻结已落盘的归类字节基线。
    }
    if let Some(reason) = browser.write_blocked.as_deref() {
        editor.status = format!("场景归类尚未就绪，不能新建场景：{reason}");
        record_creation_warning(editor, form);
        return; // 首载或损坏时不能误把已选归类上下文猜成根。
    }
    let mut request = match validated_creation_request(
        &form.name,
        "",
        "",
        "",
        NewSceneTerrainMode::Empty, // 场景创建只生成容器，网格规格和LOD由添加网格事务创建。
    ) {
        Ok(value) => value,
        Err(error) => {
            editor.status = error; // 弹框内和底栏同时显示精确字段错误。
            record_creation_warning(editor, form);
            return;
        }
    };
    request.folder_id =
        selected_container_folder_id(&browser.document, browser.selected_item.as_ref()); // 目录选择归入该目录，场景选择沿用其父级，根或空选择归入根。
    request.notes.clone_from(&form.notes); // 保存当前场景期间冻结备注，后续输入不能改写本次创建。
    request.folder_source_bytes = browser.source_bytes.clone(); // 后台发布前使用精确原字节检测并发。
    if editor.dirty && !preserve_document {
        let display_name = request.display_name.clone();
        task.pending_after_save = Some(request); // 冻结输入，保存期间后续键盘事件不能改变目标。
        editor.save_requested = true; // 复用既有原子保存、派生资源和失败处理，不另写旁路。
        editor.status =
            format!("当前场景有未保存修改；正在先保存当前场景，成功后继续创建“{display_name}”");
        return;
    }
    start_scene_creation(editor, task, request);
}

/// 创建和复制共用场景目录采用；后台确认的归属与选中身份始终属于同一个场景。
fn adopt_created_scene_directory(
    editor: &mut SceneEditorState,
    browser: &mut SceneBrowserState,
    asset_server: &AssetServer,
    id: &SceneId,
    folder: Option<&crate::types::SceneFolderFileSnapshot>,
) {
    asset_server.reload(SCENE_CATALOG_ASSET_PATH);
    if let Some(snapshot) = folder {
        browser.document = snapshot.document.clone();
        browser.source_bytes = Some(snapshot.source_bytes.clone());
        browser.initial_load_resolved = true;
        browser.document_revision = browser.document_revision.wrapping_add(1);
        browser.write_blocked = None;
        browser.last_error = None;
        asset_server.reload(SCENE_FOLDER_ASSET_PATH); // 同进程连续发布不依赖文件监听合并时序。
    }
    let folder = browser.document.scene_folders.get(id.as_str()).map(String::as_str);
    if expand_folder_ancestors(&browser.document, folder, &mut browser.expanded_folder_ids) {
        browser.expansion_revision = browser.expansion_revision.wrapping_add(1);
    }
    browser.select_only(Some(SceneBrowserItem::Scene(id.clone())));
    editor.scene_list_selection_id = Some(id.clone());
}

/// 非阻塞采用新场景结果；显式刷新目录，避免连续原子替换被文件监听合并。
pub(crate) fn poll_scene_creation(
    mut task: ResMut<SceneCreationTask>,
    mut editor: ResMut<SceneEditorState>,
    mut form: ResMut<NewSceneForm>,
    mut assets: ResMut<EditorAssetCatalog>,
    mut browser: ResMut<SceneBrowserState>,
    asset_server: Res<AssetServer>,
) {
    if task.task.is_none()
        && !editor.dirty
        && let Some(request) = task.pending_after_save.take()
    {
        start_scene_creation(&mut editor, &mut task, request); // 保存成功后的下一帧继续原确认请求。
    }
    if let Some(control) = task.copy_control.as_ref()
        && !control.is_cancel_requested()
        && let Some(stage) = control.progress()
        && editor.status != stage
    {
        stage.clone_into(&mut editor.status);
    }
    let Some(in_flight) = task.task.as_mut() else {
        return;
    };
    let Some((ticket, result)) = check_ready(in_flight) else {
        return;
    };
    task.task = None;
    if ticket != task.ticket {
        return;
    }
    let copy = task.copy_control.take();
    match result {
        Ok(SceneCreationResult::Created(created)) => {
            adopt_created_scene_directory(&mut editor, &mut browser, &asset_server,
                &created.scene_id, created.folder_snapshot.as_ref());
            let grid_label = match created.terrain_mode {
                NewSceneTerrainMode::Empty => "无地形格点",
                NewSceneTerrainMode::SparseClipmap => "稀疏作者格点",
            };
            editor.queue_scene_transition(
                created.scene_id.clone(),
                format!(
                    "场景{} [{}]已创建：{}×{}米，{}，{grid_label}{}×{}；正在等待目录热加载并自动进入",
                    created.display_name,
                    created.scene_id,
                    created.width_meters,
                    created.length_meters,
                    created.terrain_mode.label(),
                    created.terrain_mesh_resolution[0],
                    created.terrain_mesh_resolution[1],
                ),
            ); // 创建结果不能只停留在选中态，必须登记等待清单就绪的正式切换场景请求。
            form.close(&mut editor);
            assets.current_folder = created.folder;
            assets.requested_revision = assets.requested_revision.wrapping_add(1);
            if let Some(target) = task.feedback_target.take() {
                editor.record_operation_result(
                    EditorStatusOperation::SceneCreate,
                    &target,
                    EditorStatusKind::Success,
                ); // 完整目录已发布；原自动进入仍由切换场景任务表示，不能冒充场景已就绪。
            }
            info!("{}", editor.status);
        }
        Ok(SceneCreationResult::Copied(copied)) => {
            adopt_created_scene_directory(&mut editor, &mut browser, &asset_server,
                &copied.scene_id, copied.folder_snapshot.as_ref());
            // 复制只登记并选中副本，当前作者文档、视口和草稿继续由原会话持有。
            form.close(&mut editor);
            assets.requested_revision = assets.requested_revision.wrapping_add(1);
            editor.status = format!("场景“{}”已复制，可在场景列表打开副本", copied.display_name);
            if let Some(target) = task.feedback_target.take() {
                editor.record_operation_result(EditorStatusOperation::SceneCopy, &target, EditorStatusKind::Success);
            }
        }
        Err(error) => {
            let (operation, kind) = if let Some(control) = copy {
                if control.is_cancel_requested() {
                    form.close(&mut editor);
                }
                editor.status = format!("复制场景未完成：{error}");
                (EditorStatusOperation::SceneCopy, if control.is_cancel_requested() {
                    EditorStatusKind::Warning
                } else {
                    EditorStatusKind::Error
                })
            } else {
                editor.status = format!("新建场景失败：{error}");
                (EditorStatusOperation::SceneCreate, EditorStatusKind::Error)
            };
            if let Some(target) = task.feedback_target.take() {
                editor.record_operation_result(operation, &target, kind);
            }
            error!("{}", editor.status);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dirty_scene_confirmation_queues_save_then_creation_snapshot() {
        let mut editor = SceneEditorState { dirty: true, ..default() };
        let form = NewSceneForm {
            name: "  第二个场景  ".to_owned(),
            notes: "入口村落\n待完善河岸".to_owned(), // 保存等待期间也必须冻结多行备注。
            ..default()
        };
        let mut task = SceneCreationTask::default();
        let browser = SceneBrowserState {
            write_blocked: None, // 模拟归类资产已经完成缺失或有效首载。
            ..default()
        };
        request_scene_creation(
            &mut editor,
            &form,
            &mut task,
            &browser,
            &SceneFolderPersistence::default(),
            false,
        );
        assert!(editor.save_requested); // 一次点击必须主动推进保存，而不是静默拒绝。
        assert!(task.task.is_none()); // 当前草稿尚未保存时不能提前切换场景。
        assert_eq!(
            task.pending_after_save,
            Some(SceneCreationRequest {
                collision_lods: Vec::new(), // GLB确认快照不消费稀疏碰撞列表。
                display_lods: None,         // GLB确认快照不携带SparseClipmap显示配置。
                display_name: "第二个场景".to_owned(),
                notes: "入口村落\n待完善河岸".to_owned(), // 当前未保存场景不会吞掉本次备注输入。
                width_meters: 1.0,
                length_meters: 1.0,
                terrain_mode: NewSceneTerrainMode::Empty, // 新建只冻结空容器与文本资料。
                terrain_cell_meters: 2.0, // 弹框默认作者格距与待保存的确认请求一起冻结。
                folder_id: None,
                folder_source_bytes: None,
            })
        ); // 后台保存期间作者输入变化不得改变原请求。
    }

    #[test]
    fn scene_creation_ignores_stale_geometry_and_never_creates_scene_level_lods() {
        let mut editor = SceneEditorState { dirty: true, ..default() };
        let form = NewSceneForm {
            name: "空容器场景".into(),
            ..default()
        };
        let mut task = SceneCreationTask::default();
        request_scene_creation(&mut editor, &form, &mut task, &SceneBrowserState {
            write_blocked: None, ..default()
        }, &SceneFolderPersistence::default(), false);
        let request = task.pending_after_save.as_ref().expect("先保存当前场景，再创建空容器");
        assert_eq!(request.terrain_mode, NewSceneTerrainMode::Empty);
        assert!(request.collision_lods.is_empty());
        assert!(request.display_lods.is_none());
        assert_eq!((request.width_meters, request.length_meters), (1.0, 1.0));
    }
}
