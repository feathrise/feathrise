//! 文件交接使用与权重工具相同的草稿身份，提交前后都复查同一路径与修订。
use crate::{host::BlenderDraft, session::{WeightEditor, Key}};
use bevy::prelude::*;
use feathrise_editor_project_browser_model::file_operations::path_key;
use std::{path::Path, sync::Arc};

pub fn blender_draft(world: &World, path: &Path) -> Result<Option<BlenderDraft>, String> {
    let Some(state) = world.get_resource::<WeightEditor>() else { return Ok(None); };
    let path = path_key(path);
    let matches = |key: &Key| path_key(&key.root.join(&key.path)) == path;
    let session = state.session.as_ref().filter(|session| matches(&session.key));
    if state.work.as_ref().is_some_and(|work| matches(&work.key)) || session.is_some() && state.busy() {
        return Err("当前 GLB 的权重操作尚未完成，请等待该笔权重进入模型文档".into());
    }
    Ok(session.filter(|session| session.dirty()).map(|session| BlenderDraft {
        source: session.key.root.join(&session.key.path), document: Arc::downgrade(&session.doc),
        revision: session.weights_revision(),
    }))
}

pub fn poll_blender_commit(world: &World, draft: &BlenderDraft) -> Result<bool, String> {
    let state = world.get_resource::<WeightEditor>().ok_or("原权重会话已经关闭")?;
    let matches = |key: &Key| key.root.join(&key.path) == draft.source;
    let session = state.session.as_ref().filter(|session| matches(&session.key));
    if session.is_some_and(|session| session.dirty() && state.commit_failed) { return Err(state.notice.clone()); }
    if state.work.as_ref().is_some_and(|work| matches(&work.key)) || session.is_some() && state.busy() {
        return Ok(false);
    }
    if session.is_some_and(|session| session.dirty()) {
        return Err("GLB 权重草稿没有进入模型历史，已保留原草稿".into());
    }
    Ok(true)
}
