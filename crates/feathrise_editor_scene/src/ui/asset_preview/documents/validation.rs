//! 自有验收工程的普通文本会话探针；读写与历史均复用生产文档工具。

use super::{history::EditContext, resources::DocumentState};
use feathrise_editor_core::PresetWorkspaceState;
use bevy::prelude::*;
use serde_json::{Value, json};

pub(crate) const PATH: &str = "feathrise-close-validation.txt";

/// 顶栏按钮可能仍绑定上次输入前的修订。与正式分派共用身份判定，不提前触发旧手势。
#[cfg(feature = "validation")]
pub(crate) fn bound_to_scene(world: &World, button: Entity) -> bool {
    let session = world.resource::<crate::authoring::EditorAuthoringSession>();
    session.draft.as_ref().is_some_and(|draft| {
        world.get::<super::SharedDocumentTarget>(button)
            .is_some_and(|target| target.matches_scene(&draft.scene_id, session.revision))
    })
}

/// 自有行换绑夹具请求正常的外部核对，不改变文档正文、磁盘身份或后台任务的回执。
#[cfg(feature = "validation")]
pub(crate) fn recheck_project_rules(world: &mut World) -> Result<(), String> {
    let mut state = world.resource_mut::<DocumentState>();
    let document = state.rules_sidebar_document().ok_or("规则换绑夹具尚未加载")?;
    if document.dirty() || state.rules_form_input.is_some() {
        return Err("规则换绑核对要求干净的列表状态".into());
    }
    state.external.requested = true;
    Ok(())
}

pub(crate) fn open(world: &mut World) -> Result<(), String> {
    world.resource_scope(|world, mut state: Mut<DocumentState>| {
        let mut workspace = world.resource_mut::<PresetWorkspaceState>();
        // 原展开入口预留会话预算；下一次生产sync_selection/drive_tasks读取磁盘。
        state.expand(PATH.into(), &mut workspace)
    })
}

pub(crate) fn ready(world: &World) -> Result<bool, String> {
    let state = world
        .get_resource::<DocumentState>()
        .ok_or("普通文档工具未安装")?;
    if state.io.is_some() || state.pending_load.is_some() {
        return Ok(false);
    }
    if !state.error.is_empty() {
        return Err(state.error.clone());
    }
    Ok(state.documents.iter().any(|doc| doc.path == PATH))
}

/// 制造真实的两步编辑并撤销一步；关闭取消和失败后必须保留这份可撤销/可重做草稿。
pub(crate) fn edit(world: &mut World) -> Result<Value, String> {
    let mut state = world.resource_mut::<DocumentState>();
    let doc = state
        .documents
        .iter_mut()
        .find(|doc| doc.path == PATH)
        .ok_or("关闭验收普通文档尚未读取")?;
    if doc.dirty() || doc.source.len() > 4096 {
        return Err("关闭验收要求自有、已保存且有界的文本基线".into());
    }
    let original = doc.source.clone();
    doc.edit_with(
        &format!("{original}关闭前未保存的修改\n"),
        EditContext::default(),
    );
    doc.edit_with(
        &format!("{original}第二步临时修改\n"),
        EditContext::default(),
    );
    doc.travel(false).ok_or("普通文本撤销没有实际历史")?;
    drop(state);
    snapshot(world).ok_or_else(|| "普通文档探针丢失".into())
}

pub(crate) fn snapshot(world: &World) -> Option<Value> {
    let state = world.get_resource::<DocumentState>()?;
    let doc = state.documents.iter().find(|doc| doc.path == PATH)?;
    if doc.source.len() > 4096 {
        return None;
    }
    Some(json!({
        "path": doc.path, "generation": doc.generation,
        "source": &*doc.source, "disk_digest": doc.disk.digest,
        "revision": doc.revision, "content_revision": doc.content_revision(),
        "saved_revision": doc.saved_revision, "dirty": doc.dirty(),
        "can_undo": doc.history.can_undo(), "can_redo": doc.history.can_redo()
    }))
}

#[cfg(feature = "validation")]
pub(crate) struct LoadedText<'a> {
    pub source: &'a str,
    pub dirty: bool,
    pub tab_id: Option<u64>,
    pub generation: u64,
    pub settled: bool,
}

/// 仅回读自有文件桌面夹具已经通过原加载器采用的正文和中央标签身份。
#[cfg(feature = "validation")]
pub(crate) fn loaded_text<'a>(world: &'a World, path: &str) -> Option<LoadedText<'a>> {
    let state = world.get_resource::<DocumentState>()?;
    let doc = state.documents.iter().find(|doc| doc.path == path && doc.source.len() <= 4096)?;
    Some(LoadedText {
        source: doc.source_text(), dirty: doc.dirty(), generation: doc.generation,
        tab_id: state.tabs().find(|tab| tab.path == path).map(|tab| tab.id),
        // 引用发布验收从稳定的已聚焦状态比较两次采用，排除还在等待的加载或焦点核对。
        settled: state.io.is_none() && state.pending_load.is_none() && state.external.available
            && !state.external.requested && state.external.ready.is_none(),
    })
}

#[cfg(feature = "validation")]
pub(crate) fn redo(world: &mut World) -> Result<(), String> {
    let mut state = world.resource_mut::<DocumentState>();
    let document = state.documents.iter_mut().find(|doc| doc.path == PATH)
        .ok_or("语言验收的文档草稿已消失")?;
    document.travel(true).ok_or("切换语言后无法重做普通文本编辑")?;
    Ok(())
}
