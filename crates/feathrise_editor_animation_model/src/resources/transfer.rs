//! 独立 GLB 标签之间的结构事务。显式复制读取冻结文档，实时拖入还需原标签和原文件继续有效。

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
}

impl TransferFile {
    pub fn capture(tab: u64, path: &Path, session: &Session) -> Self {
        Self { tab, path: path.to_owned(), version: AnimationDocumentVersion::capture(session) }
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
                | TaskResult::ImportPlanned(Ok(_)) | TaskResult::ImportPreview(Ok(_)))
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
        if self.cancel.load(Ordering::Acquire) { return Err("已取消跨文件复制".into()); }
        self.target.check_disk()?;
        if let Some(source) = &self.live_source { source.check_disk()?; }
        Ok(())
    }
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
        let mut work = self.work.take().expect("结构任务已占用原文档槽");
        self.composition_ticket = Some(Arc::new(()));
        work.task = transfer.clone().verify_edit(work.task);
        self.transfer_work = Some(transfer);
        self.work = Some(work);
        Ok(())
    }
}
