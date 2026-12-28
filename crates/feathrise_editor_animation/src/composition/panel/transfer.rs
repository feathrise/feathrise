//! 共用面板只冻结身份与选区。完整依赖和结构重排交给文档任务，成功只压入一次目标历史。

use super::*;
use feathrise_editor_animation_model::{
    data::{GlbParent, GlbStructure},
    resources::{StructureOrigin, TransferWork},
};
use std::sync::atomic::{AtomicBool, Ordering};

impl Copied {
    pub(super) fn kind(&self) -> ContentKind {
        self.kind
    }

    pub(super) fn targets_slot(&self) -> bool {
        matches!(self.kind(), ContentKind::Material | ContentKind::Texture)
    }

    pub(super) fn live(&self, state: &AnimationEditorState, media: &AssetPreviewWorkspace) -> bool {
        media.tabs().any(|tab| Some(tab.id) == self.tab && self.root.join(&tab.path) == self.origin)
            && self.live_file(state).is_ok()
    }

    fn live_file(&self, state: &AnimationEditorState) -> Result<TransferFile, String> {
        let session = state.sessions.get(&self.origin).ok_or("拖动的来源已关闭")?;
        if !self.version.as_ref().is_some_and(|version| version.matches(session))
            || !Arc::ptr_eq(&session.document, &self.document) || !state.can_freeze_transfer(&self.origin)
        {
            return Err("拖动的来源已变化，请重新选择".into());
        }
        Ok(TransferFile::capture(self.tab.ok_or("请打开来源标签")?, &self.origin, session))
    }
}

impl State {
    pub(super) fn object_context(&self, selection: u64) -> Option<GlbObjectContext> {
        let path = self.path.as_ref()?;
        if self.shown.as_ref()?.read_only { return None; }
        let clipboard = self.copied.as_ref().filter(|c| c.kind() == ContentKind::Node && c.origin != *path)
            .and_then(|c| c.version.clone());
        Some(GlbObjectContext {
            tab:self.tab?, path:path.clone(), project:self.project.clone()?, version:self.version.clone()?,
            selection, clipboard,
        })
    }

    fn snapshot(&self, spans: Arc<[ContentSpan]>, independent_rig: bool) -> Option<Copied> {
        let document = self.shown.as_ref()?;
        let first = spans.first()?.kind;
        // 混选的首项可能是动画、材质或对象，只有明确选中骨架才是独立模型组合。
        let kind = if independent_rig { ContentKind::Node } else { first };
        if document.read_only
            || (matches!(kind, ContentKind::Node | ContentKind::Texture) && self.tab.is_none())
        {
            return None;
        }
        Some(Copied {
            document: document.clone(), spans, kind, root: self.root.clone(), origin: self.path.clone()?,
            tab: self.tab, version: self.version.clone(),
        })
    }

    pub(super) fn freeze(&self, selection: &GlbTreeSelection) -> Option<Copied> {
        let rig = selection.includes(ContentKind::Skin);
        if !rig && !selection.only_animations() && !selection.only_kind(ContentKind::Node) { return None; }
        let spans = selection.frozen_spans_in(self.path.as_deref()?, self.shown.as_deref()?);
        self.snapshot(spans, rig)
    }

    pub(super) fn freeze_row(&self, selection: &GlbTreeSelection, row: &GlbTreeRow) -> Option<Copied> {
        if selection.projecting || self.path.as_ref() != Some(&row.path) { return None; }
        let kind = row.item.kind;
        if selection.contains(&row.path, row.item) {
            // 不可表达的分组仍会留下其余选中行。起拖不能将残缺选区降为单行材质或纹理。
            if !selection.has_items() || !selection.matches_document(&row.path, self.shown.as_deref()?) { return None; }
            if !matches!(kind, ContentKind::Material | ContentKind::Texture) || selection.includes(ContentKind::Skin) {
                return self.freeze(selection);
            }
        }
        // 显式骨架组从任一成员起拖都保持整组。普通材质或纹理只取命中行，图像不带采样器。
        let doc = self.shown.as_ref()?;
        let first = match kind {
            ContentKind::Animation if doc.clip_position(row.item.id).is_some() => row.item.id,
            ContentKind::Material | ContentKind::Texture | ContentKind::Node | ContentKind::Skin
                if row.item.id < doc.content_count(kind) => row.item.id,
            _ => return None,
        };
        self.snapshot(Arc::from([ContentSpan { kind, first, last: first }]), kind == ContentKind::Skin)
    }

    pub(super) fn paste(&self, state: &mut AnimationEditorState, source: Copied,
        live: bool, adapt: bool) -> Result<(), String> {
        match source.kind() {
            ContentKind::Node if !adapt => self.queue_transfer(state, source, live, copy_objects),
            ContentKind::Animation if adapt || self.path.as_ref() != Some(&source.origin) => {
                let request = self.transfer_request(state, &source, live)?;
                state.stop_rig_preview();
                import::plan(state, source, request, adapt)
            }
            ContentKind::Animation => {
                if !state.current().is_some_and(|s| Arc::ptr_eq(&s.document.source_identity, &source.document.source_identity)) {
                    return Err("来源、目标或选区已变化，请重新粘贴动作".into());
                }
                queue_paste(state, source)
            }
            _ => Err("当前选择不能用于此粘贴操作".into()),
        }
    }

    pub(super) fn transfer_request(&self, state:&AnimationEditorState, source:&Copied, live:bool)
        -> Result<Arc<TransferWork>, String> {
        let preview = state.rig_preview.as_ref().filter(|_| source.kind() == ContentKind::Animation);
        if state.busy() || state.mix.is_some() || state.retargeting() && preview.is_none() || self.mapping.open() {
            return Err("请先完成当前 GLB 操作".into());
        }
        let project = self.project.clone().ok_or("请先打开工程")?;
        let path = self.path.as_deref().ok_or("请打开目标 GLB")?;
        let tab = self.tab.ok_or("请在独立 GLB 标签粘贴")?;
        if project.asset_root != self.root || source.root != self.root || source.tab.is_none()
            || project.origin(path).is_none() || project.origin(&source.origin).is_none()
            || source.document.read_only
        {
            return Err("请在同一工程的另一个可编辑 GLB 中粘贴".into());
        }
        if let Some(reason) = state.source_write_blocker(path) { return Err(reason.into()); }
        if state.transfer_blocked.iter().any(|item| item == path) {
            return Err("请先完成目标 GLB 的保存或场景编辑".into());
        }
        let session = state.sessions.get(path).ok_or("目标 GLB 尚未就绪")?;
        // 同标签只有显式适配会进入动作提案，按原草稿和标签复核。模型、拖放及路径别名不能借此自拷贝。
        let same = source.origin == path;
        if same && (live || source.kind() != ContentKind::Animation || source.live_file(state)?.tab != tab)
            || !same && session.document.source_path() == source.document.source_path()
            || state.sessions.source_sessions(path).any(|(other, _)| other != path)
        {
            return Err("来源与目标不能指向相同文件，或使用其他名称重复打开".into());
        }
        // 动作试播时 author_path 是外部片段来源。先核对实际模型及双端姿势，再退出旧试播。
        let owner = if let Some(rig) = preview {
            if !rig.ready || rig.failed || rig.source != source.origin || rig.request.host_tab != tab
                || rig.request.asset_root != self.root || self.root.join(&rig.request.host_path) != path
                || self.model.1 != Some(rig.request.host_generation)
                || !state.can_freeze_transfer(&rig.source)
            { return Err("动作预览或来源已变化，请重新选择".into()); }
            state.active.as_deref()
        } else { state.author_path() };
        if owner != Some(path) || session.pose.is_some() || session.source_changed
            || !self.version.as_ref().is_some_and(|v| v.matches(session))
            || !self.shown.as_ref().is_some_and(|shown| Arc::ptr_eq(shown, &session.document))
            || session.mesh_visual_needs_proof()
        {
            return Err("目标文档已变化，请重新选择".into());
        }
        Ok(Arc::new(TransferWork {
            project, target: TransferFile::capture(tab, path, session), model:self.model,
            live_source: live.then(|| source.live_file(state)).transpose()?,
            cancel: Arc::new(AtomicBool::new(false)),
        }))
    }

    pub(super) fn queue_transfer(
        &self, state: &mut AnimationEditorState, source: Copied, live: bool,
        edit: impl FnOnce(&AnimationDocument, &[ContentSpan], &Path, &mut GlbStructure, &AtomicBool)
            -> Result<bool, String> + Send + 'static,
    ) -> Result<(), String> {
        let transfer = self.transfer_request(state, &source, live)?;
        let origin = match source.kind() {
            ContentKind::Node => StructureOrigin::ObjectImport,
            ContentKind::Material | ContentKind::Texture => StructureOrigin::MaterialImport,
            _ => return Err("当前内容无法追加到模型".into()),
        };
        let cancel = transfer.cancel.clone();
        state.queue_transfer_edit(transfer, origin, move |target| {
            if cancel.load(Ordering::Acquire) { return Err("已取消跨文件复制".into()); }
            let changed = edit(&source.document, &source.spans, &source.root, target, &cancel)?;
            if cancel.load(Ordering::Acquire) { return Err("已取消跨文件复制".into()); }
            Ok(changed)
        })
    }
}

pub(super) fn copy_objects(source: &AnimationDocument, spans: &[ContentSpan], root: &Path,
    target: &mut GlbStructure, cancel: &AtomicBool) -> Result<bool, String> {
    let rows = source.tree_rows_checked(spans, || cancel.load(Ordering::Acquire))?;
    let items = source.resolve_content_cancellable(&rows, cancel)?;
    if items.iter().any(|item| item.kind == ContentKind::Skin) {
        target.copy_selection_from(source, &items, GlbParent::Scene(0), root, cancel)?;
        return Ok(true);
    }
    if items.is_empty() || items.iter().any(|item| item.kind != ContentKind::Node) {
        return Err("请选择要复制的模型节点".into());
    }
    let roots: Vec<_> = items.into_iter().map(|item| item.id).collect();
    let snapshot = source.structure_snapshot_checked(Some(cancel))?;
    // 独立模型视口显示场景 0。空文件也走相同入口，不改写已有文件的默认场景。
    target.copy_subtrees_from(&snapshot, &roots, GlbParent::Scene(0), root, cancel)?;
    Ok(true)
}

#[cfg(test)]
mod tests;
