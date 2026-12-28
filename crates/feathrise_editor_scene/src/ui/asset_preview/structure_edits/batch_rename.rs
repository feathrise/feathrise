//! 从独立 GLB 文件树冻结精确多选。只读预检与确认共用文档槽，确认成功才写入一次结构历史。
use super::{AnimationEditorState, EditorAuthoringSession, SceneContextMenuState, SceneEditorState,
    SceneEditorSystemSet, SceneMenuAction, SceneMenuDispatch, TreeItemBinding, checked_source, source_glbs};
use crate::ui::{asset_preview::gltf_tree::TreeView, gltf_browser::EditorGltfBrowserState};
use bevy::prelude::*;
use feathrise_editor_animation_model::{
    assembly::AnimationSystems, data::{AnimationDocument, ContentItem, ContentKind, ContentRename, ContentSpan},
    host::AnimationHost, request::{GlbTreeSelection, SourceAnimationClip},
    resources::{LocalDocumentOutcome, Retired, StructureOrigin, TransferFile, TransferWork},
};
use feathrise_editor_core::EditorTextInputGuard;
use feathrise_editor_scene_model::{preview::PreviewStage, tree::content::Index};
use feathrise_editor_ui::localization::EditorLocale;
use std::sync::{Arc, Weak, atomic::{AtomicBool, Ordering}};

mod messages;
mod resources;
#[cfg(test)]
mod tests;

pub(crate) use messages::RenameAction;
pub(crate) use resources::{BatchRename, RenameStage};

const STALE: &str = "GLB 或所选内容已变化，请重新选择";
const BUSY: &str = "请等待当前 GLB 操作完成";
const CANCELLED: &str = "重命名已取消";

#[derive(SystemSet, Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub(crate) struct RenameDispatch;

pub(super) fn install(app: &mut App) {
    app.init_resource::<BatchRename>().add_message::<RenameAction>()
        .add_systems(Update, dispatch.in_set(RenameDispatch).after(SceneMenuDispatch)
            .after(PreviewStage::Invalidate).before(AnimationSystems::Drive)
            .in_set(SceneEditorSystemSet::Tasks))
        .add_systems(Update, collect.after(AnimationSystems::Drive).in_set(SceneEditorSystemSet::Tasks));
}

/// 可见行与属性选区同属这次授权。弱引用只供后续比对，避免面板保活已被替换的大目录。
struct Scope {
    file: TreeItemBinding,
    selection: u64,
    rows: Weak<Vec<usize>>,
    index: Weak<Index>,
    work: Arc<TransferWork>,
}

impl Scope {
    fn capture(view: &TreeView, host: &AnimationHost, browser: &EditorGltfBrowserState,
        session: &EditorAuthoringSession, revision: u64, rows: &Arc<Vec<usize>>, selection_revision: u64)
        -> Result<(Self, RenameSelection), String>
    {
        let file = view.freeze_file().filter(|f| f.revision == revision).ok_or(STALE)?;
        let source = checked_source(&file, session, view.documents.as_deref().ok_or(STALE)?)?;
        let animation = view.animation.as_deref().ok_or(STALE)?;
        if animation.busy() || animation.mix.is_some() || animation.retargeting() { return Err(BUSY.into()); }
        let current = animation.current().ok_or(STALE)?;
        let selection = view.selection.as_deref().filter(|pick| pick.revision == selection_revision
            && !pick.projecting && pick.path.as_ref() == Some(&source)).ok_or(STALE)?;
        let index = browser.ready_index(&file.path, Some(&current.document)).ok_or(STALE)?;
        let mut target = TransferFile::capture(file.tab, &source, current);
        // 主场景文件由场景保存器拥有。和单项结构编辑一样，在 IO 池复验路径与归属。
        target.check_source = Some(source_glbs::source_path);
        let work = Arc::new(TransferWork {
            project: host.project_identity.clone().ok_or(STALE)?, target,
            model: (view.preview.as_deref().ok_or(STALE)?.scene_root(), Some(file.generation)),
            live_source: None, cancel: Arc::new(AtomicBool::new(false)),
        });
        let selected = RenameSelection::freeze(selection, &current.document, index.clone(), rows.clone())?;
        Ok((Self { file, selection: selection.revision, rows: Arc::downgrade(rows), index: Arc::downgrade(index), work }, selected))
    }

    fn current(&self, view: &TreeView, host: &AnimationHost, editor: &SceneEditorState,
        browser: &EditorGltfBrowserState, session: &EditorAuthoringSession) -> bool {
        let (Some(animation), Some(media), Some(preview), Some(documents)) =
            (view.animation.as_deref(), view.media.as_deref(), view.preview.as_deref(), view.documents.as_deref())
            else { return false; };
        !editor.scene_transition_in_progress && !host.modal_open && !animation.retargeting() && animation.mix.is_none()
            && view.menu_active(editor) && view.path() == Some(self.file.path.as_str())
            && view.file_binding_matches(&self.file) && checked_source(&self.file, session, documents).is_ok()
            && view.state().is_some_and(|tree| tree.pending_selection.is_none() && tree.queued_toggles.is_empty()
                && Arc::as_ptr(&tree.selected_rows) == self.rows.as_ptr())
            && view.ready_index(browser).is_some_and(|index| std::ptr::eq(index, self.index.as_ptr()))
            && view.selection.as_deref().is_some_and(|pick| !pick.projecting && pick.revision == self.selection
                && pick.path.as_ref() == Some(&self.work.target.path))
            && self.work.current(animation, host, media, preview)
    }
}

/// 树点击、视口框选与文件全选均以公共投影为准。原始行仅用于说明无效项，不能恢复已撤销的选区。
struct RenameSelection {
    spans: Arc<[ContentSpan]>,
    count: Option<usize>,
    inspect: Option<(Arc<Index>, Arc<Vec<usize>>)>,
}

impl RenameSelection {
    fn freeze(pick: &GlbTreeSelection, doc: &AnimationDocument, index: Arc<Index>, rows: Arc<Vec<usize>>)
        -> Result<Self, String>
    {
        if !pick.projection_matches(doc) { return Err(STALE.into()); }
        let spans = pick.frozen_spans(doc.source_path());
        let count = pick.visible_count();
        let inspect = if pick.explicit_all {
            // Ctrl+A 还可覆盖折叠行，减选后只认本次文件投影。
            if spans.is_empty() { return Err(STALE.into()); }
            None
        } else {
            if rows.len() < 2 || count.is_none() { return Err(STALE.into()); }
            // 公共投影按 ContentKind 排序，动画排在首位。节点框选已映射到所属节点，不再扫描网格行。
            spans.first().is_none_or(|s| s.kind == ContentKind::Animation).then_some((index, rows))
        };
        Ok(Self { spans, count, inspect })
    }

    fn resolve(self, doc: &AnimationDocument, cancel: &AtomicBool, locale: EditorLocale)
        -> Result<Vec<ContentItem>, String>
    {
        if let Some((index, rows)) = self.inspect {
            for &raw in rows.iter() {
                if cancel.load(Ordering::Acquire) { return Err(CANCELLED.into()); }
                let row = index.get(raw).ok_or(STALE)?;
                if self.spans.is_empty() && row.content_item().is_none() {
                    return Err(format!("{} · {}", locale.editor_notice("此行不支持重命名"), row.label(locale).0));
                }
                // 磁盘序号不能冒认当前草稿中删除或重排后的稳定片段编号。
                if matches!(index.source_clip(raw), Some((SourceAnimationClip::Disk(_), _))) { return Err(STALE.into()); }
            }
        }
        let spans = doc.tree_rows_checked(&self.spans, || cancel.load(Ordering::Acquire))?;
        let items = doc.resolve_content_cancellable(&spans, cancel)?;
        if items.is_empty() || self.count.is_some_and(|count| count != items.len()) { return Err(STALE.into()); }
        Ok(items)
    }
}

impl BatchRename {
    fn open(&mut self, scope: Scope, selected: RenameSelection, animation: &mut AnimationEditorState, locale: EditorLocale)
        -> Result<(), String>
    {
        if !self.rows.is_empty() || self.retiring.is_some() { return Err(BUSY.into()); }
        animation.queue_rename_preview(scope.work.clone(), scope.selection, move |doc, cancel| {
            let items = selected.resolve(doc, cancel, locale)?;
            doc.preview_content_renames(&items, |_, old| old.to_owned(), cancel)
        })?;
        self.scope = Some(scope);
        self.ticket = self.ticket.wrapping_add(1).max(1);
        self.checked = false;
        self.set_stage(RenameStage::Preparing, None);
        Ok(())
    }

    fn submit(&mut self, action: &RenameAction, animation: &mut AnimationEditorState) -> Result<(), String> {
        if !self.editable() || self.rows.is_empty() { return Ok(()); }
        let scope = self.scope.as_ref().ok_or(STALE)?;
        if animation.busy() || self.retiring.is_some() { return Err(BUSY.into()); }
        let apply = matches!(action, RenameAction::Apply { .. });
        if apply && self.stage != RenameStage::Ready { return Ok(()); }
        let work = scope.work.clone();
        // 保留一个共享引用直到接单成功。拒绝接单时取回原表，不丢失作者的手工修正。
        let original = Arc::new(std::mem::take(&mut self.rows));
        let rows = original.clone();
        let result = if apply {
            let cancel = work.cancel.clone();
            animation.queue_local_document_edit(work, StructureOrigin::BatchRename, scope.selection, move |before| {
                before.rename_content(&rows, &cancel).map(|after| Some(Arc::new(after)))
            })
        } else {
            let affix = match action {
                RenameAction::Affix { prefix, suffix, .. } => Some((prefix.clone(), suffix.clone())),
                _ => None,
            };
            animation.queue_rename_preview(work, scope.selection, move |doc, cancel| {
                let mut items = Vec::with_capacity(rows.len());
                for row in rows.iter() {
                    if cancel.load(Ordering::Acquire) { return Err(CANCELLED.into()); }
                    items.push(row.item);
                }
                let mut inputs = rows.iter();
                // 模型按传入的原始身份顺序逐项回调。前后缀始终作用在原名，避免重复叠加。
                doc.preview_content_renames(&items, |_, old| match &affix {
                    Some((prefix, suffix)) => format!("{prefix}{old}{suffix}"),
                    None => inputs.next().expect("一行对应一个原始身份").new_name.clone(),
                }, cancel)
            })
        };
        if let Err(error) = result {
            self.rows = Arc::into_inner(original).expect("任务未接单，预检表仍归面板");
            return Err(error);
        }
        // 极快的任务可能已放下最后一个工作线程引用，仍交给原释放槽析构名称表。
        self.retiring = Arc::into_inner(original);
        self.checked = false;
        self.set_stage(if apply { RenameStage::Applying } else { RenameStage::Checking }, None);
        Ok(())
    }

    fn close(&mut self, cancel: bool) {
        if let Some(scope) = self.scope.take() && cancel {
            scope.work.cancel.store(true, Ordering::Release);
        }
        self.checked = false;
        self.set_stage(RenameStage::Closed, None);
    }
}

fn dispatch(
    menu: Option<Res<SceneContextMenuState>>, mut actions: MessageReader<RenameAction>,
    keys: Option<Res<ButtonInput<KeyCode>>>, guard: Option<Res<EditorTextInputGuard>>,
    locale: Option<Res<EditorLocale>>, host: Res<AnimationHost>,
    browser: Res<EditorGltfBrowserState>, session: Res<EditorAuthoringSession>,
    mut editor: ResMut<SceneEditorState>, mut batch: ResMut<BatchRename>,
    mut access: ParamSet<(TreeView, ResMut<AnimationEditorState>)>,
) {
    let opening = menu.as_deref().and_then(|menu| menu.asset_batch_ready.as_ref())
        .filter(|(_, _, action)| *action == SceneMenuAction::BatchRename);
    if batch.stage == RenameStage::Closed {
        actions.clear();
        let Some(((revision, _), selected, _)) = opening else { return; };
        let Some(pick_revision) = selected.rename else { return; };
        let capture = Scope::capture(&access.p0(), &host, &browser, &session, *revision, &selected.rows, pick_revision);
        let result = capture.and_then(|(scope, selection)| {
            if !scope.current(&access.p0(), &host, &editor, &browser, &session) { return Err(STALE.into()); }
            batch.open(scope, selection, &mut access.p1(), locale.as_deref().copied().unwrap_or_default())
        });
        if let Err(error) = result { editor.status = error; }
        return;
    }
    // 冻结后即使原选区很快又被选回来，也不能重新激活已撤销的许可。
    // 输入法候选与收尾帧的 Esc 属于文字编辑，不能用它丢弃整张预览表。
    let escape = keys.as_deref().is_some_and(|keys| keys.just_pressed(KeyCode::Escape))
        && !guard.as_deref().is_some_and(|guard| guard.block_shortcuts);
    if escape || batch.scope.as_ref().is_none_or(|scope| !scope.current(&access.p0(), &host, &editor, &browser, &session)) {
        batch.close(true);
        editor.status = if escape { CANCELLED } else { STALE }.into();
        actions.clear();
        return;
    }
    for action in actions.read() {
        if action.ticket() != batch.ticket { continue; }
        match action {
            RenameAction::Cancel { .. } => {
                batch.close(true);
                editor.status = CANCELLED.into();
                break;
            }
            RenameAction::Edit { row, name, .. } => batch.edit(*row, name.clone()),
            _ => if let Err(error) = batch.submit(action, &mut access.p1()) {
                let stage = batch.stage;
                batch.set_stage(stage, Some(error));
            },
        }
    }
}

fn collect(mut animation: ResMut<AnimationEditorState>, mut batch: ResMut<BatchRename>) {
    if matches!(batch.stage, RenameStage::Preparing | RenameStage::Checking | RenameStage::Applying)
        && let Some(scope) = &batch.scope
        && let Some(outcome) = animation.take_local_receipt(&scope.work)
    {
        match outcome {
            LocalDocumentOutcome::RenamePreview { rows, changed, first_conflict } =>
                batch.adopt_preview(rows, changed, first_conflict),
            // 底层拒绝已交给 structure_feedback 和状态栏，旧表失效时关闭，保留从原选区重试的入口。
            LocalDocumentOutcome::Rejected(_) | LocalDocumentOutcome::Applied
            | LocalDocumentOutcome::Unchanged | LocalDocumentOutcome::Cancelled => batch.close(false),
        }
    }
    // 关闭待确认的大表也走唯一后台释放槽，不能在主帧逐行释放字符串。
    if animation.busy() { return; }
    if batch.retiring.is_some() {
        animation.retired = batch.retiring.take().map(Retired::RenameRows);
    } else if batch.stage == RenameStage::Closed && !batch.rows.is_empty() {
        animation.retired = Some(Retired::RenameRows(std::mem::take(&mut batch.rows)));
    }
}
