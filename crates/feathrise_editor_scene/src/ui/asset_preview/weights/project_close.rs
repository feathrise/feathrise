//! 工程关闭和外部建模先交接权重草稿，再保存原 GLB 文档。
use super::WeightEditor;
use crate::standalone::project_close::types::{ProjectCloseSnapshot, SaveItem};
use bevy::prelude::*;
use feathrise_editor_animation_model::resources::AnimationDocumentVersion;
use feathrise_editor_weights_model::host::WeightHandoff;
pub(crate) use feathrise_editor_weights_model::{host::BlenderDraft, handoff::{blender_draft, poll_blender_commit}};
use std::path::Path;

pub(crate) fn commit_for_blender(world: &mut World, draft: &BlenderDraft) -> Result<AnimationDocumentVersion, String> {
    let operations = *world.get_resource::<WeightHandoff>().ok_or("权重工具未就绪")?;
    (operations.commit)(world, draft)
}

pub(crate) fn discard_for_blender(world: &mut World, path: &Path) {
    if let Some(operations) = world.get_resource::<WeightHandoff>().copied() {
        (operations.discard)(world, path);
    }
}

pub(crate) fn collect(
    world: &World,
    snapshot: &mut ProjectCloseSnapshot,
    _items: &mut Vec<SaveItem>,
) {
    let Some(state) = world.get_resource::<WeightEditor>() else {
        return;
    };
    if state.busy() {
        snapshot.pending("正在将蒙皮笔画写入模型文档历史");
    } else if state.dirty() {
        snapshot.blocked("蒙皮草稿尚未进入模型文档，请返回权重工具处理后再关闭工程");
    }
}
