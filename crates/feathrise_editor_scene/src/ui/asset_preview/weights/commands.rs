//! 顶栏命令沿用场景输入裁决，交由同一权重会话核验来源并写入动画历史。
use super::super::{AssetPreviewState, AssetPreviewWorkspace, DocumentState, animation::AnimationEditorState};
use feathrise_editor_animation_model::resources::{ModelDocumentAction, ModelEditOwner, Session as AnimationSession};
use feathrise_editor_weights_model::{host::{matches_key, source_conflict}, session::{Key, Session, WeightEditor}};
pub(in crate::ui) use feathrise_editor_weights_model::host::RequestWeightCommand;
#[cfg(all(test, feature = "validation"))]
pub(super) use feathrise_editor_weights::test_support::weight_history;
use feathrise_editor_core::PresetWorkspaceState;
use crate::{resources::SceneEditorLayoutState, types::EditorAction, ui::sidebars::{EditorRightSidebarTab, SceneEditorSidebarState}};
use bevy::{ecs::system::SystemParam, prelude::*};
use std::sync::Arc;
use feathrise_editor_scene_model::input::WeightCommandStatus;

/// 场景命令面板可以独立使用，未安装资产预览时保留原场景资格。
#[derive(SystemParam)]
pub(crate) struct WeightCommands<'w> {
    weights: Option<Res<'w, WeightEditor>>,
    sidebar: Option<Res<'w, SceneEditorSidebarState>>,
    layout: Option<Res<'w, SceneEditorLayoutState>>,
    media: Option<Res<'w, AssetPreviewWorkspace>>,
    workspace: Option<Res<'w, PresetWorkspaceState>>,
    documents: Option<Res<'w, DocumentState>>,
    preview: Option<Res<'w, AssetPreviewState>>,
    animation: Option<Res<'w, AnimationEditorState>>,
}

impl WeightCommands<'_> {
    fn matches(&self, key: &Key) -> bool {
        self.sidebar
            .as_ref()
            .is_some_and(|sidebar| sidebar.right == EditorRightSidebarTab::Weights)
            && self
                .media
                .as_deref()
                .zip(self.workspace.as_deref())
                .zip(self.documents.as_deref())
                .is_some_and(|((media, workspace), documents)| {
                    matches_key(key, media, workspace, documents)
                })
    }

    fn session(&self) -> Option<&Session> {
        self.weights
            .as_deref()?
            .session
            .as_ref()
            .filter(|session| self.matches(&session.key))
    }

    pub(in crate::ui) fn binding(&self) -> Option<(ModelEditOwner, u64)> {
        self.session().map(|session| (session.owner, session.weights_revision()))
    }

    /// 场景挂载和独立标签都只写权重工具命中的外链 GLB。加载时也不能回退到后台场景。
    pub(in crate::ui) fn save_path(&self) -> Option<std::path::PathBuf> {
        let key = self.session().map(|session| &session.key)
            .or_else(|| self.weights.as_ref()?.work.as_ref().map(|work| &work.key).filter(|key| self.matches(key)))?;
        Some(key.root.join(&key.path))
    }

    /// 权重命令与普通 GLB 共用文件历史，选中模型的路径由权重会话确认。
    pub(in crate::ui) fn model_history(&self) -> Option<(&str, &AnimationSession)> {
        let key = &self.session()?.key;
        Some((&key.path, self.model(key)?))
    }

    fn model(&self, key: &Key) -> Option<&AnimationSession> {
        self.animation.as_ref()?.sessions.get(&key.root.join(&key.path))
    }

    pub(in crate::ui) fn status(&self) -> Option<WeightCommandStatus> {
        let state = self.weights.as_deref()?;
        let session = self.session();
        let model = session.and_then(|session| self.model(&session.key));
        if session.is_none()
            && !state
                .work
                .as_ref()
                .is_some_and(|work| self.matches(&work.key))
        {
            return None;
        }
        Some(WeightCommandStatus {
            ready: session.is_some_and(|session| {
                self.preview.as_ref().is_some_and(|preview| {
                    let owner = session.owner;
                    preview.displayed_model_document(&session.source).is_some_and(|shown|
                        shown.root == owner.root && shown.generation == owner.generation
                            && shown.gltf == session.gltf)
                        && preview.model_document_visible()
                        && preview.external_preview.is_none()
                        && preview.selected_path.as_deref() == Some(session.key.path.as_str())
                })
            }) && self
                .layout
                .as_ref()
                .is_none_or(|layout| layout.inspector_shown()),
            busy: state.busy() || self.animation.as_ref().is_some_and(|animation| animation.busy())
                || session.is_some_and(|session| self.documents.as_ref().is_some_and(|documents| {
                documents.file_writes.blocks_write(&session.key.root.join(&session.key.path))
            })),
            stale: session.is_some_and(|session| session.stale),
            conflict: state.commit_failed || session.is_some_and(|session|
                session.dirty() || source_conflict(self.animation.as_deref(), session)),
            dirty: model.is_some_and(|session| session.dirty()),
            undo: model.is_some_and(|session| session.cursor > 0),
            redo: model.is_some_and(|session| session.cursor < session.history.len()),
        })
    }

    pub(in crate::ui) fn request(&self, action: EditorAction) -> Option<RequestWeightCommand> {
        if !action.is_document_command() || self.status()?.reason(action).is_some() {
            return None;
        }
        let session = self.session()?;
        Some(RequestWeightCommand {
            action: match action {
                EditorAction::Save => ModelDocumentAction::Save,
                EditorAction::Undo => ModelDocumentAction::Undo,
                EditorAction::Redo => ModelDocumentAction::Redo,
                _ => return None,
            },
            key: session.key.clone(),
            owner: session.owner,
            revision: session.weights_revision(),
            source: Arc::downgrade(&session.source),
        })
    }
}
