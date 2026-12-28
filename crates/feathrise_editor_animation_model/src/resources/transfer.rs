//! 独立 GLB 结构事务。单文档批处理与跨标签复制共用目标身份、后台复核和取消许可。

use super::*;
use crate::{
    host::{AnimationHost, AnimationProjectIdentity},
    media::{AssetPreviewState, AssetPreviewWorkspace},
};
use bevy::tasks::IoTaskPool;
use std::sync::atomic::{AtomicBool, Ordering};

pub struct TransferFile {
    pub tab: u64,
    pub path: PathBuf,
    pub version: AnimationDocumentVersion,
    /// 由宿主按原资产规则校验范围，避免模型层依赖场景模块。仅在 IO 池中调用。
    pub check_source: Option<fn(&Path, &str) -> Result<PathBuf, String>>,
}

impl TransferFile {
    pub fn capture(tab: u64, path: &Path, session: &Session) -> Self {
        Self { tab, path: path.to_owned(), version: AnimationDocumentVersion::capture(session), check_source: None }
    }

    fn current(&self, state: &AnimationEditorState, host: &AnimationHost, media: &AssetPreviewWorkspace) -> bool {
        media.tabs().any(|tab| tab.id == self.tab && host.asset_root.join(&tab.path) == self.path)
            && !host.reserves_file(&self.path) && state.can_freeze_transfer(&self.path)
            && state.sessions.get(&self.path).is_some_and(|session| self.version.matches(session))
    }

    fn check_disk(&self) -> Result<(), String> {
        let snapshot = self.version.document.upgrade().ok_or("原 GLB 草稿已关闭")?;
        if !snapshot.disk_unchanged(&self.path)? {
            return Err(format!("「{}」或关联资源已在外部修改，请重新加载", self.path.display()));
        }
        Ok(())
    }
}

pub struct TransferWork {
    pub project: AnimationProjectIdentity,
    pub target: TransferFile,
    pub model: (Option<Entity>, Option<u64>),
    pub live_source: Option<TransferFile>,
    pub cancel: Arc<AtomicBool>,
}

impl TransferWork {
    /// 目标必须仍是原来的独立标签。停放的源允许继续存在，路径相同的重开会话不能替代它。
    pub fn current(&self, state: &AnimationEditorState, host: &AnimationHost,
        media: &AssetPreviewWorkspace, preview: &AssetPreviewState) -> bool {
        let target = &self.target;
        host.project_identity.as_ref() == Some(&self.project)
            && host.asset_root == self.project.asset_root && host.open && !host.closing
            && !host.switching_scene && !host.geometry_owns_viewport && !host.weights_own_viewport
            && media.active(host.tab) && media.expanded.as_ref().is_some_and(|tab| tab.id == target.tab)
            && preview.selected_tab == Some(target.tab) && preview.external_preview.is_none()
            && self.model == (preview.scene_root(), preview.model.as_ref().map(|m| m.generation))
            && preview.selected_path.as_ref().is_some_and(|path| host.asset_root.join(path) == target.path)
            && state.author_path() == Some(target.path.as_path()) && target.current(state, host, media)
            && self.live_source.as_ref().is_none_or(|source| source.current(state, host, media))
    }

    /// 动作导入和结构候选共用最后一道磁盘检查。取消令牌失效后仍等待原计算任务真正退出。
    pub fn verify_edit(self: Arc<Self>, compute: Task<TaskResult>) -> Task<TaskResult> {
        IoTaskPool::get().spawn(async move {
            let result = compute.await;
            if matches!(&result, TaskResult::Edit { document: Ok(_), .. }
                | TaskResult::RenamePreview { .. } | TaskResult::ImportPlanned(Ok(_)) | TaskResult::ImportPreview(Ok(_)))
                && let Err(error) = self.verify()
            {
                return match result {
                    TaskResult::ImportPlanned(_) => TaskResult::ImportPlanned(Err(error)),
                    TaskResult::ImportPreview(_) => TaskResult::ImportPreview(Err(error)),
                    _ => TaskResult::StructureRejected(error),
                };
            }
            result
        })
    }

    fn verify(&self) -> Result<(), String> {
        if self.cancel.load(Ordering::Acquire) { return Err("已取消 GLB 操作".into()); }
        if let Some(check) = self.target.check_source {
            let origin = self.project.origin(&self.target.path).ok_or("GLB 来源不属于当前工程")?;
            if check(&self.project.asset_root, &origin.relative)? != self.target.path {
                return Err("GLB 或所选内容已变化，请重新选择".into());
            }
        }
        self.target.check_disk()?;
        if let Some(source) = &self.live_source { source.check_disk()?; }
        Ok(())
    }
}

pub enum LocalDocumentOutcome {
    Applied,
    Unchanged,
    Cancelled,
    Rejected(String),
    RenamePreview { rows: Vec<ContentRename>, changed: bool, first_conflict: Option<usize> },
}

impl AnimationEditorState {
    /// 显式复制也要在捕获时排除场景源草稿和路径别名。只有这次通过的冻结快照才可在关源后复用。
    pub fn can_freeze_transfer(&self, path: &Path) -> bool {
        self.source_write_blocker(path).is_none() && !self.transfer_blocked.iter().any(|p| p == path)
            && !self.sessions.source_drafts(path).any(|(other, _)| other != path)
            && self.sessions.get(path).is_some_and(|s| !s.source_changed && s.pose.is_none()
                && !s.mesh_visual_needs_proof())
    }

    /// 沿用建模、服装和修权的结构任务。计算完成再移交 IO 池核对文件，期间始终持有同一工作槽。
    pub fn queue_transfer_edit(
        &mut self, transfer: Arc<TransferWork>, origin: StructureOrigin,
        edit: impl FnOnce(&mut GlbStructure) -> Result<bool, String> + Send + 'static,
    ) -> Result<(), String> {
        let target = &transfer.target;
        let before = target.version.document.upgrade().ok_or("请重新选择目标 GLB")?;
        // 复制时同一令牌也覆盖接收文档的快照和重编码，确认过期后不再继续打包大块数据。
        let cancel = transfer.cancel.clone();
        self.queue_document_edit_checked(&target.path, Some(&before), None, None, origin, None,
            move |document| Ok(document.edit_transfer_if_changed(&cancel, edit)?.map(Arc::new)))?;
        self.guard_document_work(transfer);
        Ok(())
    }

    /// 保留动作等完整文档数据，沿用结构命令的 Edit::Structure 历史和 Metadata 后台重建。
    pub fn queue_local_document_edit(
        &mut self, transfer: Arc<TransferWork>, origin: StructureOrigin, selection: u64,
        edit: impl FnOnce(&AnimationDocument) -> Result<Option<Arc<AnimationDocument>>, String> + Send + 'static,
    ) -> Result<(), String> {
        if !matches!(origin, StructureOrigin::BatchRename | StructureOrigin::ClipCopies) {
            return Err("不支持的 GLB 本文件操作".into());
        }
        let before = self.local_target(&transfer)?;
        self.queue_document_edit_checked(&transfer.target.path, Some(&before), None, None, origin, None, edit)?;
        self.local_edit = Some((origin, selection));
        self.guard_document_work(transfer);
        Ok(())
    }

    /// 从只读原件或完整草稿得到整组预检结果，不构造历史候选，也不在采用帧重新扫描名称。
    pub fn queue_rename_preview(
        &mut self, transfer: Arc<TransferWork>, selection: u64,
        prepare: impl FnOnce(&AnimationDocument, &AtomicBool) -> Result<Vec<ContentRename>, String> + Send + 'static,
    ) -> Result<(), String> {
        let before = self.local_target(&transfer)?;
        let cancel = transfer.cancel.clone();
        self.queue_document_job(&transfer.target.path, Some(&before), None, false, move |doc| async move {
            let rows = match prepare(&doc, &cancel) {
                Ok(rows) => rows,
                Err(error) => return TaskResult::StructureRejected(error),
            };
            let mut changed = false;
            let mut first_conflict = None;
            for (index, row) in rows.iter().enumerate() {
                if cancel.load(Ordering::Acquire) { return TaskResult::StructureRejected("重命名已取消".into()); }
                changed |= row.old_name != row.new_name;
                if row.conflict.is_some() { first_conflict.get_or_insert(index); }
            }
            TaskResult::RenamePreview { rows, changed, first_conflict }
        })?;
        self.status = "正在预检重命名".into();
        self.local_edit = Some((StructureOrigin::BatchRename, selection));
        self.guard_document_work(transfer);
        Ok(())
    }

    /// 同一持有者先取完旧回执才能启动下一次确认。被关闭的面板不能阻塞新操作。
    fn local_target(&mut self, transfer: &TransferWork) -> Result<Arc<AnimationDocument>, String> {
        if self.busy() || self.local_receipt.as_ref().is_some_and(|(owner, _)| owner.strong_count() > 0) {
            return Err("请等待当前 GLB 操作完成".into());
        }
        if let Some((_, LocalDocumentOutcome::RenamePreview { rows, .. })) = self.local_receipt.take() {
            self.retired = Some(Retired::RenameRows(rows));
            return Err("请等待当前 GLB 操作完成".into());
        }
        let target = &transfer.target;
        if transfer.live_source.is_some() || transfer.cancel.load(Ordering::Acquire) || !self.can_freeze_transfer(&target.path)
            || self.sessions.get(&target.path).is_none_or(|session| !target.version.matches(session))
        { return Err("GLB 或所选内容已变化，请重新选择".into()); }
        target.version.document.upgrade().ok_or_else(|| "GLB 或所选内容已变化，请重新选择".into())
    }

    pub fn take_local_receipt(&mut self, transfer: &Arc<TransferWork>) -> Option<LocalDocumentOutcome> {
        let (owner, _) = self.local_receipt.as_ref()?;
        if owner.as_ptr() != Arc::as_ptr(transfer) { return None; }
        self.local_receipt.take().map(|(_, outcome)| outcome)
    }

    /// 在 drive 的完整采用门之后调用。转交预检表所有权，不再复制整份选区。
    pub fn finish_local_document(&mut self, transfer: &Arc<TransferWork>, completed: Option<&mut TaskResult>) {
        let outcome = match completed {
            Some(TaskResult::RenamePreview { rows, changed, first_conflict }) => LocalDocumentOutcome::RenamePreview {
                rows: std::mem::take(rows), changed: *changed, first_conflict: *first_conflict,
            },
            Some(TaskResult::Edit { document: Ok(_), .. }) => LocalDocumentOutcome::Applied,
            Some(TaskResult::StructureUnchanged) => LocalDocumentOutcome::Unchanged,
            Some(TaskResult::StructureRejected(error) | TaskResult::Edit { document: Err(error), .. }) =>
                LocalDocumentOutcome::Rejected(error.clone()),
            _ => LocalDocumentOutcome::Cancelled,
        };
        self.local_receipt = Some((Arc::downgrade(transfer), outcome));
    }

    fn guard_document_work(&mut self, transfer: Arc<TransferWork>) {
        let mut work = self.work.take().expect("结构任务已占用原文档槽");
        self.composition_ticket = Some(Arc::new(()));
        work.task = transfer.clone().verify_edit(work.task);
        self.transfer_work = Some(transfer);
        self.work = Some(work);
    }
}
