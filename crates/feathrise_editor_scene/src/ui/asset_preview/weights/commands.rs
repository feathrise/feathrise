//! 顶栏保存和历史命令按模型文档分派，与动画、网格共用文件历史。

use feathrise_editor_animation_model::{data::AnimationDocument, resources::{Edit, ModelDocumentAction, ModelEditOwner, StructureOrigin}};
use super::{
    super::{AssetPreviewState, AssetPreviewWorkspace, DocumentState, animation::AnimationEditorState},
    resources::{Commit, Key, Session, WeightEditor},
    systems::{Gate, Target, matches_key, source_conflict},
};
use crate::{
    resources::{SceneEditorLayoutState, SceneEditorState},
    types::EditorAction,
    ui::{
        sidebars::{EditorRightSidebarTab, SceneEditorSidebarState},
        vegetation_preset_editor::VegetationPresetEditorState,
    },
};
use bevy::{ecs::system::SystemParam, prelude::*};
use std::sync::{Arc, Weak};

#[derive(Clone, Copy)]
pub(in crate::ui) struct WeightCommandStatus {
    ready: bool,
    busy: bool,
    stale: bool,
    conflict: bool,
    dirty: bool,
    undo: bool,
    redo: bool,
}

impl WeightCommandStatus {
    pub(in crate::ui) fn dirty(self) -> bool {
        self.dirty
    }

    pub(in crate::ui) fn reason(self, action: EditorAction) -> Option<&'static str> {
        if !is_weight_command(action) {
            return None;
        }
        if self.stale {
            return Some("源 GLB 已更新，请重新打开权重");
        }
        if self.conflict { return Some("模型或权重草稿已变化，请先处理当前草稿"); }
        if self.busy {
            return Some("当前权重操作尚未完成");
        }
        if !self.ready {
            return Some("当前权重预览尚未就绪");
        }
        match action {
            EditorAction::Save if !self.dirty => Some("当前没有待保存的权重修改"),
            EditorAction::Undo if !self.undo => Some("当前没有可撤销的权重修改"),
            EditorAction::Redo if !self.redo => Some("当前没有可重做的权重修改"),
            _ => None,
        }
    }
}

fn is_weight_command(action: EditorAction) -> bool {
    matches!(
        action,
        EditorAction::Save | EditorAction::Undo | EditorAction::Redo
    )
}

/// 只认同一共享历史中的权重条目，普通结构修改不能继承问题帧。
pub(super) fn weight_history(history: &[Edit], cursor: usize, action: ModelDocumentAction)
    -> Option<(bool, Weak<AnimationDocument>, Weak<AnimationDocument>)>
{
    let undo = match action { ModelDocumentAction::Undo => true, ModelDocumentAction::Redo => false,
        ModelDocumentAction::Save => return None };
    let index = if undo { cursor.checked_sub(1)? } else { cursor };
    let Edit::Structure { before, after, origin: StructureOrigin::Weights } = history.get(index)? else { return None };
    Some((undo, Arc::downgrade(before), Arc::downgrade(after)))
}

#[derive(Message)]
pub(in crate::ui) struct RequestWeightCommand {
    action: EditorAction,
    key: Key,
    owner: ModelEditOwner,
    source: Weak<AnimationDocument>,
}

/// 场景命令面板可以独立使用，未安装资产预览时保留原场景资格。
#[derive(SystemParam)]
pub(crate) struct WeightCommands<'w> {
    weights: Option<Res<'w, WeightEditor>>,
    sidebar: Option<Res<'w, SceneEditorSidebarState>>,
    layout: Option<Res<'w, SceneEditorLayoutState>>,
    media: Option<Res<'w, AssetPreviewWorkspace>>,
    workspace: Option<Res<'w, VegetationPresetEditorState>>,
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

    pub(in crate::ui) fn status(&self) -> Option<WeightCommandStatus> {
        let state = self.weights.as_deref()?;
        let session = self.session();
        let model = session.and_then(|session| self.animation.as_ref()
            .and_then(|animation| animation.sessions.get(&session.key.root.join(&session.key.path))));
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
                session.asset_source().is_some_and(|(source, owner)| self.preview.as_ref().is_some_and(|preview| {
                    preview.displayed_model_document(source).is_some_and(|shown|
                        shown.root == owner.root && shown.generation == owner.generation
                            && shown.gltf == session.gltf)
                        && preview.render_visible
                        && preview.external_preview.is_none()
                        && preview.selected_path.as_deref() == Some(session.key.path.as_str())
                }))
            }) && self
                .layout
                .as_ref()
                .is_none_or(|layout| layout.inspector_shown()),
            busy: state.busy() || self.animation.as_ref().is_some_and(|animation| animation.busy())
                || session.is_some_and(|session| self.documents.as_ref().is_some_and(|documents| {
                !documents.file_writes.is_empty() && documents.file_writes.blocks(&session.key.root.join(&session.key.path))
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
        if !is_weight_command(action) || self.status()?.reason(action).is_some() {
            return None;
        }
        let session = self.session()?;
        let (source, owner) = session.asset_source()?;
        Some(RequestWeightCommand {
            action,
            key: session.key.clone(),
            owner,
            source: Arc::downgrade(source),
        })
    }
}

pub(super) fn receive(
    mut requests: MessageReader<RequestWeightCommand>,
    mut state: ResMut<WeightEditor>,
    target: Target,
    gate: Gate,
    editor: Res<SceneEditorState>,
    sidebar: Res<SceneEditorSidebarState>,
    mut animation: Option<ResMut<AnimationEditorState>>,
) {
    let Some(request) = requests.read().last() else {
        return;
    };
    if state.busy()
        || !gate.can_press(&editor)
        || !gate.source_available(&request.key)
        || sidebar.right != EditorRightSidebarTab::Weights
        || !target.matches(&request.key)
        || !target.preview.render_visible
        || target.preview.external_preview.is_some()
        || target.preview.selected_path.as_deref() != Some(request.key.path.as_str())
    {
        return;
    }
    let Some(session) = state
        .session
        .as_ref()
        .filter(|session| session.key == request.key && !session.stale
            && !session.dirty() && session.asset_source().is_some_and(|(source, owner)|
                owner == request.owner && Arc::as_ptr(source) == request.source.as_ptr())
            && target.projection_ready(session) && !source_conflict(animation.as_deref(), session))
    else {
        return;
    };
    let action = match request.action {
        EditorAction::Save => ModelDocumentAction::Save,
        EditorAction::Undo => ModelDocumentAction::Undo,
        EditorAction::Redo => ModelDocumentAction::Redo,
        _ => return,
    };
    let Some(animation) = animation.as_deref_mut() else { return; };
    let Some((source, owner)) = session.asset_source() else { return; };
    let source = source.clone();
    let key = session.key.clone();
    let path = key.root.join(&key.path);
    let history = animation.sessions.get(&path).and_then(|model|
        weight_history(&model.history, model.cursor, action)
            .map(|(undo, before, after)| (model.cursor, undo, before, after)));
    match animation.queue_model_document_action(&path, &source, owner, action) {
        Ok(()) => if let Some((cursor, undo, before, after)) = history {
            // 必须等待原文档系统确认同一条历史，不能把点击当成撤销成功。
            state.commit = Some(Commit::History { key, source, cursor, undo, before, after });
        },
        Err(error) => state.notice = error,
    }
    state.bump();
}
