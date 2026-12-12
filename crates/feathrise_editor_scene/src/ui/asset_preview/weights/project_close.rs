//! 权重必须先进入模型文档历史，工程保存再沿原 GLB 保存事务执行。

use super::resources::WeightEditor;
use crate::standalone::project_close::types::{ProjectCloseSnapshot, SaveItem};
use bevy::prelude::*;
use bevy::ecs::system::SystemState;
use feathrise_editor_animation_model::resources::{AnimationDocumentVersion, AnimationEditorState};
use feathrise_editor_glb_model::weights::WeightDocument;
use feathrise_editor_project_browser_model::file_operations::path_key;
use std::{path::{Path, PathBuf}, sync::{Arc, Weak}};

#[derive(Clone)]
pub(crate) struct BlenderDraft {
    pub source: PathBuf,
    document: Weak<dyn WeightDocument>,
    revision: u64,
}

impl PartialEq for BlenderDraft {
    fn eq(&self, other: &Self) -> bool {
        self.source == other.source && self.document.ptr_eq(&other.document) && self.revision == other.revision
    }
}

pub(crate) fn blender_draft(world: &World, path: &Path) -> Result<Option<BlenderDraft>, String> {
    use super::resources::Key;
    let Some(state) = world.get_resource::<WeightEditor>() else { return Ok(None); };
    let path = path_key(path);
    let matches = |key: &Key| key.scene.is_none() && path_key(&key.root.join(&key.path)) == path;
    let session = state.session.as_ref().filter(|session| matches(&session.key));
    if state.work.as_ref().is_some_and(|work| matches(&work.key)) || session.is_some() && state.busy() {
        return Err("当前 GLB 的权重操作尚未完成，请等待该笔权重进入模型文档".into());
    }
    Ok(session.filter(|session| session.dirty()).map(|session| BlenderDraft {
        source: session.key.root.join(&session.key.path), document: Arc::downgrade(&session.doc),
        revision: session.weights_revision(),
    }))
}

/// 原权重提交器冻结各图元并写入公共历史，只有该笔完整入栈后交接才能保存模型。
pub(crate) fn commit_for_blender(world: &mut World, draft: &BlenderDraft) -> Result<AnimationDocumentVersion, String> {
    if blender_draft(world, &draft.source)?.as_ref() != Some(draft) {
        return Err("GLB 权重草稿已变化，请重新选择".into());
    }
    if world.resource::<WeightEditor>().commit_failed {
        return Err("权重草稿未能进入模型历史，请回到权重工具处理冲突后再保存".into());
    }
    let mut params = SystemState::<(super::systems::Target, ResMut<WeightEditor>, ResMut<AnimationEditorState>)>::new(world);
    let (target, mut weights, mut animation) = params.get_mut(world)
        .map_err(|_| "权重工作台未就绪，请打开目标 GLB 后再保存")?;
    let version = animation.sessions.get(&draft.source).map(AnimationDocumentVersion::capture)
        .ok_or("请先打开目标 GLB 的权重工具，等待模型显示后再保存")?;
    super::systems::commit_weights(&mut weights, &target, &mut animation);
    if weights.work.is_none() {
        return Err("请先打开目标 GLB 的权重工具，等待草稿进入模型历史后再保存".into());
    }
    Ok(version)
}

pub(crate) fn poll_blender_commit(world: &World, draft: &BlenderDraft) -> Result<bool, String> {
    let state = world.get_resource::<WeightEditor>().ok_or("原权重会话已经关闭")?;
    let matches = |key: &super::resources::Key| key.scene.is_none() && key.root.join(&key.path) == draft.source;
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

/// 交接已核对局部笔画身份。和权重页的放弃使用同一释放路径，下一次打开重新读模型。
pub(crate) fn discard_for_blender(world: &mut World, path: &Path) {
    let path = path_key(path);
    if !world.get_resource::<WeightEditor>().and_then(|state| state.session.as_ref()).is_some_and(|session|
        session.key.scene.is_none() && path_key(&session.key.root.join(&session.key.path)) == path) { return; }
    world.resource_scope(|world, mut state: Mut<WeightEditor>| {
        let mut retirement = world.get_resource_mut::<crate::authoring::AuthoringRetirement>();
        super::systems::discard_session(&mut state, retirement.as_deref_mut());
        state.bump();
    });
    if let Some(mut sidebar) = world.get_resource_mut::<crate::ui::sidebars::SceneEditorSidebarState>()
        && sidebar.right == crate::ui::sidebars::EditorRightSidebarTab::Weights {
        sidebar.reveal_asset_properties();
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
