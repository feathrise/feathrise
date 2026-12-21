//! 文件交接复用画笔的提交、放弃和后台回收。
use feathrise_editor_weights_model::{host::BlenderDraft, handoff::blender_draft, session::WeightEditor};
use bevy::{ecs::system::SystemState, prelude::*};
use feathrise_editor_animation_model::resources::{AnimationDocumentVersion, AnimationEditorState};
use feathrise_editor_project_browser_model::file_operations::path_key;
use std::path::Path;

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
        .map_err(|_| "权重工具未就绪，请打开目标 GLB 后再保存")?;
    let version = animation.sessions.get(&draft.source).map(AnimationDocumentVersion::capture)
        .ok_or("请先打开目标 GLB 的权重工具，等待模型显示后再保存")?;
    super::systems::commit_weights(&mut weights, &target, &mut animation);
    if weights.work.is_none() {
        return Err("请先打开目标 GLB 的权重工具，等待草稿进入模型历史后再保存".into());
    }
    Ok(version)
}

/// 交接已核对局部笔画身份。和权重页的放弃使用同一释放路径，下一次打开重新读模型。
pub(crate) fn discard_for_blender(world: &mut World, path: &Path) {
    let path = path_key(path);
    if !world.get_resource::<WeightEditor>().and_then(|state| state.session.as_ref()).is_some_and(|session|
        path_key(&session.key.root.join(&session.key.path)) == path) { return; }
    world.resource_scope(|world, mut state: Mut<WeightEditor>| {
        let mut retirement = world.get_resource_mut::<feathrise_editor_core::retirement::AuthoringRetirement>();
        super::systems::discard_session(&mut state, retirement.as_deref_mut());
        state.bump();
    });
    if let Some(mut sidebar) = world.get_resource_mut::<feathrise_editor_scene_model::sidebars::SceneEditorSidebarState>()
        && sidebar.right == feathrise_editor_scene_model::sidebars::EditorRightSidebarTab::Weights {
        sidebar.reveal_asset_properties();
    }
}
