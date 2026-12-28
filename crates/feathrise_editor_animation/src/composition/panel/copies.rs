//! 当前 GLB 树的动画副本只写原草稿。整批工作和磁盘复核沿用内容树的同文件事务。

use super::*;
use feathrise_editor_animation_model::{host::AnimationHost, resources::StructureOrigin};

pub(super) fn verified_single(selection: &GlbTreeSelection, doc: &AnimationDocument) -> bool {
    let Some(item) = selection.single_item().filter(|i| i.kind == ContentKind::Animation) else { return false; };
    selection.visible_count().is_none() && selection.properties.as_ref().is_some_and(|row|
        doc.clip_position(item.id).is_some_and(|position| doc.clips[position].name == row.name))
}

impl State {
    pub(super) fn copy_selection_matches(&self, selection: &GlbTreeSelection, doc: &AnimationDocument) -> bool {
        // 单击没有投影条数，也要防止同路径换稿后按旧编号复制。全选另由公共选区复核原文档。
        !doc.read_only && self.path == selection.path && self.copy_selection_version == self.version
            && selection.only_animations() && selection.projection_matches(doc)
    }

    pub(super) fn queue_copies(
        &mut self, state: &mut AnimationEditorState, selection: &GlbTreeSelection,
        host: &AnimationHost, media: &AssetPreviewWorkspace, preview: &AssetPreviewState,
    ) -> Result<(), String> {
        if self.copies.is_some() || state.busy() || state.mix.is_some() || state.retargeting() || self.mapping.open() {
            return Err("请先完成当前 GLB 操作".into());
        }
        let path = self.path.as_ref().ok_or("请打开目标 GLB")?;
        let session = state.sessions.get(path)
            .filter(|session| self.version.as_ref().is_some_and(|version| version.matches(session)))
            .ok_or("目标文档已变化，请重新选择")?;
        // 只接收公共内容树已经发布的完整动画选区。行切片尚未收齐时不能退回最后点到的一条。
        if self.selection_revision != Some(selection.revision) || !self.copy_selection_matches(selection, &session.document) {
            return Err("请在当前 GLB 中重新选择要创建副本的动画".into());
        }
        let frozen = selection.frozen_spans(path);
        let expected = selection.visible_count();
        if frozen.is_empty() { return Err("请在当前 GLB 中重新选择要创建副本的动画".into()); }
        let work = Arc::new(TransferWork {
            project: self.project.clone().ok_or("请先打开工程")?,
            target: TransferFile::capture(self.tab.ok_or("请打开目标 GLB")?, path, session),
            model: self.model,
            live_source: None,
            cancel: default(),
        });
        // 点击与重试都要复核可见版本。不能在新会话碰巧也有相同片段序号时接续上次操作。
        if work.project.origin(path).is_none() || !work.current(state, host, media, preview) {
            return Err("请先处理来源更新或未确认的操作".into());
        }
        let cancel = work.cancel.clone();
        state.queue_local_document_edit(work.clone(), StructureOrigin::ClipCopies, selection.revision,
            move |doc| doc.duplicate_selected_clips(&frozen, expected, &cancel).map(Some))?;
        self.copies = Some(work);
        self.retry_copies = false;
        state.status = "正在为所选动画创建副本并核对源文件…".into();
        Ok(())
    }
}

#[cfg(test)]
mod tests;
