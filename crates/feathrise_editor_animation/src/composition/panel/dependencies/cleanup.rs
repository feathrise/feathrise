//! 整份 GLB 的清理预览只列出本次将删除和移号的项。确认与结构任务发布核对同一份报告。
use super::*;
use crate::resources::{CleanupImpact, CleanupReview};
use feathrise_editor_animation_model::media::AssetPreviewModelTarget;

pub(in super::super) fn can_clean(state: &AnimationEditorState, host: &AnimationHost,
    preview: &AssetPreviewState, media: &AssetPreviewWorkspace) -> bool {
    let Some(path) = state.active.as_deref() else { return false; };
    host.open && !host.closing && !host.switching_scene && !host.modal_open
        && !host.geometry_owns_viewport && !host.weights_own_viewport
        && host.project_identity.as_ref().is_some_and(|p| p.asset_root == host.asset_root)
        && media.active(host.tab) && host.selected_asset == preview.selected_path
        && active_target(host, preview, media, state).is_ok_and(|id| id.is_some() && id == preview.selected_tab)
        && state.author_path() == Some(path) && !host.reserves_file(path) && state.source_write_blocker(path).is_none()
        && state.current().is_some_and(|s| !s.document.read_only && !s.source_changed
            && !s.mesh_visual_needs_proof() && s.pose.is_none())
}

pub(super) fn inspect(doc: &AnimationDocument, source: String, root: &Path, cancel: &AtomicBool)
    -> Result<InspectionReport, String> {
    let preview = doc.preview_unused_resources(Some(root), cancel)?;
    // 按模型的保序分组定位边界，大量孤立贴图不会为场景检查再扫两遍。
    let first = |i: usize, kind: &str| preview.removed.get(i).filter(|item| item.id.kind == kind).map(|item| item.id.index);
    let impact = Arc::new(CleanupImpact {
        first_mesh: first(0, "meshes"),
        first_material: first(preview.removed.partition_point(|item| item.id.kind == "meshes"), "materials"),
        source,
    });
    Ok(InspectionReport::Cleanup(CleanupReview { impact, preview }))
}

/// 翻页和定位读取同一条清单，先列待删除条目，再列改号项。
pub(super) fn row(review: &CleanupReview, page: usize) -> Option<&crate::data::GlbCleanupItem> {
    let preview = &review.preview;
    preview.removed.get(page)
        .or_else(|| preview.renumbered.get(page.checked_sub(preview.removed.len())?))
}

pub(super) fn caption(view: &Inspection, review: &CleanupReview, locale: EditorLocale) -> String {
    let preview = &review.preview;
    if preview.removed.is_empty() { return locale.text("animation.cleanup.empty").to_owned(); }
    let mut text = locale.format(if view.applied { "animation.cleanup.applied" } else { "animation.cleanup.summary" }, &[
        ("source", review.impact.source.clone()), ("count", preview.removed.len().to_string()),
        ("moved", preview.renumbered.len().to_string()),
    ]);
    if let Some(row) = row(review, view.page) {
        text.push_str(&format!("\n{} / {}  {}[{}] {}", view.page + 1,
            preview.removed.len() + preview.renumbered.len(), row.id.kind, row.id.index, row.name));
        match row.new_index {
            Some(index) => text.push_str(&format!(" → {}[{index}]", row.id.kind)),
            None => {
                text.push(' ');
                text.push_str(locale.text(if view.applied { "animation.cleanup.removed" } else { "animation.cleanup.remove" }));
            }
        }
    }
    text.push('\n');
    if view.request == Action::ConfirmCleanup {
        text.push_str(locale.text("animation.cleanup.checking"));
    } else if let Some(Err(error)) = &view.references {
        text.push_str(&locale.editor_notice(error));
    } else if view.references.is_none() {
        text.push_str(locale.text("animation.cleanup.references"));
    } else {
        text.push_str(locale.text("animation.cleanup.scope"));
    }
    text
}

fn checked(view: &Inspection, review: &CleanupReview, references: Option<&CleanupReferences>) -> bool {
    match references {
        Some(refs) => refs.review.as_ptr() == Arc::as_ptr(&review.impact) && refs.result == Some(Ok(())),
        None => !view.requires_references,
    }
}

pub(super) fn confirm(view: &mut Inspection, state: &mut AnimationEditorState,
    references: Option<&CleanupReferences>) -> Result<(), String> {
    let Some(InspectionReport::Cleanup(review)) = &view.report else { return Ok(()); };
    if !checked(view, review, references) { return Err("场景草稿已变化，请重新检查引用".into()); }
    let Some(after) = review.preview.candidate.as_ref() else { return Ok(()); };
    let path = state.active.clone().ok_or("请先选择 GLB 内容")?;
    if let Some(reason) = state.cleanup_write_blocker(&path) { return Err(reason.into()); }
    let before = view.version.document.upgrade().ok_or("清理预览已过期，请重新检查未使用资源")?;
    state.queue_prepared_cleanup(&path, &before, after.clone(), &review.impact)?;
    view.request = Action::ConfirmCleanup;
    Ok(())
}

impl State {
    /// 即使旧任务刚好完成，关闭、Esc、场景改动或同路径换标签都不能批准另一份候选。
    pub(crate) fn approves_cleanup(&self, state: &AnimationEditorState, host: &AnimationHost,
        preview: &AssetPreviewState, selection: &GlbTreeSelection, media: &AssetPreviewWorkspace,
        references: Option<&CleanupReferences>, after: &Arc<AnimationDocument>) -> bool {
        let Some(view) = &self.inspection else { return false; };
        let Some(InspectionReport::Cleanup(review)) = &view.report else { return false; };
        view.request == Action::ConfirmCleanup && !view.applied
            && view.current(state, host, preview, selection, media)
            && state.active.as_deref().is_some_and(|path| state.cleanup_write_blocker(path).is_none())
            && review.preview.candidate.as_ref().is_some_and(|candidate| Arc::ptr_eq(candidate, after))
            && checked(view, review, references)
            && preview.model.as_ref().is_none_or(|model| model.target == AssetPreviewModelTarget::Scene0)
    }
}

/// 只保留已实际采用的那份清单供逐项查阅。失败或取消仍交由原面板关闭和退役。
pub(super) fn receipt(view: &mut Inspection, state: &AnimationEditorState, selection: &GlbTreeSelection) {
    let Some(InspectionReport::Cleanup(review)) = &view.report else { return; };
    let Some(candidate) = &review.preview.candidate else { return; };
    let Some(session) = state.current().filter(|s| s.adopted_mesh_edit(candidate)) else { return; };
    view.request = Action::Cleanup;
    view.applied = true;
    view.revision = selection.revision;
    view.version = AnimationDocumentVersion::capture(session);
}
