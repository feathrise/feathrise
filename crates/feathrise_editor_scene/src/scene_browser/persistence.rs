//! 把场景文件夹事务的选择、回滚和错误结果应用到当前工作台。
use std::collections::BTreeSet;
use bevy::{prelude::*, tasks::futures::check_ready};
use crate::{authoring::workspace_asset_root, constants::SCENE_FOLDER_ASSET_PATH,
    resources::{SceneBrowserState, SceneEditorState, SceneFolderPersistence},
    types::{SceneBrowserItem, SceneFolderDocument, SceneFolderWriteFailure}};
use feathrise_editor_scene_model::browser::{DirectoryLoadFailure, folders::encode_folder_document,
    resources::SceneFolderWriteTask, types::SceneFolderFileSnapshot};

pub(crate) fn apply_scene_folder_feedback(mut feedback: MessageReader<DirectoryLoadFailure>, mut editor: ResMut<SceneEditorState>) {
    if let Some(message) = feedback.read().last() && editor.open {
        editor.status.clone_from(&message.0);
    }
}

/// 乐观采用一份结构修改并启动唯一原子保存任务。
pub(crate) fn begin_scene_folder_save(
    browser: &mut SceneBrowserState,          // 当前有效树、选择与展开状态。
    persistence: &mut SceneFolderPersistence, // single-flight任务和回滚快照。
    editor: &mut SceneEditorState,            // 场景按钮目标与状态回显。
    next_document: SceneFolderDocument,       // 调用方已应用单次语义修改的完整目标。
    next_selected_item: Option<SceneBrowserItem>, // 操作后的高亮项。
    next_expanded_folder_ids: Option<BTreeSet<String>>, // 需要同步展开父链或移除失效目录时提供完整会话集合。
) -> Result<(), String> {
    if persistence.busy() {
        return Err("场景归类正在保存，请等待本次写入完成".to_owned()); // 禁止第二个结构修改覆盖回滚槽。
    }
    if let Some(reason) = browser.write_blocked.as_deref() {
        return Err(format!("场景归类暂不可写：{reason}")); // 损坏或未加载原件不能被覆盖。
    }
    // 乐观采用前只编码一次，后台写入与本次校验完全相同的字节。
    let source_bytes = encode_folder_document(&next_document)?;
    persistence.ticket = persistence.ticket.wrapping_add(1); // 为不可取消任务生成新身份。
    persistence.rollback_document = Some(browser.document.clone()); // 保存失败恢复完整旧树。
    persistence.rollback_selected_item = Some(browser.selected_item.clone()); // 恢复旧高亮。
    persistence.rollback_expanded_folder_ids = Some(browser.expanded_folder_ids.clone()); // 恢复操作前展开分支。
    persistence.rollback_source_bytes = Some(browser.source_bytes.clone()); // 恢复并发基线。
    persistence.rollback_scene_selection_id = Some(editor.scene_list_selection_id.clone()); // 恢复场景按钮目标。
    let expected_bytes = browser.source_bytes.clone(); // 后台冻结操作前精确磁盘字节。
    browser.document = next_document.clone(); // 先乐观更新内存，让左栏立即响应。
    browser.select_only(next_selected_item); // 单项创建/重命名/删除原子切换焦点，不能继承旧整组选集。
    if let Some(expanded_folder_ids) = next_expanded_folder_ids
        && browser.expanded_folder_ids != expanded_folder_ids
    {
        browser.expanded_folder_ids = expanded_folder_ids; // 创建和删除目录同步更新会话树可见性。
        browser.expansion_revision = browser.expansion_revision.wrapping_add(1); // 后台投影拒收旧展开集合。
    }
    browser.document_revision = browser.document_revision.wrapping_add(1); // 新索引拒收旧任务。
    let document_revision = browser.document_revision; // 后台结果必须与这次乐观文档修订同时匹配。
    editor.scene_list_selection_id = match browser.selected_item.as_ref() {
        Some(SceneBrowserItem::Scene(scene_id)) => Some(scene_id.clone()), // 场景高亮继续兼容既有进入/删除链。
        _ => None,                                                 // 文件夹选择不能误删旧场景。
    };
    editor.status = "正在保存场景归类…".to_owned(); // 明确single-flight期间的短暂限制。
    persistence.task = Some(SceneFolderWriteTask::Queued {
        ticket: persistence.ticket,
        revision: document_revision,
        root: workspace_asset_root(),
        expected: expected_bytes,
        snapshot: SceneFolderFileSnapshot { document: next_document, source_bytes },
    });
    Ok(())
}

/// 非阻塞采用归类保存结果；失败恢复操作前目录树、选择和场景归属。
pub(crate) fn poll_scene_folder_save(
    mut persistence: ResMut<SceneFolderPersistence>, // 唯一在途任务和回滚槽。
    mut browser: ResMut<SceneBrowserState>,          // 成功更新基线，失败完整恢复。
    mut editor: ResMut<SceneEditorState>,            // 恢复场景选择并回显结果。
    asset_server: Res<AssetServer>,                // 成功或并发失败后显式请求重新加载。
) {
    let Some(SceneFolderWriteTask::Running(task)) = persistence.task.as_mut() else {
        return; // 稳定帧没有轮询成本之外的工作。
    };
    let Some((ticket, document_revision, result)) = check_ready(task) else {
        return; // Update只探测，不阻塞等待IO线程。
    };
    persistence.task = None; // 先释放single-flight槽，随后统一清理回滚字段。
    if ticket != persistence.ticket || document_revision != browser.document_revision {
        browser.write_blocked = Some("场景归类状态在保存期间发生换代，正在重新加载".to_owned()); // 身份不符时不猜测采用或回滚哪份树。
        browser.last_error = browser.write_blocked.clone(); // 保留可见诊断直到完整有效资产重新采用。
        editor.status = "场景归类保存结果已过期，正在重新加载磁盘文件".to_owned();
        asset_server.reload(SCENE_FOLDER_ASSET_PATH); // 磁盘任务可能已经成功，统一以真实文件重新收口。
        persistence.rollback_document = None;
        persistence.rollback_selected_item = None;
        persistence.rollback_expanded_folder_ids = None;
        persistence.rollback_source_bytes = None;
        persistence.rollback_scene_selection_id = None;
        return; // 迟到任务绝不覆盖较新的主世界状态。
    }
    match result {
        Ok(snapshot) => {
            browser.document = snapshot.document; // 与磁盘成功值保持完全一致。
            browser.source_bytes = Some(snapshot.source_bytes); // 建立下一次精确并发基线。
            browser.initial_load_resolved = true; // 成功写入已经建立明确磁盘基线。
            browser.write_blocked = None; // 正常写入保持结构入口开放。
            browser.last_error = None; // 清除旧瞬时IO诊断。
            editor.status = "场景归类已保存".to_owned(); // 归类不改变场景dirty或撤销栈。
            asset_server.reload(SCENE_FOLDER_ASSET_PATH); // 不依赖Windows文件监听合并时序。
        }
        Err(error) => {
            if let Some(document) = persistence.rollback_document.take() {
                browser.document = document; // 恢复操作前完整目录树和场景归属。
            }
            if let Some(selected_item) = persistence.rollback_selected_item.take() {
                browser.select_only(selected_item); // 恢复旧行选择。
            }
            if let Some(expanded_folder_ids) = persistence.rollback_expanded_folder_ids.take() {
                browser.expanded_folder_ids = expanded_folder_ids; // 恢复操作前全部展开分支。
                browser.expansion_revision = browser.expansion_revision.wrapping_add(1); // 作废失败操作产生的投影。
            }
            if let Some(source_bytes) = persistence.rollback_source_bytes.take() {
                browser.source_bytes = source_bytes; // 恢复旧并发基线。
            }
            if let Some(scene_id) = persistence.rollback_scene_selection_id.take() {
                editor.scene_list_selection_id = scene_id; // 恢复旧场景按钮目标。
            }
            browser.document_revision = browser.document_revision.wrapping_add(1); // 作废乐观索引结果并重建回滚值。
            let message = match error {
                SceneFolderWriteFailure::ConcurrentChange(_message) => {
                    browser.write_blocked =
                        Some("检测到场景归类文件被外部修改，正在重新加载".to_owned()); // 重载成功前禁止再写。
                    asset_server.reload(SCENE_FOLDER_ASSET_PATH); // 尽快取得外部最新有效文档。
                    "场景归类保存已取消：文件被外部修改".to_owned()
                }
                SceneFolderWriteFailure::Io(message) => {
                    browser.write_blocked = None; // 普通瞬时IO错误允许作者原样重试。
                    format!("场景归类保存失败：{message}")
                }
            };
            browser.last_error = Some(message.clone()); // 状态栏之外保留结构域诊断。
            editor.status = message; // 作者立即看到回滚原因。
        }
    }
    persistence.rollback_document = None; // 成功与失败都清空旧快照。
    persistence.rollback_selected_item = None; // 不允许下一任务误用旧选择。
    persistence.rollback_expanded_folder_ids = None; // 不允许下一任务误用旧展开集合。
    persistence.rollback_source_bytes = None; // 不允许下一任务误用旧基线。
    persistence.rollback_scene_selection_id = None; // 不允许下一任务误用旧场景目标。
}
