//! 离开被删除场景后再提交待删除快照，当前文档和后台文档均参加引用校验。
use super::files::workspace_asset_root;
pub(crate) use feathrise_editor_scene_model::io::scene_deletion_request;
use feathrise_scene_content::{ActiveDynamicScene, SCENE_CATALOG_ASSET_PATH};
use bevy::prelude::*; // ECS资源、状态、AssetServer与日志。
use bevy::tasks::IoTaskPool; // 目录扫描、JSON读写和文件夹移动全部离开帧关键路径。
use bevy::tasks::futures::check_ready; // 主线程只非阻塞探测单一删除任务。
use feathrise_scene_core::state::ScenePhase; // 只有安全到达HN-01后才允许移动当前场景目录。
use crate::constants::SCENE_FOLDER_ASSET_PATH; // 删除归属后显式刷新编辑器专用归类资产。
use crate::scene_browser::{scene_is_visible_in_tree}; // 联合事务完成后只把当前树中真实可见的安全场景设为回退高亮。
use crate::scene_identity::active_gameplay_scene_id; // 后台回收只在确认计划指定的安全场景真正运行时启动。
use crate::resources::{EditorAssetCatalog, SceneBrowserState, SceneDeletionTask, SceneEditorState}; // 删除状态机、虚拟目录与资产浏览刷新。
use crate::types::{SceneBrowserItem, SceneDeletionMode, SceneDeletionRequest}; // 后台只接收和返回轻量拥有数据。
/// HN-01切换完成后启动唯一IO事务；完整请求值移入后台线程。
fn start_scene_deletion(
    editor: &mut SceneEditorState,    // 状态栏立即显示后台阶段。
    deletion: &mut SceneDeletionTask, // 单一任务槽提供票据和背压。
    request: SceneDeletionRequest,    // 已确认并离开目标场景的冻结请求。
    mode: SceneDeletionMode,          // 等待期间沿用点击确认时冻结的方式。
    references: crate::resources::SceneDeletionReferences,
    stale: bool,
    io: feathrise_editor_scene_model::io::SceneIo,
) {
    deletion.ticket = deletion.ticket.wrapping_add(1); // 每次真实文件事务使用新票据。
    let ticket = deletion.ticket; // 闭包只捕获Copy票据与拥有请求。
    let display_name = request.display_name.clone(); // 主线程状态不等待后台访问请求。
    deletion.feedback_target = Some(crate::types::EditorStatusTarget::new(
        request.scene_id.as_str(),
        &display_name,
    )); // 仅冻结表现对象，后台请求及安全检查完全沿用原事务。
    deletion.task = Some(IoTaskPool::get().spawn(async move {
        let result = if stale { Err("引用检查期间作者文档发生变化，请重新删除".to_owned()) }
            else { ensure_no_draft_referrers(&references, &request.scene_id).and_then(|()| (io.delete)(&workspace_asset_root(), &request, mode)) };
        (ticket, result) // 冻结引用的释放与正式文件检查均属于同一后台席位。
    })); // single-flight槽保证没有第二个删除并发改写catalog。
    editor.status = format!("正在后台执行{}：场景“{display_name}”", mode.label());
}

fn ensure_no_draft_referrers(references: &crate::resources::SceneDeletionReferences,
    target: &feathrise_scene_content::SceneId) -> Result<(), String> {
    for (map, references) in &references.entries {
        if map != target && references.iter().any(|reference| &reference.source_scene_id == target) {
            return Err(format!("打开的场景{map}仍把{target}作为子场景引用；请先移除并保存引用"));
        }
    }
    Ok(())
}

/// 等待期间目标被重新占用时结束这一次意图，不能一直锁住关闭标签的入口。
fn cancel_pending_deletion(deletion: &mut SceneDeletionTask, editor: &mut SceneEditorState, reason: String) {
    let plan = deletion.pending_start.take().expect("只取消已确认的计划");
    deletion.references = None;
    editor.status = reason;
    editor.record_operation_result(
        crate::types::EditorStatusOperation::SceneDelete,
        &crate::types::EditorStatusTarget::new(plan.request.scene_id.as_str(), &plan.request.display_name),
        crate::types::EditorStatusKind::Error,
    );
}

/// 等待安全回退并非阻塞采用删除结果；稳定帧只检查轻量状态和一个任务句柄。
pub(crate) fn poll_scene_deletion(
    io: Res<feathrise_editor_scene_model::io::SceneIo>,
    current_scene: Res<State<ScenePhase>>,   // 核对当前正式场景状态。
    active_dynamic: Res<ActiveDynamicScene>,  // 统一动态场景还需要真实SceneId。
    mut deletion: ResMut<SceneDeletionTask>,  // 维护切换场景等待、任务句柄和票据。
    mut editor: ResMut<SceneEditorState>,     // 更新选中页和用户可见阶段。
    mut assets: ResMut<EditorAssetCatalog>, // 已删除私有目录不能继续作为资产浏览位置。
    mut browser: ResMut<SceneBrowserState>,   // 删除归属键后同步采用完整虚拟目录快照。
    asset_server: Res<AssetServer>,         // 成功后显式请求全局目录热重载。
    documents: Option<Res<crate::ui::scene_documents::SceneDocuments>>,
    session: Option<Res<super::EditorAuthoringSession>>,
    world: crate::resources::SceneEditorWorldSession,
    mut residency: Option<ResMut<feathrise_scene::ResidentScenes>>,
    save: Option<Res<super::DraftSaveTask>>,
) {
    if deletion.task.is_none()
        && let Some(plan) = deletion.pending_start.as_ref()
    {
        let active_scene_id = active_gameplay_scene_id(*current_scene.get(), &active_dynamic); // 动态MAP不用共用场景枚举冒充身份。
        let world_stable = world.ready() || world.idle_menu();
        let safe_ready = active_scene_id == plan.safe_active_scene_id
            && active_scene_id.as_ref() != Some(&plan.request.scene_id)
            && if plan.safe_active_scene_id.is_some() { world.ready() } else { world.idle_menu() && editor.selected_scene_id.is_none() }
            && editor.pending_scene_transition.is_none()
            && !editor.scene_transition_in_progress; // 目标已卸载且完整就绪，作者外壳可见不能冒充切换场景完成。
        if safe_ready {
            let target = &plan.request.scene_id;
            let current = session.as_ref().and_then(|session| session.draft.as_ref()).map(|draft| draft.scene_id.clone());
            // 确认到真正派发之间可能隔许多帧，迟到的编辑或新保存都必须让本次确认失效。
            if editor.dirty || editor.save_requested || save.as_ref().is_some_and(|task| task.task.is_some()) {
                cancel_pending_deletion(&mut deletion, &mut editor, "当前场景有修改或正在保存，未删除文件。请处理完修改后重试".into());
                return;
            }
            // 会话索引覆盖已打开和正在打开的标签。停放的草稿也不能由删除操作代为关闭。
            if editor.selected_scene_id != active_scene_id || current.as_ref() == Some(target)
                || documents.as_ref().is_some_and(|docs| docs.sessions.identity(target).is_some()
                    || docs.parked.contains_key(target))
            {
                cancel_pending_deletion(&mut deletion, &mut editor, "场景文档已变化，未删除文件。请核对并关闭目标标签后重试".into());
                return;
            }
            if documents.as_ref().is_some_and(|docs| docs.history_task.is_some() || docs.pending_history.is_some()) { return; }
            if let Some(scenes) = residency.as_mut() && scenes.contains(target) {
                // 没有文档的残留登记也要有退出请求。绝不把已排队当成实体已经退出。
                if scenes.request_unused_retirement(target) {
                    if editor.status != "正在等待场景资源退出" {
                        editor.status = "正在等待场景资源退出".into();
                    }
                } else {
                    cancel_pending_deletion(&mut deletion, &mut editor, "目标场景仍在使用，未删除文件。请关闭目标场景后重试".into());
                }
                return;
            }
            let revision = session.as_ref().map_or(0, |session| session.revision);
            let capture = deletion.references.get_or_insert_with(|| {
                let mut capture = crate::resources::SceneDeletionReferences { current: current.clone(), revision, ..default() };
                if let Some(draft) = session.as_ref().and_then(|session| session.draft.as_ref()) {
                    capture.entries.insert(draft.scene_id.clone(), draft.manifest.subscenes.clone());
                }
                capture
            });
            let stale = capture.current != current || capture.revision != revision;
            let mut complete = documents.is_none();
            if !stale && let Some(documents) = documents.as_ref() {
                for _ in 0..2 {
                    let next = match &capture.cursor {
                        Some(cursor) => documents.parked.range((std::ops::Bound::Excluded(cursor), std::ops::Bound::Unbounded)).next(),
                        None => documents.parked.first_key_value(),
                    };
                    let Some((id, document)) = next else { complete = true; break; };
                    capture.cursor = Some(id.clone());
                    if let Some(draft) = document.session.draft.as_ref() { capture.entries.insert(id.clone(), draft.manifest.subscenes.clone()); }
                }
            }
            if !complete && !stale { editor.status = "正在检查打开文档中的子场景引用".into(); return; }
            let references = deletion.references.take().unwrap();
            let plan = deletion
                .pending_start
                .take()
                .expect("已确认存在等待删除计划"); // 同帧只取走一次冻结目标与安全身份。
            start_scene_deletion(&mut editor, &mut deletion, plan.request, plan.mode, references, stale, *io); // 目标未被玩法世界使用时才触碰私有目录。
        } else if editor.open
            && world_stable
            && editor.pending_scene_transition.is_none()
            && !editor.scene_transition_in_progress
            && *current_scene.get() != ScenePhase::Loading
        {
            let expected = plan.safe_active_scene_id.as_ref().map_or("空工作台", |id| id.as_str());
            let reason = format!("当前运行场景未稳定在{expected}，场景{}没有删除", plan.request.scene_id);
            cancel_pending_deletion(&mut deletion, &mut editor, reason);
        }
    }

    let Some(in_flight) = deletion.task.as_mut() else {
        return; // 没有文件任务时稳定帧立即返回。
    };
    let Some((ticket, result)) = check_ready(in_flight) else {
        return; // 未完成时不等待、不轮询文件系统。
    };
    deletion.task = None; // 已完成任务释放唯一并发槽。
    if ticket != deletion.ticket {
        return; // 迟到票据不得刷新目录或改写当前会话。
    }
    match result {
        Ok(deleted) => {
            asset_server.reload(SCENE_CATALOG_ASSET_PATH); // 不仅依赖文件监听合并时序。
            if let Some(snapshot) = deleted.folder_snapshot.as_ref() {
                browser.document = snapshot.document.clone(); // 与联合事务成功磁盘值保持一致。
                browser.source_bytes = Some(snapshot.source_bytes.clone()); // 更新下一次并发检测基线。
                browser.initial_load_resolved = true; // 联合事务成功值已经是明确有效归类资产。
                browser.document_revision = browser.document_revision.wrapping_add(1); // 重建完整虚拟树索引。
                browser.write_blocked = None; // 正常删除保持结构写入口开放。
                browser.last_error = None; // 清除旧瞬时诊断。
                asset_server.reload(SCENE_FOLDER_ASSET_PATH); // 不依赖文件监听合并时序。
            }
            let visible_fallback_scene = editor.selected_scene_id.clone().filter(|scene_id| {
                scene_is_visible_in_tree(&browser.document, &browser.expanded_folder_ids, scene_id)
            }); // 安全场景只有整条父链展开时才是合法可见行选择。
            if browser.selected_item.as_ref() == Some(&SceneBrowserItem::Scene(deleted.scene_id.clone()))
            {
                browser.select_only(visible_fallback_scene.clone().map(SceneBrowserItem::Scene)); // 不继承旧整理选集或其他目录中的隐藏高亮。
            }
            if editor.scene_list_selection_id.as_ref() == Some(&deleted.scene_id) {
                editor.scene_list_selection_id = visible_fallback_scene; // 展开树看不到安全场景时清除旧按钮目标。
            }
            // 直接使用后台核实的根，按完整路径分量区分同名前缀的相邻目录。
            if deleted.source_folders.iter().any(|root| std::path::Path::new(&assets.current_folder).starts_with(root)) {
                assets.current_folder = "scenes".to_owned(); // 离开已经移动的私有目录。
                assets.page = 0; // 新目录从第一页显示。
            }
            assets.requested_revision = assets.requested_revision.wrapping_add(1); // 无论浏览到哪一层，都异步移除已回收目录的旧快照。
            editor.status = if let Some(warning) = deleted.cleanup_warning.as_deref() {
                format!("场景“{}” [{}]：{warning}", deleted.display_name, deleted.scene_id)
            } else if deleted.permanently_deleted {
                format!("场景“{}” [{}]已直接删除；文件不可恢复", deleted.display_name, deleted.scene_id)
            } else if let Some(trash_folder) = deleted.trash_folder.as_deref() {
                format!(
                    "场景“{}” [{}]已移入 assets/{trash_folder}；可人工恢复",
                    deleted.display_name, deleted.scene_id
                ) // 真实目录仍显示可恢复位置。
            } else {
                format!(
                    "场景“{}” [{}]的文件夹已不存在；已清理场景目录和归类记录",
                    deleted.display_name, deleted.scene_id
                ) // 手动删除后只报告本次真正完成的元数据清理。
            };
            info!("{}", editor.status); // 开发日志保留同一可审计结果。
            if let Some(target) = deletion.feedback_target.take() {
                editor.record_operation_result(
                    crate::types::EditorStatusOperation::SceneDelete,
                    &target,
                    if deleted.cleanup_warning.is_some() { crate::types::EditorStatusKind::Warning }
                        else { crate::types::EditorStatusKind::Success },
                ); // 半删失败也要采用已提交目录，但不能显示完整成功。
            }
        }
        Err(error) => {
            editor.status = format!("删除场景失败：{error}"); // 双重失败时不笼统声称目录仍可见，具体恢复结果由事务错误说明。
            if let Some(target) = deletion.feedback_target.take() {
                editor.record_operation_result(
                    crate::types::EditorStatusOperation::SceneDelete,
                    &target,
                    crate::types::EditorStatusKind::Error,
                );
            }
            error!("{}", editor.status); // 文件与引用错误进入明确诊断。
        }
    }
}

#[cfg(test)]
mod tests {
    use feathrise_editor_scene_io::test_support::{delete_scene_at, delete_scene_with_cleanup};
    use crate::types::DeletedScene;
    use feathrise_scene_content::authoring_io::read_json_file;
    use std::path::{Path, PathBuf};
    use feathrise_scene_content::{SceneCatalogAsset, SceneCatalogEntry, ScenePortalsAsset, SCENE_SCHEMA_VERSION};
    use super::super::files::{atomic_write_json, decode_scene_catalog};
const FALLBACK_SCENE_ID: &str = "HN-01"; // 文件事务测试使用受保护的开封正式场景作为保留目录项。
fn move_scene_to_trash_at(asset_root: &Path, request: &SceneDeletionRequest) -> Result<DeletedScene, String> {
    delete_scene_at(asset_root, request, SceneDeletionMode::Recycle)
}

    use std::sync::atomic::{AtomicU64, Ordering}; // 并行测试使用进程内唯一临时目录。

    use feathrise_scene_content::{ScenePortalRecord, ScenePortalTarget}; // 构造真实跨场景传送引用。

    use crate::types::{SceneFolderDocument, SceneFolderRecord}; // 验证删除事务同步移除虚拟归属。

    use super::*; // 直接验证可注入assets根的完整文件事务。

    #[test]
    fn unsaved_and_parked_document_references_block_source_deletion() {
        use feathrise_scene_content::{SceneInstanceId, SceneInstancePlacement};
        use std::sync::Arc;
        let source = feathrise_scene_content::SceneId::parse("SCENE-source").unwrap();
        let parent = feathrise_scene_content::SceneId::parse("SCENE-parent").unwrap();
        let other = feathrise_scene_content::SceneId::parse("SCENE-other").unwrap();
        let mut references = crate::resources::SceneDeletionReferences::default();
        references.entries.insert(parent.clone(), Arc::from([SceneInstancePlacement {
            id: SceneInstanceId::parse("village").unwrap(), source_scene_id: source.clone(),
            label: "未保存引用".into(), transform: default() }]));
        references.current = Some(parent.clone());
        assert!(ensure_no_draft_referrers(&references, &source).unwrap_err().contains(parent.as_str()));
        references.current = Some(other.clone()); // 停放的父文档仍持有草稿引用，不能借切换场景绕过保护。
        assert!(ensure_no_draft_referrers(&references, &source).is_err());
        assert!(ensure_no_draft_referrers(&references, &other).is_ok());
        references.entries.insert(parent, Arc::from([]));
        assert!(ensure_no_draft_referrers(&references, &source).is_ok());
    }

    #[test]
    fn visible_editor_keeps_deletion_plan_until_safe_scene_loading_finishes() {
        let target = feathrise_scene_content::SceneId::parse("SCENE-wait-delete").unwrap();
        let mut app = App::new();
        app.insert_resource(feathrise_editor_scene_io::SCENE_IO);
        app.add_plugins((MinimalPlugins, bevy::asset::AssetPlugin::default()));
        app.insert_resource(SceneEditorState {
            open: true,
            scene_transition_in_progress: true,
            ..default()
        })
        .insert_resource(ActiveDynamicScene { scene_id: Some(target.clone()) })
        .insert_resource(SceneDeletionTask {
            pending_start: Some(crate::types::SceneDeletionPlan {
                request: SceneDeletionRequest {
                    folder: format!("scenes/{target}"),
                    scene_id: target,
                    display_name: "待回收场景".to_owned(),
                },
                safe_active_scene_id: Some(feathrise_scene_content::SceneId::parse("HN-01").unwrap()),
                mode: SceneDeletionMode::Recycle,
            }),
            ..default()
        })
        .init_resource::<EditorAssetCatalog>()
        .init_resource::<SceneBrowserState>()
        .add_systems(Update, poll_scene_deletion);
        for scene in [ScenePhase::Active, ScenePhase::Loading, ScenePhase::Active] {
            app.insert_resource(State::new(scene));
            app.update();
            let deletion = app.world().resource::<SceneDeletionTask>();
            assert!(deletion.pending_start.is_some()); // 工作台可见及到达场景枚举都不能提前取消计划。
            assert!(deletion.task.is_none()); // 未完整就绪前绝不启动目录移动，不触碰正式资产。
        }
    }

    #[test]
    fn changes_during_deletion_checks_cancel_without_touching_files() {
        use crate::ui::scene_documents::SceneDocuments;
        let safe = feathrise_scene_content::SceneId::parse("SCENE-source").unwrap();
        let target = feathrise_scene_content::SceneId::parse("SCENE-copy").unwrap();
        let mut app = App::new();
        app.add_plugins((MinimalPlugins, bevy::asset::AssetPlugin::default()))
            .insert_resource(feathrise_editor_scene_io::SCENE_IO)
            .insert_resource(State::new(ScenePhase::Active))
            .insert_resource(ActiveDynamicScene { scene_id: Some(safe.clone()) })
            .insert_resource(SceneEditorState { open: true, selected_scene_id: Some(safe.clone()), ..default() })
            .init_resource::<SceneDocuments>()
            .init_resource::<EditorAssetCatalog>()
            .init_resource::<SceneBrowserState>()
            .add_systems(Update, poll_scene_deletion);
        for (dirty, saving, opening) in [(true, false, false), (false, true, false), (false, false, true)] {
            let mut editor = app.world_mut().resource_mut::<SceneEditorState>();
            editor.dirty = dirty;
            editor.save_requested = saving;
            if opening {
                // 新会话已取得身份，实际标签还未绘制。
                let _ = app.world_mut().resource_mut::<SceneDocuments>().sessions.begin(&target);
            }
            app.insert_resource(SceneDeletionTask {
                pending_start: Some(crate::types::SceneDeletionPlan {
                    request: SceneDeletionRequest { folder: format!("scenes/{target}"), scene_id: target.clone(), display_name: "1 副本".into() },
                    safe_active_scene_id: Some(safe.clone()),
                    mode: SceneDeletionMode::Permanent,
                }),
                references: Some(crate::resources::SceneDeletionReferences { revision: 1, ..default() }),
                ..default()
            });
            app.update();
            let deletion = app.world().resource::<SceneDeletionTask>();
            assert!(!deletion.busy() && deletion.references.is_none());
            assert_eq!(deletion.ticket, 0);
            assert!(app.world().resource::<SceneEditorState>().status.contains("未删除文件"));
        }
        assert!(app.world().resource::<SceneDocuments>().sessions.identity(&target).is_some());
    }

    #[test]
    fn empty_workspace_deletion_waits_for_world_handoff_then_starts_the_confirmed_plan() {
        let target = feathrise_scene_content::SceneId::parse("SCENE-empty-workspace-delete").unwrap();
        let mut app = App::new();
        app.insert_resource(feathrise_editor_scene_io::SCENE_IO);
        app.add_plugins((MinimalPlugins, bevy::asset::AssetPlugin::default()))
            .insert_resource(State::new(ScenePhase::Idle))
            .insert_resource(SceneEditorState { open: true, ..default() })
            // MainScene中的旧动态身份不能伪装为仍在运行的场景，正式场景与驻留门共同决定安全性。
            .insert_resource(ActiveDynamicScene { scene_id: Some(target.clone()) })
            .insert_resource(feathrise_scene_core::residency::SceneResidencyActivity { switching: true, ..default() })
            .insert_resource(SceneDeletionTask {
                pending_start: Some(crate::types::SceneDeletionPlan {
                    request: SceneDeletionRequest { folder: format!("scenes/{target}"), scene_id: target, display_name: "待回收空图".into() },
                    safe_active_scene_id: None,
                    mode: SceneDeletionMode::Permanent,
                }),
                // 强制引用票据失效，让正式任务在文件IO前返回；回归绝不接触用户场景。
                references: Some(crate::resources::SceneDeletionReferences { revision: 1, ..default() }),
                ..default()
            })
            .init_resource::<EditorAssetCatalog>()
            .init_resource::<SceneBrowserState>()
            .add_systems(Update, poll_scene_deletion);
        app.update();
        assert!(app.world().resource::<SceneDeletionTask>().pending_start.is_some());
        assert_eq!(app.world().resource::<SceneDeletionTask>().ticket, 0);
        app.world_mut().resource_mut::<feathrise_scene_core::residency::SceneResidencyActivity>().switching = false;
        app.update();
        let deletion = app.world().resource::<SceneDeletionTask>();
        assert!(deletion.pending_start.is_none(), "稳定空工作台必须消费已确认请求，不能要求先打开另一个场景");
        assert_eq!(deletion.ticket, 1);
    }

    static TEMP_ROOT_COUNTER: AtomicU64 = AtomicU64::new(0); // 毫秒时间戳碰撞时仍不共用测试目录。
    const TEST_ROOT_PREFIX: &str = "bevy-learn5-map-delete-test-"; // Drop只回收带该前缀的直接临时子目录。

    /// 管理一个本测试创建的唯一assets根，失败时也不污染仓库。
    struct TestAssetRoot(PathBuf);

    impl TestAssetRoot {
        fn new(label: &str) -> Self {
            let sequence = TEMP_ROOT_COUNTER.fetch_add(1, Ordering::Relaxed); // 同进程并行用例具有不同序号。
            let root = std::env::temp_dir().join(format!(
                "{TEST_ROOT_PREFIX}{}-{label}-{sequence}",
                std::process::id()
            ));
            std::fs::create_dir_all(root.join("scenes")).expect("创建测试场景根"); // 生产事务要求scenes根已存在。
            Self(root)
        }

        fn path(&self) -> &Path {
            &self.0 // 所有测试文件都从这一唯一根解析。
        }
    }

    impl Drop for TestAssetRoot {
        fn drop(&mut self) {
            let temporary_root = std::env::temp_dir(); // 回收前重新验证目标是系统临时根的直接子目录。
            let safe_target = self.0.parent() == Some(temporary_root.as_path())
                && self
                    .0
                    .file_name()
                    .and_then(|name| name.to_str())
                    .is_some_and(|name| name.starts_with(TEST_ROOT_PREFIX));
            if safe_target {
                let _ = std::fs::remove_dir_all(&self.0); // 只回收本用例创建且经前缀和父级双检查的临时树。
            }
        }
    }

    fn entry(id: &str, display_name: &str) -> SceneCatalogEntry {
        let id = feathrise_scene_content::SceneId::parse(id).expect("测试SceneId必须合法");
        SceneCatalogEntry {
            folder: format!("scenes/{id}"),          // 与F12创建器的私有目录形状一致。
            id,                                    // 目录和身份保持一致。
            display_name: display_name.to_owned(), // 确认和结果回显使用中文名称。
            published: true,                       // 删除规则同时覆盖已发布的编辑器图。
            placements_glb: false,
            surface_path: None,                    // 测试不需要加载私有内容资产。
            vegetation_path: None,                 // 测试不需要加载私有内容资产。
            water_path: None,                      // 测试不需要加载私有内容资产。
            characters_path: None,                 // 旧目录保持角色来源缺席。
            boundary_path: None,                   // 测试不需要加载私有内容资产。
        }
    }

    fn write_fixture(
        root: &Path,
        catalog: &SceneCatalogAsset,
        fallback_portals: Vec<ScenePortalRecord>,
    ) {
        for entry in &catalog.scenes {
            std::fs::create_dir_all(root.join(&entry.folder)).expect("创建测试场景目录"); // 真实目录供canonicalize校验。
            let mut manifest = crate::authoring::test_heightfield_draft(std::sync::Arc::new(vec![0; 121])).manifest;
            manifest.id = entry.id.clone();
            atomic_write_json(&root.join(entry.manifest_path()), &manifest).expect("写入测试场景清单供引用保护读取");
        }
        atomic_write_json(&root.join(SCENE_CATALOG_ASSET_PATH), catalog).expect("写入测试目录");
        let fallback = catalog
            .scenes
            .iter()
            .find(|entry| entry.id.as_str() == FALLBACK_SCENE_ID)
            .expect("测试目录必须包含HN-01");
        atomic_write_json(
            &root.join(fallback.portals_path()),
            &ScenePortalsAsset {
                schema_version: SCENE_SCHEMA_VERSION, // 引用扫描只接受当前格式。
                scene_id: fallback.id.clone(),        // 文件所属身份与目录一致。
                portals: fallback_portals,          // 用例决定是否构造入向引用。
            },
        )
        .expect("写入测试传送图");
    }

    #[test]
    fn confirmed_deletion_drains_late_resident_entities_before_touching_the_directory() {
        use feathrise_scene_core::residency::SceneResidencyActivity;
        let root = TestAssetRoot::new("late-residents");
        let source = entry(FALLBACK_SCENE_ID, "保留");
        let copy = entry("SCENE-copy", "1 副本");
        write_fixture(root.path(), &SceneCatalogAsset {
            schema_version: SCENE_SCHEMA_VERSION, scenes: vec![source.clone(), copy.clone()],
        }, vec![]);
        let original = std::fs::read(root.path().join(source.manifest_path())).unwrap();
        // 只替换本次 IO 的根路径，不改并行用例的工程配置，执行正式目录事务。
        static ROOT: std::sync::OnceLock<PathBuf> = std::sync::OnceLock::new();
        ROOT.set(root.path().to_owned()).unwrap();
        let mut io = feathrise_editor_scene_io::SCENE_IO;
        io.delete = |_, request, mode| (feathrise_editor_scene_io::SCENE_IO.delete)(ROOT.get().unwrap(), request, mode);
        let mut app = App::new();
        app.add_plugins((MinimalPlugins, bevy::asset::AssetPlugin {
            file_path: root.path().to_string_lossy().into_owned(), watch_for_changes_override: Some(false), ..default()
        }, bevy::state::app::StatesPlugin))
            .init_state::<ScenePhase>()
            .init_asset::<Image>()
            .insert_resource(io)
            .insert_resource(ActiveDynamicScene { scene_id: Some(copy.id.clone()) })
            .insert_resource(SceneEditorState { open: true, selected_scene_id: Some(source.id.clone()), ..default() })
            .init_resource::<EditorAssetCatalog>()
            .init_resource::<SceneBrowserState>()
            .init_resource::<SceneDeletionTask>()
            .add_systems(Update, poll_scene_deletion);
        feathrise_scene::runtime_test_support::install_scene_residency(&mut app);
        app.world_mut().resource_mut::<SceneResidencyActivity>().enabled = true;
        // 空工作台仍有上次动态 ID，关签后迟到的实体不能靠另一次关闭通知退出。
        let late = app.world_mut().spawn(DespawnOnExit(ScenePhase::Active)).id();
        for _ in 0..512 { app.world_mut().spawn(ChildOf(late)); }
        app.world_mut().resource_mut::<ActiveDynamicScene>().select(source.id.clone());
        app.world_mut().resource_mut::<NextState<ScenePhase>>().set(ScenePhase::Active);
        app.update();
        app.world_mut().resource_mut::<SceneDeletionTask>().pending_start = Some(crate::types::SceneDeletionPlan {
            request: scene_deletion_request(&copy).unwrap(),
            safe_active_scene_id: Some(source.id.clone()), mode: SceneDeletionMode::Permanent,
        });
        app.update();
        assert!(app.world().resource::<SceneEditorState>().status.contains("等待场景资源退出"));
        assert_eq!(app.world().resource::<SceneDeletionTask>().ticket, 0);
        assert!(app.world().get_entity(late).is_ok() && root.path().join(&copy.folder).is_dir());
        let start = std::time::Instant::now();
        while app.world().resource::<SceneDeletionTask>().busy() {
            assert!(start.elapsed().as_secs() < 10, "{}", app.world().resource::<SceneEditorState>().status);
            app.update();
            std::thread::yield_now();
        }
        assert_eq!(app.world().resource::<SceneDeletionTask>().ticket, 1);
        assert!(app.world().get_entity(late).is_err() && !root.path().join(&copy.folder).exists());
        assert!(app.world().resource::<SceneEditorState>().status.contains("已直接删除"));
        let catalog: SceneCatalogAsset = read_json_file(&root.path().join(SCENE_CATALOG_ASSET_PATH)).unwrap();
        assert_eq!(catalog.scenes.len(), 1);
        assert_eq!(catalog.scenes[0].id, source.id);
        assert_eq!(std::fs::read(root.path().join(source.manifest_path())).unwrap(), original);
    }

    #[test]
    fn only_editor_scenes_in_direct_scene_folders_can_form_a_deletion_request() {
        assert!(scene_deletion_request(&entry("HN-01", "开封城郊")).is_err()); // 正式HN场景始终受保护。
        let mut shared = entry("SCENE-shared", "共享目录");
        shared.folder = "scenes/shared/child".to_owned(); // 不授权移动共享目录中的一部分。
        assert!(scene_deletion_request(&shared).is_err());
        shared.folder = "scenes/.trash".to_owned();
        assert!(scene_deletion_request(&shared).is_err());
        let private = entry("SCENE-private", "私有场景");
        assert_eq!(
            scene_deletion_request(&private).unwrap().folder,
            "scenes/SCENE-private"
        ); // 兼容旧的按 ID 命名目录。
    }

    #[test]
    fn deletion_removes_catalog_entry_and_moves_private_folder_to_trash() {
        let root = TestAssetRoot::new("success");
        let fallback = entry("HN-01", "开封城郊");
        let mut target = entry("SCENE-delete", "后来改过的场景名");
        target.folder = "scenes/原始场景名".to_owned();
        let catalog = SceneCatalogAsset {
            schema_version: SCENE_SCHEMA_VERSION,
            scenes: vec![fallback, target.clone()],
        };
        write_fixture(root.path(), &catalog, Vec::new());
        let manifest_path = root.path().join(target.manifest_path());
        let mut manifest_bytes = b"\xef\xbb\xbf".to_vec();
        manifest_bytes.extend(std::fs::read(&manifest_path).unwrap());
        std::fs::write(&manifest_path, &manifest_bytes).unwrap(); // 外部工具写入的 BOM 不能影响目录所有者识别。
        atomic_write_json(
            &root.path().join(SCENE_FOLDER_ASSET_PATH),
            &SceneFolderDocument {
                folders: vec![SceneFolderRecord {
                    id: "FOLDER-1".to_owned(),             // 目标场景所属虚拟文件夹。
                    display_name: "待回收区域".to_owned(), // 文件夹本身在删除场景后继续保留。
                    parent_id: None,                       // 根目录直接子文件夹。
                }],
                scene_folders: std::collections::BTreeMap::from([(
                    target.id.as_str().to_owned(),
                    "FOLDER-1".to_owned(),
                )]), // 删除前显式归类目标场景。
                ..SceneFolderDocument::default()
            },
        )
        .expect("写入测试归类文件");

        let request = scene_deletion_request(&target).unwrap();
        let deleted = move_scene_to_trash_at(root.path(), &request).expect("可恢复删除应成功");
        assert!(!root.path().join(&request.folder).exists()); // 正式私有目录不再可被运行时发现。
        let backup = root.path().join(deleted.trash_folder.as_ref().unwrap());
        assert_eq!(
            std::fs::read(backup.join(manifest_path.file_name().unwrap())).unwrap(),
            manifest_bytes
        ); // 回收保留清单原字节用于恢复。
        let catalog_path = root.path().join(SCENE_CATALOG_ASSET_PATH);
        let catalog_bytes = std::fs::read(&catalog_path).expect("读取删除后目录");
        let updated = decode_scene_catalog(&catalog_path, &catalog_bytes).expect("解析删除后目录");
        assert_eq!(updated.scenes.len(), 1); // 一次事务只移除唯一目标入口。
        assert_eq!(updated.scenes[0].id.as_str(), FALLBACK_SCENE_ID); // 受保护场景完整保留。
        let folder_bytes =
            std::fs::read(root.path().join(SCENE_FOLDER_ASSET_PATH)).expect("读取删除后归类文件");
        let folders: SceneFolderDocument =
            serde_json::from_slice(&folder_bytes).expect("解析删除后归类文件");
        assert!(!folders.scene_folders.contains_key(target.id.as_str())); // 同一事务不留下已回收场景归属。
        assert_eq!(folders.folders.len(), 1); // 场景删除不删除其原虚拟文件夹。
        assert!(deleted.folder_snapshot.is_some()); // 主世界可直接采用联合事务成功快照。
    }


    /// 使用正式的高度清单与命名资料目录，主清单和 SDK 高度文件相互核对身份。
    fn named_clipmap(root: &Path) -> (SceneCatalogEntry, PathBuf) {
        use feathrise_scene_content::{
            SceneManifestAsset, SceneTerrainKind, SparseHeightManifest, SparseHeightSpec,
            sparse_height_manifest_asset_path,
        };
        let mut target = entry("SCENE-clipmap-pair", "双目录");
        target.folder = "scenes/双目录".into();
        let catalog = SceneCatalogAsset {
            schema_version: SCENE_SCHEMA_VERSION,
            scenes: vec![entry(FALLBACK_SCENE_ID, "保留场景"), target.clone()],
        };
        write_fixture(root, &catalog, Vec::new());
        let manifest_path = root.join(target.manifest_path());
        let mut manifest: SceneManifestAsset = read_json_file(&manifest_path).unwrap();
        let height = sparse_height_manifest_asset_path(&target.id);
        manifest.terrains = None;
        manifest.terrain.kind = SceneTerrainKind::SparseClipmap;
        manifest.terrain.height_path = Some(height.clone());
        manifest.terrain.glb_path.clear();
        manifest.asset_roots.push(format!("scenes/{}", target.id));
        atomic_write_json(&manifest_path, &manifest).unwrap();
        let spec = SparseHeightSpec::new([-4.0; 2], [4.0; 2], 1.0, -8.0, 16.0).unwrap();
        let height = root.join(height);
        std::fs::create_dir_all(height.parent().unwrap()).unwrap();
        atomic_write_json(&height, &SparseHeightManifest::empty(target.id.clone(), spec).unwrap()).unwrap();
        (target, height)
    }

    #[test]
    fn renamed_scene_rejects_stale_deletion_confirmation() {
        let root = TestAssetRoot::new("renamed");
        let (target, height) = named_clipmap(root.path());
        let mut stale = scene_deletion_request(&target).unwrap();
        stale.display_name = "确认时的旧名称".into();
        let error = delete_scene_at(root.path(), &stale, SceneDeletionMode::Permanent).unwrap_err();
        assert!(error.contains("确认后发生变化"));
        assert!(height.is_file() && root.path().join(target.manifest_path()).is_file());
    }

    #[test]
    fn named_clipmap_recycles_both_private_roots_or_removes_them_together() {
        for mode in [SceneDeletionMode::Recycle, SceneDeletionMode::Permanent] {
            let root = TestAssetRoot::new("clipmap-pair");
            let (target, height) = named_clipmap(root.path());
            let sdk = root.path().join(format!("scenes/{}", target.id));
            let original = [root.path().join(target.manifest_path()), height].map(|path| {
                let bytes = std::fs::read(&path).unwrap();
                (path.strip_prefix(root.path().join("scenes")).unwrap().to_owned(), bytes)
            });
            let result = delete_scene_at(root.path(), &scene_deletion_request(&target).unwrap(), mode).unwrap();
            assert_eq!(result.source_folders, [target.folder.clone(), format!("scenes/{}", target.id)]);
            assert!(!sdk.exists() && !root.path().join(&target.folder).exists());
            assert!(result.cleanup_warning.is_none());
            assert_eq!(result.permanently_deleted, mode == SceneDeletionMode::Permanent);
            let entries = std::fs::read_dir(root.path().join("scenes/.trash")).unwrap().count();
            if mode == SceneDeletionMode::Recycle {
                assert_eq!(entries, 1);
                let item = root.path().join(result.trash_folder.unwrap());
                for (relative, bytes) in original {
                    assert_eq!(std::fs::read(item.join(relative)).unwrap(), bytes);
                }
            } else {
                assert!(result.trash_folder.is_none());
                assert_eq!(entries, 0);
            }
        }
    }

    #[test]
    fn named_clipmap_rejects_an_unproven_or_shared_sdk_root_before_publication() {
        use feathrise_scene_content::SparseHeightManifest;
        for shared in [false, true] {
            let root = TestAssetRoot::new("clipmap-unowned");
            let (target, height) = named_clipmap(root.path());
            let catalog = root.path().join(SCENE_CATALOG_ASSET_PATH);
            if shared {
                // 另一个场景恰好占用同 ID 路径。即使高度清单有效也不能回收。
                let mut other = entry(FALLBACK_SCENE_ID, "独立归属");
                other.folder = format!("scenes/{}", target.id);
                let scene = root.path().join(target.manifest_path());
                let before = std::fs::read(&scene).unwrap();
                write_fixture(root.path(), &SceneCatalogAsset {
                    schema_version: SCENE_SCHEMA_VERSION,
                    scenes: vec![other, target.clone()],
                }, vec![]);
                std::fs::write(scene, before).unwrap();
            } else {
                let mut source: SparseHeightManifest = read_json_file(&height).unwrap();
                source.scene_id = feathrise_scene_content::SceneId::parse("SCENE-wrong-owner").unwrap();
                atomic_write_json(&height, &source).unwrap();
            }
            let originals = [catalog, root.path().join(target.manifest_path()), height].map(|path| {
                let bytes = std::fs::read(&path).unwrap();
                (path, bytes)
            });
            let request = scene_deletion_request(&target).unwrap();
            let error = delete_scene_at(root.path(), &request, SceneDeletionMode::Permanent).unwrap_err();
            assert!(error.contains(if shared { "独立归属冲突" } else { "高度清单场景 ID" }), "{error}");
            for (path, bytes) in originals {
                assert_eq!(std::fs::read(path).unwrap(), bytes);
            }
            assert!(!root.path().join("scenes/.trash").exists());
        }
    }

    #[test]
    fn permanent_deletion_removes_only_the_confirmed_scene_and_preserves_old_trash() {
        let root = TestAssetRoot::new("permanent-delete");
        let target = entry("SCENE-permanent", "直接删除场景");
        let catalog = SceneCatalogAsset {
            schema_version: SCENE_SCHEMA_VERSION,
            scenes: vec![entry(FALLBACK_SCENE_ID, "保留场景"), target.clone()],
        };
        write_fixture(root.path(), &catalog, vec![]);
        let old_trash = root.path().join("scenes/.trash/old-backup");
        std::fs::create_dir_all(&old_trash).unwrap();
        std::fs::write(old_trash.join("keep.txt"), "旧回收文件").unwrap();
        let deleted = delete_scene_at(root.path(), &scene_deletion_request(&target).unwrap(), SceneDeletionMode::Permanent).unwrap();
        assert!(deleted.permanently_deleted);
        assert!(deleted.cleanup_warning.is_none());
        assert!(deleted.trash_folder.is_none());
        assert!(!root.path().join(&target.folder).exists());
        assert_eq!(std::fs::read_dir(root.path().join("scenes/.trash")).unwrap().count(), 1);
        assert_eq!(std::fs::read_to_string(old_trash.join("keep.txt")).unwrap(), "旧回收文件");
        assert!(root.path().join("scenes/HN-01").is_dir());
        let path = root.path().join(SCENE_CATALOG_ASSET_PATH);
        let after = decode_scene_catalog(&path, &std::fs::read(&path).unwrap()).unwrap();
        assert_eq!(after.scenes.len(), 1);
        assert_eq!(after.scenes[0].id.as_str(), FALLBACK_SCENE_ID);
    }

    #[test]
    fn partial_permanent_cleanup_reports_residue_without_republishing_a_broken_scene() {
        let root = TestAssetRoot::new("partial-permanent-delete");
        let target = entry("SCENE-partial", "部分清理失败");
        write_fixture(root.path(), &SceneCatalogAsset {
            schema_version: SCENE_SCHEMA_VERSION, scenes: vec![entry(FALLBACK_SCENE_ID, "保留场景"), target.clone()],
        }, vec![]);
        let request = scene_deletion_request(&target).unwrap();
        std::fs::write(root.path().join(&target.folder).join("removed.txt"), "将被删除").unwrap();
        std::fs::write(root.path().join(&target.folder).join("locked.txt"), "保留残余").unwrap();
        let deleted = delete_scene_with_cleanup(root.path(), &request, SceneDeletionMode::Permanent, |path| {
            std::fs::remove_file(path.join("removed.txt"))?;
            Err(std::io::Error::new(std::io::ErrorKind::PermissionDenied, "模拟文件被占用"))
        }).unwrap();
        assert!(!deleted.permanently_deleted);
        assert!(deleted.trash_folder.is_none(), "半删文件不能承诺可恢复");
        let warning = deleted.cleanup_warning.unwrap();
        assert!(warning.contains("模拟文件被占用") && warning.contains("残余文件位置"));
        let residue = std::fs::read_dir(root.path().join("scenes/.trash")).unwrap().next().unwrap().unwrap().path();
        assert!(residue.join("locked.txt").is_file());
        assert!(!residue.join("removed.txt").exists());
        assert!(!root.path().join(&target.folder).exists());
        let path = root.path().join(SCENE_CATALOG_ASSET_PATH);
        let after = decode_scene_catalog(&path, &std::fs::read(&path).unwrap()).unwrap();
        assert_eq!(after.scenes.len(), 1);
        assert_eq!(after.scenes[0].id.as_str(), FALLBACK_SCENE_ID);
    }

    #[test]
    fn recycle_never_calls_permanent_cleanup_and_keeps_exact_file_contents() {
        let root = TestAssetRoot::new("recycle-keeps-bytes");
        let target = entry("SCENE-recycle", "回收场景");
        write_fixture(root.path(), &SceneCatalogAsset {
            schema_version: SCENE_SCHEMA_VERSION, scenes: vec![entry(FALLBACK_SCENE_ID, "保留场景"), target.clone()],
        }, vec![]);
        let payload = [0, 255, 13, 10, 128];
        std::fs::write(root.path().join(&target.folder).join("author.bin"), payload).unwrap();
        let deleted = delete_scene_with_cleanup(root.path(), &scene_deletion_request(&target).unwrap(),
            SceneDeletionMode::Recycle, |_| panic!("回收不得调用永久清理")).unwrap();
        assert!(!deleted.permanently_deleted && deleted.cleanup_warning.is_none());
        assert_eq!(std::fs::read(root.path().join(deleted.trash_folder.unwrap()).join("author.bin")).unwrap(), payload);
    }

    #[test]
    fn large_catalog_checks_incoming_portals_before_deletion() {
        let root = TestAssetRoot::new("incoming-reference");
        let fallback = entry("HN-01", "开封城郊");
        let target = entry("SCENE-linked", "被引用场景");
        let mut catalog = SceneCatalogAsset {
            schema_version: SCENE_SCHEMA_VERSION,
            scenes: vec![fallback.clone(), target.clone()],
        };
        let portal = ScenePortalRecord {
            terrain_binding: None,
            arrival_terrain_binding: None,
            id: "to-linked".to_owned(),
            label: "通往被引用场景".to_owned(),
            label_customized: true, // 删除引用测试保留显式作者名称，不参与自动默认名迁移。
            position: [0.0, 0.0, 0.0],
            arrival: [1.0, 0.0, 0.0],
            target: ScenePortalTarget::portal(target.id.clone(), "arrival"), // 外部场景仍指向待删除SceneId的具体到达点。
            color_srgba: [1.0, 1.0, 1.0, 1.0],
            arrow_degrees: 0.0,
        };
        write_fixture(root.path(), &catalog, vec![portal]);
        // 模拟已手动删除的私有目录，让真实引用排在原来的 4096 项限制之后。
        drop(catalog.scenes.splice(0..0, (0..4096).map(|index| {
            entry(&format!("SCENE-stale-{index}"), "已手动删除的场景")
        })));
        let catalog_path = root.path().join(SCENE_CATALOG_ASSET_PATH);
        atomic_write_json(&catalog_path, &catalog).unwrap();
        let original_catalog = std::fs::read(&catalog_path).expect("读取原目录快照");

        let request = scene_deletion_request(&target).unwrap();
        for mode in [SceneDeletionMode::Recycle, SceneDeletionMode::Permanent] {
            let error = delete_scene_at(root.path(), &request, mode).expect_err("两种删除方式都必须拦截外部引用");
            assert!(error.contains("通往被引用场景"), "{error}"); // 两种方式都必须扫描到真实引用。
        }
        assert!(root.path().join(&request.folder).is_dir()); // 校验失败时私有文件夹绝不移动。
        assert_eq!(
            std::fs::read(&catalog_path).expect("重读目录"),
            original_catalog
        ); // 校验失败时目录字节也不发生变化。
        assert!(!root.path().join("scenes/.trash").exists()); // 引用门在创建回收区之前就终止事务。

        let portals_path = root.path().join(fallback.portals_path());
        let mut portals: ScenePortalsAsset = read_json_file(&portals_path).unwrap();
        portals.portals.clear();
        atomic_write_json(&portals_path, &portals).unwrap();
        let deleted = move_scene_to_trash_at(root.path(), &request).unwrap();
        assert!(root.path().join(deleted.trash_folder.unwrap()).is_dir());
        assert!(!root.path().join(&request.folder).exists());
    }

    #[test]
    fn missing_other_private_folder_does_not_block_deletion_or_later_cleanup() {
        let root = TestAssetRoot::new("missing-other-private-folder"); // 模拟catalog里残留已手动删掉的另一个场景。
        let fallback = entry("HN-01", "开封城郊"); // 受保护场景的有效传送图仍必须接受扫描。
        let mut stale = entry("SCENE-stale", "残留场景");
        stale.folder = "scenes/残留场景".to_owned(); // 名称目录缺失也不阻止其他场景的引用检查。
        let target = entry("SCENE-delete", "待回收场景"); // 另一张仍有完整私有目录的场景应能回收。
        let catalog = SceneCatalogAsset {
            schema_version: SCENE_SCHEMA_VERSION, // 与正式目录使用同一版本。
            scenes: vec![stale.clone(), fallback, target.clone()], // 缺失项排在有效传送图前，不能提前终止扫描。
        };
        write_fixture(root.path(), &catalog, Vec::new()); // 只为受保护场景写入真实传送图。
        std::fs::remove_dir_all(root.path().join(&stale.folder))
            .expect("模拟手动删除另一个场景的私有目录"); // 目录整体消失而非仅删除传送文件。

        let request = scene_deletion_request(&target).expect("完整私有场景允许回收"); // 不因其他残留项拒绝操作。
        let deleted = move_scene_to_trash_at(root.path(), &request).expect("有效场景应可回收"); // 有效传送图仍被扫描。
        assert!(root.path().join(deleted.trash_folder.unwrap()).is_dir()); // 存在的目标仍须实际移入回收区。
        let catalog_path = root.path().join(SCENE_CATALOG_ASSET_PATH); // 检查第一轮只删除选中目标。
        let after_first = std::fs::read(&catalog_path).expect("读取首次删除后的目录"); // 回收成功后目录仍可解析。
        let after_first =
            decode_scene_catalog(&catalog_path, &after_first).expect("解析首次删除后的目录"); // 保留残留场景供用户单独清理。
        assert_eq!(after_first.scenes.len(), 2); // 不顺手删除另一条catalog记录。
        assert!(after_first.scenes.iter().any(|entry| entry.id == stale.id)); // 残留项继续可在编辑器内选中。

        let stale_request = scene_deletion_request(&stale).expect("残留场景仍可形成受限请求"); // 第二轮清理自身。
        let cleaned = move_scene_to_trash_at(root.path(), &stale_request).expect("残留场景应可清理"); // 不创建虚假的备份。
        assert!(cleaned.trash_folder.is_none()); // 缺失目录只清理记录，不能宣称可恢复。
        let after_second = std::fs::read(&catalog_path).expect("读取清理后的目录"); // 两轮事务均保持目录有效。
        let after_second =
            decode_scene_catalog(&catalog_path, &after_second).expect("解析清理后的目录"); // 唯一受保护场景保留。
        assert_eq!(after_second.scenes.len(), 1); // 两张MAP场景均由作者分别确认删除。
        assert_eq!(after_second.scenes[0].id.as_str(), FALLBACK_SCENE_ID); // HN-01未被改动。
    }

    #[test]
    fn missing_portal_file_in_existing_other_folder_still_blocks_deletion() {
        let root = TestAssetRoot::new("missing-other-portal-file"); // 目录存在但传送文件缺失，不属于手动删目录例外。
        let fallback = entry("HN-01", "开封城郊"); // 保留一份完整的受保护场景。
        let other = entry("SCENE-incomplete", "传送图缺失"); // 私有目录仍存在，无法证明没有入向引用。
        let target = entry("SCENE-delete", "待回收场景"); // 失败时不得移动其目录。
        let catalog = SceneCatalogAsset {
            schema_version: SCENE_SCHEMA_VERSION, // 与正式目录保持一致。
            scenes: vec![fallback, other.clone(), target.clone()], // 待扫描场景缺失单份传送图。
        };
        write_fixture(root.path(), &catalog, Vec::new()); // fixture只写入HN-01传送图。
        let catalog_path = root.path().join(SCENE_CATALOG_ASSET_PATH); // 记录失败前目录原文。
        let original = std::fs::read(&catalog_path).expect("读取原目录"); // 失败必须保持字节不变。

        let request = scene_deletion_request(&target).expect("有效删除请求"); // 让后台保护检查决定是否执行。
        let error = move_scene_to_trash_at(root.path(), &request).expect_err("缺文件仍必须拦截"); // 不静默跳过可能含引用的场景。
        assert!(error.contains("SCENE-incomplete传送图")); // 明确指出需修复的场景与文件。
        assert!(root.path().join(&other.folder).is_dir()); // 目录本身存在，不能当作已手动删除。
        assert!(root.path().join(&target.folder).is_dir()); // 未触碰目标私有目录。
        assert_eq!(std::fs::read(&catalog_path).expect("重读目录"), original); // 未发布任何更改。
        assert!(!root.path().join("scenes/.trash").exists()); // 失败前不创建回收区。
    }

    #[test]
    fn missing_protected_scene_folder_still_blocks_deletion() {
        let root = TestAssetRoot::new("missing-protected-folder"); // 受保护场景不能通过私有场景例外跳过。
        let fallback = entry("HN-01", "开封城郊"); // 保留有效传送图。
        let protected = entry("HN-02", "黄河故道"); // 即使目录缺失也不能忽略正式场景来源。
        let target = entry("SCENE-delete", "待回收场景"); // 选中目标应保持原状。
        let catalog = SceneCatalogAsset {
            schema_version: SCENE_SCHEMA_VERSION, // 与正式目录版本一致。
            scenes: vec![fallback, protected.clone(), target.clone()], // 正式场景排在目标前。
        };
        write_fixture(root.path(), &catalog, Vec::new()); // 建立fixture后只移除受保护场景目录。
        std::fs::remove_dir_all(root.path().join(&protected.folder)).expect("模拟缺失正式场景目录"); // 不应被误判为可跳过的MAP私有目录。

        let request = scene_deletion_request(&target).expect("有效删除请求"); // 由入向检查拒绝不完整正式场景。
        let error = move_scene_to_trash_at(root.path(), &request).expect_err("正式场景缺失必须拦截"); // 没有权限豁免。
        assert!(error.contains("HN-02传送图")); // 维持原有缺失文件诊断。
        assert!(root.path().join(&target.folder).is_dir()); // 未移动或删除目标。
        assert!(!root.path().join("scenes/.trash").exists()); // 失败不创建空备份。
    }

    #[test]
    fn missing_private_folder_cleans_only_stale_catalog_and_assignment() {
        let root = TestAssetRoot::new("missing-private-folder"); // 独立临时根模拟作者手动删除了场景文件夹。
        let fallback = entry("HN-01", "开封城郊"); // 其他场景必须完整保留。
        let target = entry("SCENE-missing", "已手动删除文件的场景"); // 目录入口仍引用不存在的私有文件夹。
        let catalog = SceneCatalogAsset {
            schema_version: SCENE_SCHEMA_VERSION,   // 复用正式场景目录版本。
            scenes: vec![fallback, target.clone()], // 目标仍出现在F12场景列表。
        };
        write_fixture(root.path(), &catalog, Vec::new()); // 先生成有效目录与传送图。
        std::fs::remove_dir_all(root.path().join(&target.folder))
            .expect("模拟作者手动删除目标目录"); // 只删除本测试刚创建的私有目录。
        atomic_write_json(
            &root.path().join(SCENE_FOLDER_ASSET_PATH),
            &SceneFolderDocument {
                scene_folders: std::collections::BTreeMap::from([(
                    target.id.as_str().to_owned(), // 冻结目标身份以验证归类键清理。
                    "FOLDER-1".to_owned(),         // 模拟作者此前把场景归入虚拟文件夹。
                )]),
                folders: vec![SceneFolderRecord {
                    id: "FOLDER-1".to_owned(),             // 文件夹本身不会随场景记录删除。
                    display_name: "保留文件夹".to_owned(), // 清理后作者仍可使用此分类。
                    parent_id: None,                       // 根级虚拟文件夹。
                }],
                ..SceneFolderDocument::default() // 其他编辑器归类字段保持默认。
            },
        )
        .expect("写入测试归类文件"); // 与真实清理路径共用归类事务。

        let request = scene_deletion_request(&target).expect("精确私有目录可形成删除请求"); // 缺失目录不绕过身份保护。
        let deleted =
            move_scene_to_trash_at(root.path(), &request).expect("手动删除后的残留记录应可清理"); // 执行完整引用检查和目录事务。
        assert!(deleted.trash_folder.is_none()); // 无原始文件时不得声称产生了可恢复备份。
        assert!(!root.path().join("scenes/.trash").exists()); // 不为不存在的私有目录创建空回收区。
        let catalog_path = root.path().join(SCENE_CATALOG_ASSET_PATH); // 读取本次事务更新的唯一目录。
        let catalog_bytes = std::fs::read(&catalog_path).expect("读取清理后的场景目录"); // 原子写入已发布。
        let remaining =
            decode_scene_catalog(&catalog_path, &catalog_bytes).expect("解析清理后的场景目录"); // JSON格式和版本仍有效。
        assert_eq!(remaining.scenes.len(), 1); // 只移除一条已失效场景入口。
        assert_eq!(remaining.scenes[0].id.as_str(), FALLBACK_SCENE_ID); // 其他场景保持可用。
        let folder_bytes =
            std::fs::read(root.path().join(SCENE_FOLDER_ASSET_PATH)).expect("读取清理后的归类文件"); // 同事务的第二份元数据。
        let folders: SceneFolderDocument =
            serde_json::from_slice(&folder_bytes).expect("解析清理后的归类文件"); // 归类结构仍完整。
        assert!(!folders.scene_folders.contains_key(target.id.as_str())); // 不留下引用失效场景的归类键。
        assert_eq!(folders.folders.len(), 1); // 虚拟文件夹自身仍然保留。
    }
}
