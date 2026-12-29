//! 输入阶段只冻结目标；目录插件持有批量去重、编码和单项磁盘写入的后台执行过程。
use std::collections::BTreeSet;
use bevy::{prelude::*, tasks::{IoTaskPool, AsyncComputeTaskPool}};
use feathrise_editor_scene_files::transaction::write_snapshot_if_unchanged;
use feathrise_editor_scene_model::browser::{
    folders::{batch_target_allowed, decode_folder_document, encode_folder_document},
    resources::{SceneFolderPersistence, SceneFolderWriteTask},
    types::{SceneBrowserDropTarget, SceneBrowserEntry, SceneBrowserItem, SceneFolderBatchPhase,
        SceneFolderDocument, SceneFolderFileSnapshot},
};

pub fn start(mut persistence: ResMut<SceneFolderPersistence>) {
    if matches!(persistence.task, Some(SceneFolderWriteTask::Queued { .. })) {
        let Some(SceneFolderWriteTask::Queued { ticket, revision, root, expected, snapshot }) = persistence.task.take()
            else { return; };
        persistence.task = Some(SceneFolderWriteTask::Running(IoTaskPool::get().spawn(async move {
            (ticket, revision, write_snapshot_if_unchanged(&root, expected, snapshot))
        })));
        return;
    }
    let Some(batch) = persistence.batch.as_ref() else { return; };
    let SceneFolderBatchPhase::Queued { entries, selected } = &batch.phase else { return; };
    let entries = entries.clone();
    let selected = selected.clone();
    let destination = batch.target.clone();
    let bytes = batch.expected_bytes.clone();
    let task = AsyncComputeTaskPool::get().spawn(async move {
        let document = bytes.as_deref().map(|bytes| decode_folder_document(bytes))
            .transpose()?.unwrap_or_default();
        prepare_batch(document, &entries, &selected, &destination)
    });
    persistence.batch.as_mut().expect("已冻结本次批量整理").phase = SceneFolderBatchPhase::Preparing(task);
}

/// 在完整深度优先树上去掉已选父目录覆盖的后代，再一次修改并验收整份文档。
pub fn prepare_batch(
    mut document: SceneFolderDocument,
    entries: &[SceneBrowserEntry],
    selected: &BTreeSet<SceneBrowserItem>,
    target: &SceneBrowserDropTarget,
) -> Result<Option<SceneFolderFileSnapshot>, String> {
    if selected.is_empty() || selected.contains(&SceneBrowserItem::Root) {
        return Err("请先选择可移动的场景或文件夹".into());
    }
    batch_target_allowed(&document, selected, target)?;
    let parent = match target {
        SceneBrowserDropTarget::Folder(id) => Some(id.as_str()),
        SceneBrowserDropTarget::Root => None,
    };
    let mut covered_depth = None;
    let mut found = BTreeSet::new();
    let mut roots = Vec::new();
    for entry in entries {
        if covered_depth.is_some_and(|depth| entry.depth <= depth) {
            covered_depth = None;
        }
        if !selected.contains(&entry.item) {
            continue;
        }
        found.insert(entry.item.clone());
        if covered_depth.is_none() {
            roots.push(&entry.item);
            if matches!(entry.item, SceneBrowserItem::Folder(_)) {
                covered_depth = Some(entry.depth);
            }
        }
    }
    if found.len() != selected.len() {
        return Err("部分所选场景或文件夹已不在当前目录中，请重新选择".into());
    }
    let mut changed = false;
    for item in roots {
        match item {
            SceneBrowserItem::Folder(id) => {
                let folder = document
                    .folders
                    .iter_mut()
                    .find(|folder| &folder.id == id)
                    .ok_or("待移动的文件夹已不存在")?;
                if folder.parent_id.as_deref() != parent {
                    folder.parent_id = parent.map(str::to_owned);
                    changed = true;
                }
            }
            SceneBrowserItem::Scene(id) => {
                if document.scene_folders.get(id.as_str()).map(String::as_str) != parent {
                    if let Some(parent) = parent {
                        document
                            .scene_folders
                            .insert(id.as_str().to_owned(), parent.to_owned());
                    } else {
                        document.scene_folders.remove(id.as_str());
                    }
                    changed = true;
                }
            }
            SceneBrowserItem::Root => unreachable!(),
        }
    }
    if !changed {
        return Ok(None);
    }
    // 统一最终校验能发现来自不同父级的同名目录，任何失败都不会发布部分修改。
    let source_bytes = encode_folder_document(&document)?;
    Ok(Some(SceneFolderFileSnapshot {
        document,
        source_bytes,
    }))
}
