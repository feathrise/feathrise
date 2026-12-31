//! 当前命令接收者的只读历史。提示与列表按同一位置取值，不复制快照或重放命令。

mod model;
mod scene;
#[cfg(test)]
mod tests;

use super::{EditorActionAvailability, EditorActionInputs};
use crate::{
    authoring::{EditorAuthoringSession, domain_documents::HistoryRevision, placement_deletion::PlacementDeletionIdentity},
    types::EditorAction,
};
use feathrise_editor_animation_model::resources::{AnimationDocumentVersion, Session};
use feathrise_editor_documents_model::session::{
    animation_controller, cinematic, source::display_path, types::{Document, DocumentVersion}, ui_layout,
};
use feathrise_editor_ui::localization::EditorLocale;
use feathrise_scene_content::SceneId;

/// 位置是已执行的笔数。0 表示当前仍保留的历史起点，1..=len 各对应一笔实际操作。
pub(in crate::ui) struct History<'a> {
    pub cursor: usize,
    pub len: usize,
    title: &'a str,
    source: Source<'a>,
}

enum Source<'a> {
    Scene(&'a EditorAuthoringSession, &'a SceneId, bool),
    Model(&'a Session),
    Text(&'a Document),
}

/// 缓存只持有原会话给出的版本凭据。保存回执、同游标换分支和同名文件重开也要刷新。
#[derive(Clone)]
pub(in crate::ui) enum HistoryKey {
    Scene { version: HistoryRevision, owner: PlacementDeletionIdentity, id: SceneId, title: String, saved: bool },
    Model(AnimationDocumentVersion, String, Option<usize>, bool),
    Text(DocumentVersion, Option<u64>),
}

impl EditorActionInputs<'_> {
    /// 侧栏的原生正文按钮始终指向当前可见的文本，不沿顶栏回退到场景。
    pub(in crate::ui) fn local_history(&self) -> Option<History<'_>> {
        self.documents.local_history_text().map(History::text)
    }

    pub(in crate::ui) fn history(&self, status: &EditorActionAvailability) -> Option<History<'_>> {
        // 暂不可执行仍可读当前文档，不能因阻塞而向后查找其他可撤销的标签。
        if let Some(doc) = self.documents.history_text() {
            return Some(History::text(doc));
        }
        if status.uses_document_context(EditorAction::Undo) {
            let glb = self.documents.glb()?;
            return Some(History::model(glb.path.to_str()?, glb.session));
        }
        if status.uses_weight_context(EditorAction::Undo) {
            let (path, session) = self.weights.model_history()?;
            return Some(History::model(path, session));
        }
        if let Some((path, session)) = self.documents.displayed_glb_history() {
            return Some(History::model(path, session));
        }
        if status.other_workspace || !status.current_scene {
            return None;
        }
        History::scene(&self.session, status.scene_dirty)
    }
}

impl<'a> History<'a> {
    pub(super) fn scene(session: &'a EditorAuthoringSession, dirty: bool) -> Option<Self> {
        let draft = session.draft.as_ref()?;
        let title = if draft.manifest.display_name.is_empty() {
            &draft.scene_id.0
        } else {
            &draft.manifest.display_name
        };
        let len = session.undo.len() + session.redo.len();
        // 场景名称和无命令的脏状态不能靠撤销还原。其余只使用原栈保留的真实锚点，
        // 例如联动地基撤销回起点时，编辑器仍按原规则保留保存责任。
        let saved_start = session.undo.saved_start() && !draft.scene_name_pending() && (!dirty || len != 0);
        Some(History {
            cursor: session.undo.len(),
            len,
            title,
            source: Source::Scene(session, &draft.scene_id, saved_start),
        })
    }

    pub(in crate::ui) fn text(doc: &'a Document) -> Self {
        let (cursor, len) = doc.history.position();
        Self { cursor, len, title: display_path(&doc.path), source: Source::Text(doc) }
    }

    pub(in crate::ui) fn model(path: &'a str, session: &'a Session) -> Self {
        Self { cursor: session.cursor, len: session.history.len(), title: path, source: Source::Model(session) }
    }

    pub(in crate::ui) fn title(&self) -> &str { self.title }

    pub(in crate::ui) fn key(&self) -> HistoryKey {
        match self.source {
            // 同名重开可能复用原空栈与修订，另核对本次加载建立的文档身份。
            Source::Scene(session, id, saved) => HistoryKey::Scene {
                version: session.domain_history_revision(), owner: session.placement_deletions.identity(),
                id: id.clone(), title: self.title.to_owned(), saved,
            },
            Source::Model(session) => HistoryKey::Model(AnimationDocumentVersion::capture(session),
                self.title.to_owned(), self.saved(), session.pose.is_some()),
            Source::Text(doc) => HistoryKey::Text(DocumentVersion::of(doc), doc.history_saved_revision()),
        }
    }

    pub(in crate::ui) fn matches(&self, key: &HistoryKey) -> bool {
        match (&self.source, key) {
            (Source::Scene(session, id, saved), HistoryKey::Scene { version, owner, id: scene, title, saved: cached }) =>
                saved == cached && *id == scene && title == self.title && version.current(session)
                    && owner.matches(&session.placement_deletions),
            (Source::Model(session), HistoryKey::Model(version, path, saved, pose)) =>
                version.matches(session) && path == self.title && *saved == self.saved()
                    && *pose == session.pose.is_some(),
            (Source::Text(doc), HistoryKey::Text(version, saved)) =>
                version.matches(doc) && *saved == doc.history_saved_revision(),
            _ => false,
        }
    }

    pub(in crate::ui) fn saved(&self) -> Option<usize> {
        match self.source {
            Source::Scene(_, _, saved) => saved.then_some(0),
            Source::Model(session) => session.history_save_point(),
            Source::Text(doc) => doc.history_save_point(),
        }
    }

    pub(in crate::ui) fn next(&self, action: EditorAction, locale: EditorLocale) -> Option<String> {
        // 临时姿势优先还原，不伪造一条可重做的曲线操作。
        if let Source::Model(session) = self.source && session.pose.is_some() {
            return (action == EditorAction::Undo).then(||
                label(locale, "还原临时姿势", "Revert temporary pose").to_owned());
        }
        self.row(match action {
            EditorAction::Undo => self.cursor,
            EditorAction::Redo => self.cursor + 1,
            _ => return None,
        }, locale)
    }

    pub(in crate::ui) fn row(&self, position: usize, locale: EditorLocale) -> Option<String> {
        if !(1..=self.len).contains(&position) { return None; }
        let index = position - 1;
        Some(match self.source {
            Source::Scene(session, _, _) => {
                let command = if position <= self.cursor {
                    session.undo.get(index)?
                } else {
                    session.redo.get(self.len - position)?
                };
                scene::describe(command, locale)
            }
            Source::Model(session) => model::describe(session.history.get(index)?, locale),
            Source::Text(doc) => {
                let (before, after) = doc.history.edit_sizes(index)?;
                let action = if cinematic::is_path(&doc.path) {
                    label(locale, "编辑演出", "Edit cinematic")
                } else if animation_controller::is_path(&doc.path) {
                    label(locale, "编辑动画状态机", "Edit animation controller")
                } else if ui_layout::is_document(&doc.path, &doc.source) {
                    label(locale, "编辑界面", "Edit interface")
                } else {
                    label(locale, "编辑文本", "Edit text")
                };
                format!("{action} · {before} → {after} B")
            }
        })
    }
}

/// 只有固定操作名参与翻译，对象名、工程路径和作者填写的值保持原文。
fn label(locale: EditorLocale, zh: &'static str, en: &'static str) -> &'static str {
    match locale { EditorLocale::Chinese => zh, EditorLocale::English => en }
}
