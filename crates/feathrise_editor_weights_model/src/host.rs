//! 场景关联的当前工具资格、树选区及交接操作。
use crate::session::{Key, Session, TreePick};
use bevy::prelude::*;
use feathrise_editor_core::PresetWorkspaceState;
use feathrise_editor_animation_model::{media::AssetPreviewWorkspace, resources::{AnimationEditorState, AnimationDocumentVersion, ModelDocumentAction, ModelEditOwner}};
use feathrise_editor_documents_model::session::DocumentState;
use std::{path::{Path, PathBuf}, sync::{Arc, Weak}};
use feathrise_editor_animation_model::data::AnimationDocument;
use feathrise_editor_glb_model::weights::WeightDocument;

/// 宿主只在输入、表现、回执采用前采样，不转移树选区或复制当前文档。
#[derive(Resource, Default, Clone, Copy, PartialEq, Eq)]
pub struct WeightHost {
    pub open: bool,
    pub can_edit: bool,
    pub target_selected: bool,
    pub source_pick: Option<Option<TreePick>>,
}

#[derive(SystemSet, Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum WeightStage { Input, Commands, Fields, Skeleton, Sidebar, Present, Poll }

#[derive(SystemSet, Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct WeightToolBinding;

pub fn matches_key(
    key: &Key,
    media: &AssetPreviewWorkspace,
    workspace: &PresetWorkspaceState,
    documents: &DocumentState,
) -> bool {
    documents.asset_root() == key.root
        && media.model_tool_target(workspace.active_tab) == Some((key.tab, key.path.as_str()))
}

pub fn source_conflict(animation: Option<&AnimationEditorState>, session: &Session) -> bool {
    let Some(animation) = animation else { return true; };
    let source = session.key.root.join(&session.key.path);
    animation.active.as_deref() != Some(source.as_path())
        || animation.model_generation.as_ref().is_none_or(|(path, generation)| path != &source || *generation != session.owner.generation)
        || animation.sessions.get(&source).is_none_or(|model|
            model.source_changed || !Arc::ptr_eq(&model.document, &session.source))
}

#[derive(Message)]
pub struct RequestWeightCommand {
    pub action: ModelDocumentAction,
    pub key: Key,
    pub owner: ModelEditOwner,
    pub revision: u64,
    pub source: Weak<AnimationDocument>,
}

#[derive(Clone)]
pub struct BlenderDraft {
    pub source: PathBuf,
    pub document: Weak<dyn WeightDocument>,
    pub revision: u64,
}

impl PartialEq for BlenderDraft {
    fn eq(&self, other: &Self) -> bool {
        self.source == other.source && self.document.ptr_eq(&other.document) && self.revision == other.revision
    }
}

/// Blender 交接不另写权重文档。只有相同来源的编辑器能启动确认或放弃原任务。
#[derive(Resource, Clone, Copy)]
pub struct WeightHandoff {
    pub commit: fn(&mut World, &BlenderDraft) -> Result<AnimationDocumentVersion, String>,
    pub discard: fn(&mut World, &Path),
}
