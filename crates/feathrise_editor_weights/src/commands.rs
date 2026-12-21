//! 按原模型代次接收同一文件的权重历史和保存意图。
use feathrise_editor_animation_model::{data::AnimationDocument, resources::{AnimationEditorState, Edit, ModelDocumentAction, StructureOrigin}};
use feathrise_editor_weights_model::{host::{RequestWeightCommand, WeightHost, source_conflict}, session::{Commit, WeightEditor}};
use feathrise_editor_scene_model::sidebars::{EditorRightSidebarTab, SceneEditorSidebarState};
use super::systems::{Gate, Target};
use bevy::prelude::*;
use std::sync::{Arc, Weak};

/// 只认同一共享历史中的权重条目，普通结构修改不能继承问题帧。
pub fn weight_history(history: &[Edit], cursor: usize, action: ModelDocumentAction)
    -> Option<(bool, Weak<AnimationDocument>, Weak<AnimationDocument>)>
{
    let undo = match action { ModelDocumentAction::Undo => true, ModelDocumentAction::Redo => false,
        ModelDocumentAction::Save => return None };
    let index = if undo { cursor.checked_sub(1)? } else { cursor };
    let Edit::Structure { before, after, origin: StructureOrigin::Weights } = history.get(index)? else { return None };
    Some((undo, Arc::downgrade(before), Arc::downgrade(after)))
}

pub(super) fn receive(
    mut requests: MessageReader<RequestWeightCommand>,
    mut state: ResMut<WeightEditor>,
    target: Target,
    gate: Gate,
    editor: Res<WeightHost>,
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
        || !target.preview.model_document_visible()
        || target.preview.external_preview.is_some()
        || target.preview.selected_path.as_deref() != Some(request.key.path.as_str())
    {
        return;
    }
    let Some(session) = state
        .session
        .as_ref()
        .filter(|session| session.key == request.key && !session.stale
            && !session.dirty() && session.owner == request.owner && session.weights_revision() == request.revision
            && Arc::as_ptr(&session.source) == request.source.as_ptr()
            && target.projection_ready(session) && !source_conflict(animation.as_deref(), session))
    else {
        return;
    };
    let action = request.action;
    let Some(animation) = animation.as_deref_mut() else { return; };
    let source = session.source.clone();
    let key = session.key.clone();
    let path = key.root.join(&key.path);
    let history = animation.sessions.get(&path).and_then(|model|
        weight_history(&model.history, model.cursor, action)
            .map(|(undo, before, after)| (model.cursor, undo, before, after)));
    match animation.queue_model_document_action(&path, &source, session.owner, action) {
        Ok(()) => if let Some((cursor, undo, before, after)) = history {
            // 必须等待原文档系统确认同一条历史，不能把点击当成撤销成功。
            state.commit = Some(Commit::History { key, source, cursor, undo, before, after });
        },
        Err(error) => state.notice = error,
    }
    state.bump();
}
