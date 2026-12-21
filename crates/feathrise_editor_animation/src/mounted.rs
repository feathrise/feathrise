//! 同一场景实例的动作和模型编辑工具共用挂载身份，切换目标时归还原件。
use bevy::prelude::*;
use feathrise_editor_animation_model::{media::{AssetPreviewWorkspace, SceneAnimationTarget}, resources::AnimationEditorState};

pub(super) fn release(media: &mut AssetPreviewWorkspace, animation: &mut AnimationEditorState) {
    let Some(target) = media.scene_animation.take() else { return; };
    if animation.directory_pick.as_ref().is_some_and(|pick| pick.tab == target.id) {
        animation.cancel_directory_pick();
    }
    animation.exit_animation_edit();
    animation.playing = false;
    animation.source_revision = animation.source_revision.wrapping_add(1).max(1);
    animation.changed();
}

pub(super) fn mount(media: &mut AssetPreviewWorkspace, animation: &mut AnimationEditorState,
    mut target: SceneAnimationTarget) -> u64 {
    if let Some(active) = media.scene_animation.as_ref().filter(|active|
        active.scene == target.scene && active.instance == target.instance && active.root == target.root && active.model_tool == target.model_tool
            && active.path == target.path && active.asset_root == target.asset_root)
    {
        // 已在预览的原件会被动画容器暂时隐藏，切片段时继续使用同一实例和草稿。
        active.id
    } else {
        release(media, animation);
        media.next_tab = media.next_tab.wrapping_add(1).max(1);
        target.id = media.next_tab;
        media.scene_animation = Some(target);
        // 同源的不同摆放也需要隔离投影、输入和异步回执。
        animation.source_revision = animation.source_revision.wrapping_add(1).max(1);
        animation.changed();
        media.next_tab
    }
}

pub(super) fn rebind(media: &mut AssetPreviewWorkspace, animation: &mut AnimationEditorState, root: Entity, world: Mat4) {
    let Some(target) = media.scene_animation.as_ref() else { return; };
    // 保存与热重载可能更换实体。仅更新同一个稳定摆放的绑定，不能丢失源文件草稿和播放头。
    if target.root != root || target.world != world {
        let target = media.scene_animation.as_mut().unwrap();
        target.root = root;
        target.world = world;
        animation.model_binding_revision = animation.model_binding_revision.wrapping_add(1);
        animation.changed();
    }
}
