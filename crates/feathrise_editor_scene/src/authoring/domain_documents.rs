//! 场景负责实际草稿的读写与栈游标，外部域只接触自己的文档。
pub use feathrise_editor_domain_api::documents::*;
use super::{AuthoringRetirement, EditorAuthoringSession, EditorCommand, EditorSceneDraft, HistoryStack};
use std::sync::Arc;

#[cfg(test)]
mod tests;

impl feathrise_editor_domain_api::scene_interaction::DomainDraft for super::EditorSceneDraft {
    fn domain_source(&self) -> (&feathrise_scene_content::SceneId, Option<&SceneDomainDocument>) {
        (&self.scene_id, self.domain.as_ref())
    }
}

impl super::EditorSceneDraft {
    pub fn adopted_domain_hash(&self) -> &str {
        self.domain.as_ref().map_or("", SceneDomainDocument::hash)
    }
    pub fn domain_dirty(&self) -> bool {
        self.domain.as_ref().is_some_and(SceneDomainDocument::dirty)
    }
}

/// 同名场景重开时作者修订可能相同。只有两侧原栈都未换代，才仍是发起操作的会话。
#[derive(Clone)]
pub(crate) struct HistoryRevision {
    revision: u64,
    undo: Arc<()>,
    redo: Arc<()>,
}

impl HistoryRevision {
    pub(crate) fn current(&self, session: &EditorAuthoringSession) -> bool {
        self.revision == session.revision && Arc::ptr_eq(&self.undo, session.undo.revision())
            && Arc::ptr_eq(&self.redo, session.redo.revision())
    }
}

/// 只冻结发布资格，后台校验借用的目标版本由领域自己持有。
pub struct DomainHistoryPreview {
    owner: &'static str,
    undoing: bool,
    source: HistoryRevision,
}

impl DomainHistoryPreview {
    pub fn current(&self, session: &EditorAuthoringSession) -> bool { self.source.current(session) }
}

/// 重新进入地图时保留的环境历史。外部只能随本次加载结果交回，不能直接改写命令。
pub struct ReentryHistory {
    source: HistoryRevision,
    undo: HistoryStack,
    redo: HistoryStack,
}

impl EditorAuthoringSession {
    /// 外部作者只借用当前草稿和版本。替换会话、编辑其他域和移动历史游标都由场景执行。
    pub fn draft(&self) -> Option<&EditorSceneDraft> { self.draft.as_ref() }
    pub fn revision(&self) -> u64 { self.revision }
    pub fn terrain_revision(&self) -> u64 { self.terrain_revision }
    pub fn environment_revision(&self) -> u64 { self.environment_revision }
    pub fn saving(&self) -> bool { self.saving }
    #[cfg(feature = "validation")]
    pub fn successful_save_sequence(&self) -> u64 { self.successful_save_sequence }

    pub fn domain_mut(&mut self, owner: &str) -> Option<&mut SceneDomainDocument> {
        self.draft.as_mut()?.domain.as_mut().filter(|domain| domain.domain == owner)
    }

    /// 首次绑定允许空槽。先核对正文归属与回放凭据，再一次提交历史和正文。
    /// 失败时调用方仍持有候选，可以连同其他后台结果一起回收。
    pub fn replace_domain(&mut self, next: &SceneDomainDocument, replay: Option<&DomainHistoryPreview>)
        -> Result<Option<SceneDomainDocument>, String> {
        let draft = self.draft.as_ref().ok_or("场景草稿已关闭")?;
        if draft.domain.as_ref().is_some_and(|old| old.domain != next.domain)
            || replay.is_some_and(|preview| preview.owner != next.domain || draft.domain.is_none()) {
            return Err("当前草稿与待采用的文档不属于同一领域".into());
        }
        if let Some(preview) = replay {
            self.commit_domain_history(preview)?;
        }
        // 提交历史只移动栈游标，不会更换场景。正文只复制 Arc。
        Ok(self.draft.as_mut().unwrap().domain.replace(next.clone()))
    }

    /// 原生作者异步重放期间占用保存门，旧请求不能释放新场景的占用。
    pub fn begin_domain_replay(&mut self, preview: &DomainHistoryPreview) -> Result<(), String> {
        if self.saving || !preview.current(self) {
            return Err("当前场景忙碌或历史已换代".into());
        }
        self.saving = true;
        Ok(())
    }

    pub fn finish_domain_replay(&mut self, preview: &DomainHistoryPreview) -> bool {
        if !preview.current(self) { return false; }
        self.saving = false;
        true
    }

    pub(crate) fn domain_history_revision(&self) -> HistoryRevision {
        HistoryRevision {
            revision: self.revision,
            undo: self.undo.revision().clone(),
            redo: self.redo.revision().clone(),
        }
    }

    /// 领域命令与地形、环境共用线性历史。新笔只结束重做分支，旧版本交后台析构。
    pub fn record_domain_change(&mut self, change: DomainChange, retirement: &mut AuthoringRetirement) {
        if let Some(before) = change.before {
            self.undo.push(EditorCommand::DomainChanged { domain: change.domain, before, after: change.after });
        }
        if !self.redo.is_empty() {
            retirement.push(std::mem::take(&mut self.redo));
        }
    }

    /// 预览不弹栈，只有领域完成正文和引用校验后才能提交。
    pub fn preview_domain_history(&self, owner: &str, undoing: bool)
        -> Result<(&DomainValue, DomainHistoryPreview), String> {
        let stack = if undoing { &self.undo } else { &self.redo };
        let EditorCommand::DomainChanged { domain, before, after } = stack.last().ok_or("场景历史为空")?
            else { return Err("当前历史不属于外部文档".into()); };
        if *domain != owner { return Err("当前历史属于其他作者领域".into()); }
        let preview = DomainHistoryPreview { owner: domain, undoing, source: self.domain_history_revision() };
        Ok((if undoing { before } else { after }, preview))
    }

    pub fn commit_domain_history(&mut self, preview: &DomainHistoryPreview) -> Result<(), String> {
        if !preview.current(self) {
            return Err("校验期间场景历史已变化，原记录已保留".into());
        }
        if preview.undoing {
            let command = self.pop_undo().ok_or("没有可撤销的领域记录")?;
            self.redo.push(command);
        } else {
            let command = self.redo.pop().ok_or("没有可重做的领域记录")?;
            self.undo.push(command);
        }
        Ok(())
    }

    /// 主帧只移交所有权，筛选和旧场景的大版本析构随文档重载在同一后台任务执行。
    pub fn take_reentry_history(&mut self) -> impl FnOnce() -> ReentryHistory + Send + 'static + use<> {
        self.saving = true;
        self.reset_history_scope();
        let mut undo = std::mem::take(&mut self.undo);
        let mut redo = std::mem::take(&mut self.redo);
        let source = self.domain_history_revision();
        move || {
            undo.retain(EditorCommand::is_global_environment);
            redo.retain(EditorCommand::is_global_environment);
            ReentryHistory { source, undo, redo }
        }
    }

    /// 载入冻结期间的空栈必须仍属于本次请求。旧结果随调用方的其余载荷一起退役。
    pub fn restore_reentry_history(&mut self, history: &mut ReentryHistory) -> bool {
        if !history.source.current(self) { return false; }
        std::mem::swap(&mut self.undo, &mut history.undo);
        std::mem::swap(&mut self.redo, &mut history.redo);
        self.reset_history_scope();
        self.saving = false;
        true
    }

    fn reset_history_scope(&mut self) {
        if let Some(draft) = self.draft.as_mut() {
            draft.terrain_documents.scoped_through = 0;
        }
    }
}
